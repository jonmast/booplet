//! XDG autostart (booplet-dj1): the one desktop entry that launches Booplet at
//! login, and the only code that writes or removes it.
//!
//! The contract is the freedesktop **Desktop Application Autostart
//! Specification** (<https://specifications.freedesktop.org/autostart-spec/>):
//! an application autostarts by placing a `.desktop` file in
//! `$XDG_CONFIG_HOME/autostart` (default `$HOME/.config/autostart`), with a
//! `[Desktop Entry]` group whose `Type` is `Application` and whose `Exec` names
//! the program. The entry here runs `<exe> --hidden`, so a login starts the app
//! in the tray; [`crate::app::AppState::start_hidden`] keeps that honest by
//! staying visible when close-to-tray cannot hide the window.
//!
//! **Ownership.** Booplet only ever removes an entry it wrote. Its entry
//! carries `X-Booplet-Managed=true`; a file without that line is the user's own
//! (or a hand-edit that took the marker out), so [`install`] does not overwrite
//! it and [`remove`] does not delete it. The marker is the contract, not a
//! checksum: an upgrade that changes the executable path still owns its file.
//!
//! **No toolkit.** This is plain file I/O: no Qt, no GTK, no `xdg-autostart`
//! crate, and no new dependency. Everything except [`default_dir`] and
//! [`apply`] is pure or takes its directory explicitly, so tests write into a
//! throwaway directory and never touch the developer's `~/.config`.

use std::path::{Path, PathBuf};

/// The file name the spec's autostart directory holds for this app.
pub const FILE_NAME: &str = "booplet.desktop";

/// The marker line that makes an entry ours. A file without it is never
/// overwritten or deleted.
pub const MANAGED_KEY: &str = "X-Booplet-Managed";

/// The launch flag the entry passes; `main` reads it as "start in the tray".
pub const HIDDEN_FLAG: &str = "--hidden";

/// What [`install`], [`remove`] or [`apply`] did, for the settings toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The entry was written (new, or ours and refreshed).
    Written,
    /// Our entry was deleted.
    Removed,
    /// An entry exists but is not ours: left exactly as it is.
    LeftAlone,
    /// Nothing to do: the entry is already current, or there was none to remove.
    Nothing,
    /// No config directory could be resolved (no `XDG_CONFIG_HOME` and no
    /// `HOME`), so nothing was attempted.
    Unavailable,
}

/// The autostart directory for the two XDG variables, per the spec.
///
/// `$XDG_CONFIG_HOME` wins when it is a non-empty **absolute** path; the spec
/// says a relative value is invalid and must be ignored, so it falls back to
/// `$HOME/.config`. An empty or missing `HOME` leaves nothing to write into.
pub fn dir_from(xdg_config_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let absolute = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = match absolute(xdg_config_home) {
        Some(config) => config,
        None => absolute(home)?.join(".config"),
    };
    Some(base.join("autostart"))
}

/// This process's autostart directory from the environment.
pub fn default_dir() -> Option<PathBuf> {
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    let home = std::env::var("HOME").ok();
    dir_from(xdg.as_deref(), home.as_deref())
}

/// The entry's path inside `dir`.
pub fn entry_path(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

/// The desktop entry's content for `exe`.
///
/// `Version` is the desktop-entry format version (1.0), not this app's. The
/// `X-GNOME-Autostart-enabled` key is GNOME's opt-out switch; it is harmless to
/// the other implementations and keeps the entry on where GNOME reads it.
pub fn entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Booplet\n\
         Comment=Beeper desktop client\n\
         Exec={} {HIDDEN_FLAG}\n\
         Terminal=false\n\
         Categories=Network;InstantMessaging;\n\
         X-GNOME-Autostart-enabled=true\n\
         {MANAGED_KEY}=true\n",
        exec_arg(exe)
    )
}

