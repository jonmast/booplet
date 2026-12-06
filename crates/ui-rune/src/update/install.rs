//! Where the installed app lives, where an update is staged, and the swap.
//!
//! The rules (docs/research/auto-update.md):
//!
//! * The running executable must be inside a `.app` bundle, not under an
//!   `AppTranslocation` mount (Gatekeeper's read-only copy of a quarantined
//!   app), and the bundle's folder must be writable by this user.
//! * An update is unpacked into `<folder>/.booplet-update/<build>/`, a sibling
//!   of the bundle, so the swap is a rename on one volume.
//! * The swap exchanges the two directories: the new app takes the installed
//!   path and the old one moves into the staging folder, which the next start
//!   deletes. Nothing is deleted while the old app is still running from it.
//!
//! Everything except [`swap`]'s `renamex_np` call is platform-neutral and is
//! tested on Linux against a temp directory.

use std::path::{Path, PathBuf};

/// The hidden staging folder beside the installed bundle.
pub const STAGING_DIR: &str = ".booplet-update";

/// Where an old bundle waits during the two-rename fallback.
const ASIDE: &str = "previous.app";

/// What the running executable's location allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// A bundle at this path whose folder we can write.
    Installable(PathBuf),
    /// Not inside a `.app` (a bare `cargo run` binary, the Nix package).
    NotABundle,
    /// Gatekeeper is running a read-only translocated copy.
    Translocated,
    /// The bundle's folder is not writable by this user.
    ReadOnly(PathBuf),
}

impl Location {
    /// Why an update cannot be installed here, for the status line.
    pub fn problem(&self) -> Option<String> {
        match self {
            Location::Installable(_) => None,
            Location::NotABundle => Some("Not running from an app bundle".into()),
            Location::Translocated => Some(
                "macOS is running a quarantined copy; move Booplet to Applications and reopen it"
                    .into(),
            ),
            Location::ReadOnly(dir) => Some(format!(
                "{} is not writable; move Booplet to a folder you own",
                dir.display()
            )),
        }
    }
}

/// `X.app/Contents/MacOS/<exe>` → `X.app`.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| bundle.to_path_buf())
}

/// Whether `path` is under Gatekeeper's translocation mount.
pub fn is_translocated(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == "AppTranslocation")
}

/// Classify the executable's location. `probe_write` creates (and keeps) the
/// staging folder, which is the real writability test: a permission bit check
/// would miss a read-only volume or an ACL.
pub fn locate(exe: &Path) -> Location {
    if is_translocated(exe) {
        return Location::Translocated;
    }
    let Some(bundle) = bundle_of(exe) else {
        return Location::NotABundle;
    };
    let Some(folder) = bundle.parent() else {
        return Location::NotABundle;
    };
    match std::fs::create_dir_all(folder.join(STAGING_DIR)) {
        Ok(()) => Location::Installable(bundle),
        Err(_) => Location::ReadOnly(folder.to_path_buf()),
    }
}

/// `<folder>/.booplet-update` for the installed `bundle`.
pub fn staging_root(bundle: &Path) -> PathBuf {
    bundle
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .join(STAGING_DIR)
}

/// The empty folder one build is unpacked into.
pub fn staging_for(bundle: &Path, build: u64) -> PathBuf {
    staging_root(bundle).join(build.to_string())
}

/// Remove everything a previous update left: an old bundle swapped out, or a
/// half-finished download. Called at start, before any new check.
pub fn sweep(bundle: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(staging_root(bundle)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The one `.app` an archive unpacked to. Anything else (no bundle, two
/// bundles) is a malformed archive.
pub fn single_app(dir: &Path) -> Result<PathBuf, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("cannot read the update: {e}"))?;
    let mut apps = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "app") && path.is_dir() {
            apps.push(path);
        }
    }
    match apps.len() {
        1 => Ok(apps.remove(0)),
        0 => Err("the update archive holds no app".into()),
        n => Err(format!("the update archive holds {n} apps")),
    }
}

