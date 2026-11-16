//! The picker trait, its fake (tests, fixtures, headless scenes) and the real
//! subprocess-backed chooser.
//!
//! Read [`super`] for the incident that makes the seam mandatory. The short
//! version: no test may construct [`SystemPicker`], and its `new`/`pick` refuse
//! under the test harness as a second line of defence after the fake being the
//! only picker the test constructors install (a debug build asserts; a release
//! build returns before any subprocess).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{DEFAULT_MAX_UPLOAD, is_image_path, is_voice_path};

/// Set by every test-facing `AppState` constructor. The real picker refuses to
/// run while it is set, so a test that somehow got one cannot pop a portal.
static TESTS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Mark this process as a test harness. Idempotent and safe to call from any
/// test constructor; never called by the binary's real path.
pub fn note_test_harness() {
    TESTS_ACTIVE.store(true, Ordering::SeqCst);
}

/// Whether the test harness has announced itself.
pub fn tests_active() -> bool {
    cfg!(test) || TESTS_ACTIVE.load(Ordering::SeqCst)
}

/// Whether the test harness is active, which the real picker's call sites must
/// refuse. A debug build stops on the assertion with the fix in its message; a
/// release build compiles it out, so every call site also returns early: no
/// subprocess and no D-Bus activation happens in either. No `panic!` in
/// production code (the crate denies it), and the guard still fires before a
/// chooser could be spawned.
fn refuse_in_tests() -> bool {
    let active = tests_active();
    debug_assert!(
        !active,
        "SystemPicker must never be constructed or run in tests; install \
         attachment::FakePicker instead (see attachment/picker.rs)"
    );
    if active {
        eprintln!("beeper-lite-rune: refusing the system picker in a test harness");
    }
    active
}

/// What kind of file the chooser is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    Photo,
    File,
    Voice,
}

impl PickKind {
    /// The menu label / dialog title.
    pub fn label(self) -> &'static str {
        match self {
            PickKind::Photo => "Photo",
            PickKind::File => "File",
            PickKind::Voice => "Voice note",
        }
    }

    /// The dialog's file filter, as `zenity` spells it.
    fn filter(self) -> Option<&'static str> {
        match self {
            PickKind::Photo => {
                Some("Images | *.png *.jpg *.jpeg *.gif *.webp *.bmp *.heic *.heif *.avif")
            }
            PickKind::File => None,
            PickKind::Voice => {
                Some("Audio | *.ogg *.oga *.opus *.mp3 *.m4a *.aac *.wav *.flac *.webm")
            }
        }
    }

    /// Whether a file of this kind is accepted.
    pub fn accepts(self, path: &Path) -> bool {
        match self {
            PickKind::Photo => is_image_path(path),
            PickKind::Voice => is_voice_path(path),
            PickKind::File => true,
        }
    }
}

/// A chosen file, as plain data: the app reads bytes and checks the budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedFile {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

impl PickedFile {
    /// A picked file from a path, with its size when the metadata is readable.
    pub fn at(path: impl Into<PathBuf>) -> Option<PickedFile> {
        let path = path.into();
        let name = path.file_name()?.to_string_lossy().to_string();
        let size = std::fs::metadata(&path).ok().map(|m| m.len())?;
        if !path.is_file() {
            return None;
        }
        Some(PickedFile { path, name, size })
    }

    /// A file of exactly `size` bytes that does not have to exist: the size
    /// gate is what is under test, and a sparse file would be wasteful.
    pub fn with_size(path: impl Into<PathBuf>, name: impl Into<String>, size: u64) -> PickedFile {
        PickedFile {
            path: path.into(),
            name: name.into(),
            size,
        }
    }

    /// The staged row's deterministic default fixture for a kind.
    ///
    /// These live under `tests/fixtures` and exist in the source tree, so a
    /// headless scene (`--snap`) and an integration test stage the same file.
    /// The real binary never calls this: it has [`SystemPicker`].
    pub fn fixture(kind: PickKind) -> PickedFile {
        let name = match kind {
            PickKind::Photo => "attach-photo.png",
            PickKind::File => "attach-notes.pdf",
            PickKind::Voice => "attach-voice.ogg",
        };
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name);
        PickedFile::at(&path).unwrap_or_else(|| PickedFile {
            path,
            name: name.to_string(),
            size: 1024,
        })
    }
}

/// The seam. A picker answers with a file or a cancel (`None`).
pub trait FilePicker {
    /// A short name for traces, tests and the menu's hint.
    fn label(&self) -> &'static str;

    /// Open the chooser for `kind`. Implementations must be cheap to call from
    /// the UI thread: the real one blocks on a subprocess, like the GTK dialog
    /// did.
    fn pick(&self, kind: PickKind) -> Option<PickedFile>;
}

/// The test/headless picker: answers from a queue, then a per-kind fixture.
///
/// Never touches the filesystem beyond `metadata` on a fixture, never spawns a
/// process and never has a portal.
pub struct FakePicker {
    queued: Mutex<VecDeque<PickedFile>>,
    /// Return `None` (a cancel) instead of the per-kind fixture once the queue
    /// is empty. Tests that prove "cancel stages nothing" set this.
    pub cancel_when_empty: bool,
}

impl Default for FakePicker {
    fn default() -> Self {
        FakePicker {
            queued: Mutex::new(VecDeque::new()),
            cancel_when_empty: false,
        }
    }
}

impl FakePicker {
    /// A fake that answers with `files` in order.
    pub fn returning(files: impl IntoIterator<Item = PickedFile>) -> FakePicker {
        FakePicker {
            queued: Mutex::new(files.into_iter().collect()),
            cancel_when_empty: false,
        }
    }