/// `exe` as one `Exec` argument: always double-quoted, with the Desktop Entry
/// spec's reserved characters escaped and a literal `%` doubled (a single `%`
/// starts a field code such as `%f`).
fn exec_arg(exe: &Path) -> String {
    let mut out = String::with_capacity(exe.as_os_str().len() + 2);
    out.push('"');
    for c in exe.to_string_lossy().chars() {
        match c {
            '%' => out.push_str("%%"),
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether an existing entry is Booplet's own (the marker line is present).
pub fn is_managed(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.strip_prefix(MANAGED_KEY)
            .and_then(|rest| rest.strip_prefix('='))
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
    })
}

/// Write the entry for `exe` into `dir`.
///
/// Creates the directory (the spec says the autostart directory may not exist
/// yet). An entry already carrying our marker is refreshed in place; one
/// without it is the user's and is left alone.
pub fn install(dir: &Path, exe: &Path) -> std::io::Result<Outcome> {
    let path = entry_path(dir);
    let wanted = entry(exe);
    match std::fs::read_to_string(&path) {
        Ok(existing) if existing == wanted => return Ok(Outcome::Nothing),
        Ok(existing) if !is_managed(&existing) => return Ok(Outcome::LeftAlone),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(&path, wanted)?;
    Ok(Outcome::Written)
}

/// Remove our entry from `dir`, leaving any other file alone.
pub fn remove(dir: &Path) -> std::io::Result<Outcome> {
    let path = entry_path(dir);
    match std::fs::read_to_string(&path) {
        Ok(existing) if is_managed(&existing) => {
            std::fs::remove_file(&path)?;
            Ok(Outcome::Removed)
        }
        Ok(_) => Ok(Outcome::LeftAlone),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Outcome::Nothing),
        Err(error) => Err(error),
    }
}

/// The program the entry runs.
///
/// The packaged app installs a `booplet` launcher beside `booplet-rune`: the
/// launcher takes the single-instance live lock and carries the wrapper's
/// library paths, so the entry names it (bare, resolved through `$PATH` exactly
/// as the package's own desktop entry does) instead of the wrapped binary. A
/// development build has no sibling launcher, so its absolute path is written.
pub fn exec_program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let launcher = exe.parent()?.join("booplet");
    if launcher.is_file() {
        return Some(PathBuf::from("booplet"));
    }
    Some(exe)
}