/// Check the staged bundle's Info.plist values against the signed manifest.
pub fn check_bundle_info(
    identifier: &str,
    version: &str,
    expected_id: &str,
    expected_build: u64,
) -> Result<(), String> {
    if identifier.trim() != expected_id {
        return Err(format!(
            "the update is for {} rather than {expected_id}",
            identifier.trim()
        ));
    }
    if version.trim().parse::<u64>().ok() != Some(expected_build) {
        return Err(format!(
            "the update's bundle version {} is not the signed build {expected_build}",
            version.trim()
        ));
    }
    Ok(())
}

/// Exchange `installed` and `staged`: afterwards `installed` holds the new app
/// and `staged` the old one. On macOS this is one atomic `renamex_np` with
/// `RENAME_SWAP` (APFS); elsewhere, or where the volume refuses it, two renames
/// with a rollback if the second fails.
pub fn swap(installed: &Path, staged: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        match swap_atomic(installed, staged) {
            Ok(()) => return Ok(()),
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::ENOTSUP) | Some(libc::EINVAL) | Some(libc::EXDEV)
                ) => {}
            Err(error) => return Err(error),
        }
    }
    swap_by_rename(installed, staged)
}

#[cfg(target_os = "macos")]
fn swap_atomic(installed: &Path, staged: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(staged.as_os_str().as_bytes())?;
    let to = CString::new(installed.as_os_str().as_bytes())?;
    // SAFETY: both pointers are valid NUL-terminated paths for the call's
    // duration; renamex_np does not retain them.
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// The portable swap. Not atomic: between the two renames `installed` does not
/// exist, which is harmless because the running app holds its files open and
/// nothing else launches it in that instant.
pub fn swap_by_rename(installed: &Path, staged: &Path) -> std::io::Result<()> {
    swap_with(installed, staged, |from, to| std::fs::rename(from, to))
}

fn swap_with(
    installed: &Path,
    staged: &Path,
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if !staged.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "the staged update is missing",
        ));
    }
    let aside = staged
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(ASIDE);
    match std::fs::remove_dir_all(&aside) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    rename(installed, &aside)?;
    if let Err(error) = rename(staged, installed) {
        // Put the old app back before reporting: never leave no app installed.
        rename(&aside, installed)?;
        return Err(error);
    }
    // The old bundle takes the staged path, as RENAME_SWAP leaves it.
    rename(&aside, staged)
}

/// The detached relaunch: wait until `pid` has exited (the single-instance
/// check would otherwise hand the launch back to the old process), then open
/// the bundle. The bundle path is an argument, never part of the script text.
pub const RELAUNCH_SCRIPT: &str =
    "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$2\"";