    /// A fake that always cancels: no portal, no file, no stage.
    pub fn cancelling() -> FakePicker {
        FakePicker {
            queued: Mutex::new(VecDeque::new()),
            cancel_when_empty: true,
        }
    }

    /// Queue one answer, for a test that drives the menu twice.
    pub fn push(&self, file: PickedFile) {
        if let Ok(mut queue) = self.queued.lock() {
            queue.push_back(file);
        }
    }
}

impl FilePicker for FakePicker {
    fn label(&self) -> &'static str {
        "fixture picker"
    }

    fn pick(&self, kind: PickKind) -> Option<PickedFile> {
        if let Ok(mut queue) = self.queued.lock()
            && let Some(file) = queue.pop_front()
        {
            return Some(file);
        }
        if self.cancel_when_empty {
            None
        } else {
            Some(PickedFile::fixture(kind))
        }
    }
}

/// The real chooser: `zenity` first, then `kdialog`.
///
/// A subprocess with `--file-selection` is deliberately boring: no new crate,
/// no ashpd, no portal handle of our own, and no D-Bus activation unless the
/// user actually clicked Attach in the real window. When neither dialog exists
/// the picker answers `None` (the UI says so) instead of guessing a path.
pub struct SystemPicker;

impl SystemPicker {
    /// The binary's picker. Refuses under the test harness by design.
    pub fn new() -> SystemPicker {
        let _ = refuse_in_tests();
        SystemPicker
    }

    fn run(program: &str, kind: PickKind) -> Option<PathBuf> {
        let mut cmd = std::process::Command::new(program);
        if program.ends_with("kdialog") {
            cmd.arg("--getopenfilename").arg(".");
            if let Some(filter) = kind.filter() {
                cmd.arg("--filter").arg(filter);
            }
        } else {
            cmd.arg("--file-selection")
                .arg(format!("--title=Attach a {}", kind.label().to_lowercase()));
            if let Some(filter) = kind.filter() {
                cmd.arg(format!("--file-filter={filter}"));
            }
        }
        let out = cmd.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().next()?.trim();
        if line.is_empty() {
            return None;
        }
        Some(PathBuf::from(line))
    }
}

impl FilePicker for SystemPicker {
    fn label(&self) -> &'static str {
        "system picker"
    }

    fn pick(&self, kind: PickKind) -> Option<PickedFile> {
        if refuse_in_tests() {
            return None;
        }
        let path =
            SystemPicker::run("zenity", kind).or_else(|| SystemPicker::run("kdialog", kind))?;
        PickedFile::at(path)
    }
}

/// The staging gate, shared by the picker, drops and pastes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    TooLarge { size: u64, limit: u64 },
    WrongKind,
    Unreadable,
}

impl Refusal {
    /// The toast text; the reason is a value, not a sentence buried in a call site.
    pub fn toast(self) -> String {
        match self {
            Refusal::TooLarge { size, limit } => format!(
                "That file is {} — the server allows {}",
                super::format_size(size),
                super::format_size(limit)
            ),
            Refusal::WrongKind => "That file does not fit this attachment kind".to_string(),
            Refusal::Unreadable => "Could not read that file".to_string(),
        }
    }
}

/// Check a picked file against the server's mocked media config.
pub fn check_size(size: u64, limit: u64) -> Result<(), Refusal> {
    if limit == 0 {
        // A server that advertises nothing: use the documented default rather
        // than refusing every file.
        return Ok(());
    }
    if size > limit {
        Err(Refusal::TooLarge { size, limit })
    } else {
        Ok(())
    }
}

/// The mock server's default, exposed for tests and fixture builders.
pub const MOCK_MAX_UPLOAD: u64 = DEFAULT_MAX_UPLOAD;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fake_picker_answers_from_its_queue_then_the_fixture() {
        let fake = FakePicker::returning([
            PickedFile::with_size("/tmp/a.txt", "a.txt", 10),
            PickedFile::with_size("/tmp/b.txt", "b.txt", 20),
        ]);
        assert_eq!(
            fake.pick(PickKind::File).map(|f| f.name),
            Some("a.txt".into())
        );
        assert_eq!(
            fake.pick(PickKind::File).map(|f| f.name),
            Some("b.txt".into())
        );
        let fixture = fake.pick(PickKind::Photo).expect("fixture");
        assert!(fixture.name.ends_with(".png"));
    }

    #[test]
    fn a_cancelling_picker_stages_nothing() {
        let fake = FakePicker::cancelling();
        assert!(fake.pick(PickKind::File).is_none());
    }

    #[test]
    fn the_size_gate_says_which_limit_was_hit() {
        assert!(check_size(10, 100).is_ok());
        assert_eq!(
            check_size(101, 100),
            Err(Refusal::TooLarge {
                size: 101,
                limit: 100
            })
        );
        assert!(
            check_size(u64::MAX, 0).is_ok(),
            "no advertised limit refuses nothing"
        );
        let text = check_size(2 * 1024 * 1024, 1024 * 1024)
            .expect_err("too large")
            .toast();
        assert!(text.contains("2.0 MB") && text.contains("1.0 MB"), "{text}");
    }

    #[test]
    #[should_panic(expected = "SystemPicker must never be constructed or run in tests")]
    fn the_real_picker_refuses_the_test_harness() {
        note_test_harness();
        let _ = SystemPicker::new();
    }

    #[test]
    fn kinds_accept_what_their_menu_says() {
        assert!(PickKind::Photo.accepts(Path::new("x.png")));
        assert!(!PickKind::Photo.accepts(Path::new("x.pdf")));
        assert!(PickKind::Voice.accepts(Path::new("x.m4a")));
        assert!(PickKind::File.accepts(Path::new("x.anything")));
    }
}
