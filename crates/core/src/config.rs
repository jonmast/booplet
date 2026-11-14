//! Paths and defaults. One data dir, no GNOME dependencies.
//!
//! Everything lives under `$XDG_DATA_HOME/beeper-lite` (normally
//! `~/.local/share/beeper-lite`). The directory is 0700 and every secret file
//! is written 0600 (the CLI additionally sets umask 0077 at startup).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub const APP_DIR_NAME: &str = "beeper-lite";
pub const DEFAULT_DOMAIN: &str = "beeper.com";

#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub domain: String,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let data_dir = std::env::var_os("BEEPERLITE_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| dirs_data_dir().map(|d| d.join(APP_DIR_NAME)))
            .context("could not determine a data directory (set HOME or BEEPERLITE_DATA_DIR)")?;
        let domain = std::env::var("BEEPERLITE_DOMAIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_DOMAIN.to_owned());
        Ok(Self { data_dir, domain })
    }

    #[cfg(test)]
    pub fn for_test(dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: dir.into(),
            domain: DEFAULT_DOMAIN.to_owned(),
        }
    }

    /// The data dir used when `BEEPERLITE_DATA_DIR` is not set.
    pub fn default_data_dir() -> Option<PathBuf> {
        dirs_data_dir().map(|d| d.join(APP_DIR_NAME))
    }

    /// Stable identifier for this store, used to scope Secret Service items.
    ///
    /// The session record must never be shared between two data dirs: opening a
    /// throwaway store with the real account's token creates a second Olm
    /// account for the same device id and can replace that device's server-side
    /// keys. Canonicalising also keeps symlinked paths consistent.
    pub fn data_dir_scope(&self) -> String {
        scope_of(&self.data_dir)
    }

    /// Is this the normal store (and therefore allowed to adopt a legacy,
    /// unscoped Secret Service record)?
    pub fn is_default_data_dir(&self) -> bool {
        Self::default_data_dir().is_some_and(|default| scope_of(&default) == self.data_dir_scope())
    }

    pub fn homeserver(&self) -> String {
        format!("https://matrix.{}", self.domain)
    }

    pub fn api_base(&self) -> String {
        format!("https://api.{}", self.domain)
    }

    pub fn state_db(&self) -> PathBuf {
        self.data_dir.join("matrix-sdk-state.sqlite3")
    }

    pub fn cache_db(&self) -> PathBuf {
        self.data_dir.join("matrix-sdk-cache.sqlite3")
    }

    /// Marks stores created with the fast raw-key setup (new-style sessions).
    /// Legacy stores were created with a passphrase (slow KDF) and have no
    /// marker; they keep using that path.
    pub fn store_key_marker(&self) -> PathBuf {
        self.data_dir.join("store-key-v1")
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        std::fs::create_dir_all(&self.data_dir)
            .with_context(|| format!("creating {}", self.data_dir.display()))?;
        set_private_dir(&self.data_dir)?;
        Ok(())
    }

    /// Remove the local Matrix stores. Their passphrase lives in the session
    /// record, so once that is gone the databases are unreadable anyway. The
    /// fast-key marker is removed with them so a fresh login starts clean.
    ///
    /// matrix-sdk 0.19's SQLite store path is a *directory* containing
    /// `matrix-sdk-state.sqlite3` and `matrix-sdk-crypto.sqlite3`, so plain
    /// `remove_file` is not enough.
    pub fn remove_stores(&self) -> Result<()> {
        let _ = remove_path(&self.store_key_marker());
        for path in [self.state_db(), self.cache_db()] {
            remove_path(&path)?;
            for suffix in ["-wal", "-shm"] {
                let p = PathBuf::from(format!("{}{suffix}", path.display()));
                remove_path(&p)?;
            }
        }
        Ok(())
    }
}

fn dirs_data_dir() -> Option<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(x);
        if p.is_absolute() {
            return Some(p);
        }
    }
    std::env::var_os("HOME").map(|h| Path::new(&h).join(".local").join("share"))
}

fn scope_of(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| {
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(path))
                    .unwrap_or_else(|_| path.to_path_buf())
            }
        })
        .to_string_lossy()
        .into_owned()
}

fn remove_path(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            std::fs::remove_dir_all(path).with_context(|| format!("removing {}", path.display()))
        }
        Ok(_) => std::fs::remove_file(path).with_context(|| format!("removing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("inspecting {}", path.display())),
    }
}

#[cfg(unix)]
fn set_private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(0o700);
    std::fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(not(unix))]
fn set_private_dir(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_scope_distinguishes_stores() {
        let a = Config::for_test("/tmp/beeper-lite-scope-a");
        let b = Config::for_test("/tmp/beeper-lite-scope-b");
        assert_eq!(a.data_dir_scope(), a.data_dir_scope());
        assert_ne!(a.data_dir_scope(), b.data_dir_scope());
        // A throwaway store must never be allowed to adopt the real session.
        assert!(!a.is_default_data_dir());
        assert!(!b.is_default_data_dir());
    }

    #[test]
    fn remove_stores_handles_directory_stores() {
        let dir = std::env::temp_dir().join(format!(
            "beeper-lite-store-rm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config = Config::for_test(&dir);
        config.ensure_dirs().unwrap();
        // matrix-sdk 0.19 stores are directories with the real sqlite files
        // inside; the old remove_file implementation failed on them.
        std::fs::create_dir_all(config.state_db()).unwrap();
        std::fs::write(config.state_db().join("matrix-sdk-crypto.sqlite3"), b"x").unwrap();
        std::fs::create_dir_all(config.cache_db()).unwrap();
        std::fs::write(config.store_key_marker(), b"").unwrap();

        config.remove_stores().unwrap();
        assert!(!config.state_db().exists());
        assert!(!config.cache_db().exists());
        assert!(!config.store_key_marker().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