/// Turn the "Start on login" preference into the file: install when `on`,
/// remove when off. `None` (no config directory) is [`Outcome::Unavailable`],
/// never an error.
pub fn apply(dir: Option<&Path>, on: bool) -> std::io::Result<Outcome> {
    let Some(dir) = dir else {
        return Ok(Outcome::Unavailable);
    };
    if !on {
        return remove(dir);
    }
    let Some(program) = exec_program() else {
        return Ok(Outcome::Unavailable);
    };
    install(dir, &program)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "booplet-autostart-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn the_entry_is_an_xdg_application_that_starts_hidden() {
        let dir = PathBuf::from("/home/u/.config/autostart");
        assert_eq!(entry_path(&dir), dir.join("booplet.desktop"));

        let text = entry(Path::new("/usr/bin/booplet-rune"));
        assert!(text.starts_with("[Desktop Entry]\n"), "{text}");
        assert!(text.contains("Type=Application\n"), "{text}");
        assert!(text.contains("Name=Booplet\n"), "{text}");
        assert!(
            text.contains("Exec=\"/usr/bin/booplet-rune\" --hidden\n"),
            "the entry runs the binary with the hidden flag: {text}"
        );
        assert!(
            text.contains("X-Booplet-Managed=true\n"),
            "the entry says it is ours: {text}"
        );
        assert!(text.contains("X-GNOME-Autostart-enabled=true\n"), "{text}");
        assert!(is_managed(&text));
    }

    #[test]
    fn the_exec_line_quotes_reserved_characters_and_doubles_percent() {
        let text = entry(Path::new("/opt/Booplet Dev/100%/bin"));
        assert!(
            text.contains("Exec=\"/opt/Booplet Dev/100%%/bin\" --hidden\n"),
            "{text}"
        );
        // A quote and a dollar sign are escaped inside the quoted argument.
        let text = entry(Path::new("/opt/a \"b\" $c/bin"));
        assert!(
            text.contains("Exec=\"/opt/a \\\"b\\\" \\$c/bin\" --hidden\n"),
            "{text}"
        );
    }

    #[test]
    fn xdg_config_home_wins_and_home_is_the_fallback() {
        assert_eq!(
            dir_from(Some("/xdg"), Some("/home/u")),
            Some(PathBuf::from("/xdg/autostart"))
        );
        assert_eq!(
            dir_from(None, Some("/home/u")),
            Some(PathBuf::from("/home/u/.config/autostart")),
            "the spec's default when XDG_CONFIG_HOME is unset"
        );
        assert_eq!(
            dir_from(Some("   "), Some("/home/u")),
            Some(PathBuf::from("/home/u/.config/autostart")),
            "an empty XDG_CONFIG_HOME means unset"
        );
        assert_eq!(
            dir_from(Some("relative/config"), Some("/home/u")),
            Some(PathBuf::from("/home/u/.config/autostart")),
            "the spec says a relative path is invalid and must be ignored"
        );
        assert_eq!(dir_from(None, None), None, "no HOME means nowhere to write");
        assert_eq!(dir_from(Some(""), Some("")), None);
    }

    #[test]
    fn install_writes_and_remove_deletes_only_our_entry() {
        let dir = temp_dir("round-trip");
        let exe = Path::new("/usr/bin/booplet-rune");

        assert_eq!(install(&dir, exe).unwrap(), Outcome::Written);
        let path = entry_path(&dir);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), entry(exe));
        assert_eq!(
            install(&dir, exe).unwrap(),
            Outcome::Nothing,
            "a current entry is not rewritten"
        );
        assert_eq!(remove(&dir).unwrap(), Outcome::Removed);
        assert!(!path.exists());
        assert_eq!(remove(&dir).unwrap(), Outcome::Nothing, "already gone");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_reinstall_refreshes_a_stale_managed_entry() {
        let dir = temp_dir("refresh");
        std::fs::create_dir_all(&dir).unwrap();
        // Our entry from an older install: same marker, old executable.
        std::fs::write(
            entry_path(&dir),
            entry(Path::new("/nix/store/old/bin/booplet-rune")),
        )
        .unwrap();
        assert_eq!(
            install(&dir, Path::new("/usr/bin/booplet-rune")).unwrap(),
            Outcome::Written
        );
        let text = std::fs::read_to_string(entry_path(&dir)).unwrap();
        assert!(text.contains("Exec=\"/usr/bin/booplet-rune\" --hidden"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_entry_without_our_marker_is_never_touched() {
        let dir = temp_dir("user-file");
        std::fs::create_dir_all(&dir).unwrap();
        let user = "[Desktop Entry]\nType=Application\nName=My Booplet\n\
                    Exec=booplet --some-other-flag\n";
        std::fs::write(entry_path(&dir), user).unwrap();

        assert_eq!(
            install(&dir, Path::new("/usr/bin/booplet-rune")).unwrap(),
            Outcome::LeftAlone,
            "a user's own entry is not overwritten"
        );
        assert_eq!(
            remove(&dir).unwrap(),
            Outcome::LeftAlone,
            "a user's own entry is not deleted"
        );
        assert_eq!(std::fs::read_to_string(entry_path(&dir)).unwrap(), user);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_user_edit_that_drops_the_marker_is_left_alone() {
        let dir = temp_dir("edited");
        assert_eq!(
            install(&dir, Path::new("/usr/bin/booplet-rune")).unwrap(),
            Outcome::Written
        );
        let path = entry_path(&dir);
        let edited = std::fs::read_to_string(&path)
            .unwrap()
            .replace("X-Booplet-Managed=true\n", "")
            + "OnlyShowIn=KDE;\n";
        std::fs::write(&path, &edited).unwrap();

        assert_eq!(remove(&dir).unwrap(), Outcome::LeftAlone);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_maps_the_preference_onto_the_file() {
        let dir = temp_dir("apply");
        assert_eq!(apply(Some(&dir), true).unwrap(), Outcome::Written);
        assert!(entry_path(&dir).exists());
        let text = std::fs::read_to_string(entry_path(&dir)).unwrap();
        assert!(
            text.contains(" --hidden\n"),
            "the entry always asks for a tray start: {text}"
        );
        assert_eq!(apply(Some(&dir), false).unwrap(), Outcome::Removed);
        assert!(!entry_path(&dir).exists());
        assert_eq!(
            apply(None, true).unwrap(),
            Outcome::Unavailable,
            "no config directory is a quiet no-op"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
