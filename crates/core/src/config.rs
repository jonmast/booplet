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
    pub fn remove_stores(&self) -> Result<()> {
        let _ = std::fs::remove_file(self.store_key_marker());
        for path in [self.state_db(), self.cache_db()] {
            for suffix in ["", "-wal", "-shm"] {
                let p = PathBuf::from(format!("{}{suffix}", path.display()));
                match std::fs::remove_file(&p) {
                    Ok(()) => tracing::debug!(path = %p.display(), "removed"),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e).with_context(|| format!("removing {}", p.display())),
                }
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