pub fn relaunch_args(pid: u32, bundle: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "-c".into(),
        RELAUNCH_SCRIPT.into(),
        "booplet-relaunch".into(),
        pid.to_string().into(),
        bundle.as_os_str().to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "booplet-update-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_app(at: &Path, marker: &str) {
        std::fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        std::fs::write(at.join("Contents/MacOS/booplet-rune"), marker).unwrap();
    }

    fn marker(at: &Path) -> String {
        std::fs::read_to_string(at.join("Contents/MacOS/booplet-rune")).unwrap()
    }

    #[test]
    fn the_bundle_is_three_levels_above_the_executable() {
        assert_eq!(
            bundle_of(Path::new(
                "/Applications/Booplet.app/Contents/MacOS/booplet-rune"
            )),
            Some(PathBuf::from("/Applications/Booplet.app"))
        );
        assert_eq!(bundle_of(Path::new("/usr/bin/booplet-rune")), None);
        assert_eq!(
            bundle_of(Path::new("/x/Booplet/Contents/MacOS/booplet-rune")),
            None,
            "the folder must be a .app"
        );
        assert_eq!(
            bundle_of(Path::new("/x/Booplet.app/Contents/Resources/booplet-rune")),
            None
        );
    }

    #[test]
    fn a_translocated_or_bare_binary_cannot_update() {
        let exe = Path::new(
            "/private/var/folders/ab/T/AppTranslocation/1234/d/Booplet.app/Contents/MacOS/booplet-rune",
        );
        assert!(is_translocated(exe));
        assert_eq!(locate(exe), Location::Translocated);
        assert!(
            Location::Translocated
                .problem()
                .unwrap()
                .contains("Applications")
        );
        assert_eq!(
            locate(Path::new("/nix/store/x/bin/booplet-rune")),
            Location::NotABundle
        );
    }

    #[test]
    fn a_writable_folder_is_installable_and_gets_a_staging_dir() {
        let dir = temp_dir("locate");
        let app = dir.join("Booplet.app");
        fake_app(&app, "old");
        let exe = app.join("Contents/MacOS/booplet-rune");
        assert_eq!(locate(&exe), Location::Installable(app.clone()));
        assert!(dir.join(STAGING_DIR).is_dir());
        assert_eq!(
            staging_for(&app, 42),
            dir.join(".booplet-update").join("42")
        );
        assert_eq!(Location::Installable(app).problem(), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn swap_exchanges_the_bundles_and_sweep_removes_the_old_one() {
        let dir = temp_dir("swap");
        let installed = dir.join("Booplet.app");
        fake_app(&installed, "old");
        let staged_dir = staging_for(&installed, 7);
        let staged = staged_dir.join("Booplet.app");
        fake_app(&staged, "new");

        swap(&installed, &staged).unwrap();
        assert_eq!(marker(&installed), "new");
        assert_eq!(marker(&staged), "old", "the old bundle waits in staging");
        assert!(!staged_dir.join(ASIDE).exists());

        sweep(&installed).unwrap();
        assert!(!staging_root(&installed).exists());
        assert_eq!(marker(&installed), "new");
        sweep(&installed).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_stage_leaves_the_installed_app_alone() {
        let dir = temp_dir("missing");
        let installed = dir.join("Booplet.app");
        fake_app(&installed, "old");
        let staged = staging_for(&installed, 8).join("Booplet.app");
        assert!(swap_by_rename(&installed, &staged).is_err());
        assert_eq!(marker(&installed), "old");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_failed_second_rename_rolls_back() {
        let dir = temp_dir("rollback");
        let installed = dir.join("Booplet.app");
        fake_app(&installed, "old");
        let staged_dir = staging_for(&installed, 9);
        let staged = staged_dir.join("Booplet.app");
        fake_app(&staged, "new");
        // The second rename (staged → installed) fails; the first is undone.
        let mut calls = 0;
        let result = swap_with(&installed, &staged, |from, to| {
            calls += 1;
            if calls == 2 {
                return Err(std::io::Error::other("injected"));
            }
            std::fs::rename(from, to)
        });
        assert!(result.is_err());
        assert_eq!(calls, 3, "move aside, fail, move back");
        assert_eq!(marker(&installed), "old");
        assert_eq!(marker(&staged), "new", "the stage is untouched");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn exactly_one_app_must_come_out_of_the_archive() {
        let dir = temp_dir("single");
        assert!(single_app(&dir).is_err());
        fake_app(&dir.join("Booplet.app"), "x");
        std::fs::write(dir.join("README"), "x").unwrap();
        assert_eq!(single_app(&dir).unwrap(), dir.join("Booplet.app"));
        fake_app(&dir.join("Other.app"), "y");
        assert!(single_app(&dir).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_bundle_must_be_ours_and_the_signed_build() {
        assert_eq!(
            check_bundle_info("com.booplet.rune\n", "1234\n", "com.booplet.rune", 1234),
            Ok(())
        );
        assert!(check_bundle_info("com.evil", "1234", "com.booplet.rune", 1234).is_err());
        assert!(check_bundle_info("com.booplet.rune", "1233", "com.booplet.rune", 1234).is_err());
        assert!(check_bundle_info("com.booplet.rune", "1.2", "com.booplet.rune", 1234).is_err());
    }

    #[test]
    fn the_relaunch_passes_the_path_as_an_argument() {
        let args = relaunch_args(4242, Path::new("/Applications/Boo \"$(x)\".app"));
        assert_eq!(args[0], "-c");
        assert_eq!(args[1], RELAUNCH_SCRIPT);
        assert_eq!(args[3], "4242");
        assert_eq!(args[4], "/Applications/Boo \"$(x)\".app");
        assert!(!RELAUNCH_SCRIPT.contains("Applications"));
    }
}
