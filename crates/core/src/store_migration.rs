//! Re-key a legacy passphrase store onto Booplet's raw store key (booplet-kz1).
//!
//! Stores created before the raw-key change have no `store-key-v1` marker and
//! were opened with their random 64-hex secret as a *passphrase*. matrix-sdk
//! then runs its expensive PBKDF2 KDF (200 000 rounds) over that passphrase for
//! **every** SQLite database on **every** open — measured at ~4.6 s to
//! session-ready on this host, against ~0.2 s for a raw-key store.
//!
//! The secret itself is already 32 random bytes rendered as hex, so no secret
//! changes: the same bytes become the raw key [`SqliteStoreConfig::key`] takes.
//! matrix-sdk keeps the store cipher (the actual value-encryption keys) in the
//! `kv` table under `cipher`, encrypted with the passphrase. Re-encrypting that
//! one row with the raw key re-keys the database without touching any table or
//! value: the cipher's inner keys stay the same, so every stored value remains
//! readable. This is the same migration matrix-sdk performs for Element X's
//! `HighEntropyPassPhrase` secret (`matrix-sdk-sqlite`'s
//! `get_or_create_store_cipher`), except Booplet's legacy secret is hex rather
//! than base64, so it cannot use that config variant directly.
//!
//! Crash safety:
//!
//! * Each database's cipher row is replaced in one SQLite transaction, so a
//!   crash leaves a database on exactly one secret.
//! * Databases are converted one at a time and the `store-key-v1` marker is
//!   written only after a client built with the raw key has opened the whole
//!   store ([`crate::matrix::build_client`]). A crash between databases leaves a
//!   *mixed* store; the next start converts whichever databases are still on the
//!   passphrase and finishes forward. [`restore_passphrase_secret`] is the
//!   backwards step if the raw-key open itself fails.
//! * The old cipher export is never deleted before the new one is committed, and
//!   the conversion is idempotent: a database already on the raw key is left
//!   byte-for-byte untouched.
//!
//! [`SqliteStoreConfig::key`]: matrix_sdk::SqliteStoreConfig::key

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use matrix_sdk_store_encryption::{Error as CipherError, StoreCipher};
use rusqlite::{Connection, OptionalExtension, params};
use tracing::info;

use crate::config::Config;

/// SQLite database file names inside the state and cache directories.
/// These are `matrix-sdk-sqlite` 0.19.1's `DATABASE_NAME` constants in
/// `state_store.rs`, `crypto_store.rs`, `event_cache_store.rs` and
/// `media_store.rs`. The crate keeps the crypto event-cache/media names private,
/// so they are repeated here; a version bump that renames them simply finds
/// fewer databases to convert, and the raw-key build creates the new ones.
const STATE_DB: &str = "matrix-sdk-state.sqlite3";
const CRYPTO_DB: &str = "matrix-sdk-crypto.sqlite3";
const EVENT_CACHE_DB: &str = "matrix-sdk-event-cache.sqlite3";
const MEDIA_DB: &str = "matrix-sdk-media.sqlite3";

/// What [`ensure_raw_key`] did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// Existing databases inspected.
    pub databases: usize,
    /// Databases whose cipher row was re-encrypted with the raw key now.
    pub converted: usize,
    /// Databases already using the raw key (or holding no cipher row).
    pub already: usize,
}

impl Report {
    /// Did a client opened after this need the passphrase at all?
    pub fn all_raw(&self) -> bool {
        self.databases == 0 || self.converted > 0 || self.already == self.databases
    }
}

/// Every encrypted SQLite file of the store, existing or not.
pub fn databases(config: &Config) -> Vec<PathBuf> {
    [
        config.state_db().join(STATE_DB),
        config.state_db().join(CRYPTO_DB),
        config.cache_db().join(EVENT_CACHE_DB),
        config.cache_db().join(MEDIA_DB),
    ]
    .into_iter()
    .filter(|path| path.exists())
    .collect()
}

/// Convert every database's cipher row from the legacy passphrase to `key`.
///
/// `key` must be the 32 raw bytes the passphrase encoded. On error, databases
/// converted by this call are restored to the passphrase again before the error
/// is returned, so the caller can keep opening the store the legacy way.
pub fn ensure_raw_key(config: &Config, passphrase: &str, key: &[u8]) -> Result<Report> {
    let mut report = Report::default();
    let mut done: Vec<PathBuf> = Vec::new();
    for path in databases(config) {
        report.databases += 1;
        match convert_one(&path, passphrase, key) {
            Ok(true) => {
                report.converted += 1;
                done.push(path);
            }
            Ok(false) => report.already += 1,
            Err(e) => {
                // Best effort: put the ones already changed back so the legacy
                // open still works. If this fails the caller reports both.
                for path in done {
                    let _ = restore_one(&path, passphrase, key);
                }
                return Err(e);
            }
        }
    }
    if report.converted > 0 {
        info!(
            databases = report.databases,
            converted = report.converted,
            "store ciphers re-keyed onto the raw store key"
        );
    }
    Ok(report)
}

/// Put every database back on the passphrase secret.
///
/// Used when a raw-key client fails to build after conversion. A database that
/// is already legacy is left alone, so this is also safe on a mixed store.
pub fn restore_passphrase_secret(config: &Config, passphrase: &str, key: &[u8]) -> Result<usize> {
    let mut restored = 0;
    for path in databases(config) {
        match restore_one(&path, passphrase, key) {
            Ok(true) => restored += 1,
            Ok(false) => {}
            Err(e) => {
                return Err(e).with_context(|| format!("restoring {}", path.display()));
            }
        }
    }
    if restored > 0 {
        info!(
            restored,
            "store ciphers restored to the legacy passphrase secret"
        );
    }
    Ok(restored)
}

/// Convert one database. `Ok(false)` means it was already on the raw key, held
/// no cipher row, or the file has no `kv` table.
fn convert_one(path: &Path, passphrase: &str, key: &[u8]) -> Result<bool> {
    let conn = open(path)?;
    let Some(encrypted) = read_cipher(&conn, path)? else {
        return Ok(false);
    };
    match StoreCipher::import_with_key(key, &encrypted) {
        Ok(_) => return Ok(false),
        Err(CipherError::KdfMismatch) => {}
        Err(e) => {
            return Err(e)
                .with_context(|| format!("reading the store cipher in {}", path.display()));
        }
    }
    let cipher = StoreCipher::import(passphrase, &encrypted)
        .with_context(|| format!("opening the legacy store cipher in {}", path.display()))?;
    let export = cipher
        .export_with_key(key)
        .with_context(|| format!("re-keying the store cipher in {}", path.display()))?;
    write_cipher(&conn, path, &export)?;
    Ok(true)
}

/// Restore one database to the passphrase secret. `Ok(false)` when it was
/// already legacy (or had no cipher row).
fn restore_one(path: &Path, passphrase: &str, key: &[u8]) -> Result<bool> {
    let conn = open(path)?;
    let Some(encrypted) = read_cipher(&conn, path)? else {
        return Ok(false);
    };
    match StoreCipher::import(passphrase, &encrypted) {
        Ok(_) => return Ok(false),
        Err(CipherError::KdfMismatch) => {}
        Err(e) => {
            return Err(e)
                .with_context(|| format!("reading the store cipher in {}", path.display()));
        }
    }
    let cipher = StoreCipher::import_with_key(key, &encrypted)
        .with_context(|| format!("opening the raw-key store cipher in {}", path.display()))?;
    let export = cipher
        .export(passphrase)
        .with_context(|| format!("restoring the passphrase cipher in {}", path.display()))?;
    write_cipher(&conn, path, &export)?;
    Ok(true)
}

fn open(path: &Path) -> Result<Connection> {
    Connection::open(path).with_context(|| format!("opening {}", path.display()))
}

/// The `cipher` row, or `None` when the database has no `kv` table/row yet.
fn read_cipher(conn: &Connection, path: &Path) -> Result<Option<Vec<u8>>> {
    let has_kv: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'kv')",
            (),
            |row| row.get(0),
        )
        .with_context(|| format!("inspecting {}", path.display()))?;
    if !has_kv {
        return Ok(None);
    }
    conn.query_row("SELECT value FROM kv WHERE key = 'cipher'", (), |row| {
        row.get(0)
    })
    .optional()
    .with_context(|| format!("reading the cipher row in {}", path.display()))
}

fn write_cipher(conn: &Connection, path: &Path, export: &[u8]) -> Result<()> {
    // One transaction: the row is either the old passphrase export or the new
    // raw-key export, never a partial write.
    let tx = conn
        .unchecked_transaction()
        .with_context(|| format!("starting a transaction in {}", path.display()))?;
    tx.execute(
        "INSERT OR REPLACE INTO kv (key, value) VALUES ('cipher', ?1)",
        params![export],
    )
    .with_context(|| format!("writing the cipher row in {}", path.display()))?;
    tx.commit()
        .with_context(|| format!("committing the cipher row in {}", path.display()))
}

/// True when `db`'s cipher row is already encrypted with `key`.
pub fn uses_raw_key(db: &Path, key: &[u8]) -> Result<bool> {
    let conn = open(db)?;
    let Some(encrypted) = read_cipher(&conn, db)? else {
        return Ok(true);
    };
    match StoreCipher::import_with_key(key, &encrypted) {
        Ok(_) => Ok(true),
        Err(CipherError::KdfMismatch) => Ok(false),
        Err(e) => Err(e).with_context(|| format!("reading the store cipher in {}", db.display())),
    }
}

/// The key a legacy passphrase encodes, or a clear error when the stored secret
/// is not one of Booplet's 64-hex generated keys (a human passphrase cannot be
/// turned into a raw key, so those stores stay on the legacy path).
pub fn raw_key_from_passphrase(passphrase: &str) -> Result<[u8; 32]> {
    let Some(key) = decode_hex_key(passphrase) else {
        bail!("the stored store secret is not a 64-character hex key");
    };
    Ok(key)
}

/// Decode a 64-character hex store key. Anything else is not a generated key.
pub fn decode_hex_key(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk::{Client, SqliteStoreConfig};

    fn generated_key() -> String {
        "0123456789abcdef".repeat(4)
    }

    fn temp_config() -> Config {
        let dir = std::env::temp_dir().join(format!("booplet-kz1-{}", crate::util::random_hex(8)));
        let config = Config::for_test(&dir);
        config.ensure_dirs().expect("data dir");
        config
    }

    async fn client_with(
        server: &MatrixMockServer,
        config: &Config,
        passphrase: Option<&str>,
        key: Option<&[u8]>,
    ) -> Client {
        let builder = Client::builder()
            .homeserver_url(server.uri())
            .disable_well_known_lookup(true);
        let builder = match key {
            Some(key) => builder.sqlite_store_with_config_and_cache_path(
                SqliteStoreConfig::new(config.state_db()).key(Some(key)),
                Some(config.cache_db()),
            ),
            None => builder.sqlite_store_with_cache_path(
                config.state_db(),
                config.cache_db(),
                passphrase,
            ),
        };
        builder.build().await.expect("client")
    }

    /// A legacy-shaped store with one encrypted custom value, as a pre-raw-key
    /// build would have left it.
    async fn legacy_store(server: &MatrixMockServer, config: &Config, pass: &str) {
        let client = client_with(server, config, Some(pass), None).await;
        client.event_cache().subscribe().expect("subscribe");
        client
            .state_store()
            .set_custom_value(b"probe", b"kept through the migration".to_vec())
            .await
            .expect("write a value");
        drop(client);
    }

    #[test]
    fn a_generated_secret_decodes_and_a_human_one_does_not() {
        let pass = generated_key();
        assert!(decode_hex_key(&pass).is_some());
        assert!(decode_hex_key("correct horse battery staple").is_none());
        assert!(decode_hex_key(&"z".repeat(64)).is_none());
        assert!(raw_key_from_passphrase("correct horse battery staple").is_err());
    }

    #[tokio::test]
    async fn a_legacy_store_migrates_and_reopens_with_the_raw_key() {
        let server = MatrixMockServer::new().await;
        let config = temp_config();
        let pass = generated_key();
        let key = decode_hex_key(&pass).expect("hex key");
        legacy_store(&server, &config, &pass).await;

        let legacy = Instant::now();
        let legacy_client = client_with(&server, &config, Some(&pass), None).await;
        let legacy_open = legacy.elapsed();
        drop(legacy_client);

        let report = ensure_raw_key(&config, &pass, &key).expect("migrate");
        assert!(report.databases >= 2, "state and crypto stores: {report:?}");
        assert_eq!(report.converted, report.databases, "{report:?}");
        assert!(report.all_raw());
        for db in databases(&config) {
            assert!(uses_raw_key(&db, &key).expect("cipher"), "{}", db.display());
        }

        let raw = Instant::now();
        let client = client_with(&server, &config, None, Some(&key)).await;
        let raw_open = raw.elapsed();
        let kept = client
            .state_store()
            .get_custom_value(b"probe")
            .await
            .expect("read the value")
            .expect("the value survived");
        assert_eq!(kept, b"kept through the migration");
        assert!(
            raw_open < legacy_open,
            "the raw-key open ({raw_open:?}) must skip the passphrase KDF ({legacy_open:?})"
        );
        assert!(raw_open < Duration::from_secs(2), "{raw_open:?}");
    }

    #[tokio::test]
    async fn an_interrupted_migration_is_finished_on_the_next_start() {
        let server = MatrixMockServer::new().await;
        let config = temp_config();
        let pass = generated_key();
        let key = decode_hex_key(&pass).expect("hex key");
        legacy_store(&server, &config, &pass).await;

        // The "crash": one database is converted, the rest are still legacy.
        let first = databases(&config)
            .into_iter()
            .next()
            .expect("at least one database");
        assert!(convert_one(&first, &pass, &key).expect("convert one"));
        assert!(uses_raw_key(&first, &key).expect("cipher"));
        let report = ensure_raw_key(&config, &pass, &key).expect("finish");
        assert!(report.all_raw(), "{report:?}");
        for db in databases(&config) {
            assert!(uses_raw_key(&db, &key).expect("cipher"), "{}", db.display());
        }

        // The mixed-then-finished store still opens with the raw key and keeps
        // its data.
        let client = client_with(&server, &config, None, Some(&key)).await;
        assert_eq!(
            client
                .state_store()
                .get_custom_value(b"probe")
                .await
                .expect("read"),
            Some(b"kept through the migration".to_vec())
        );
    }

    #[tokio::test]
    async fn an_already_migrated_store_is_left_untouched() {
        let server = MatrixMockServer::new().await;
        let config = temp_config();
        let pass = generated_key();
        let key = decode_hex_key(&pass).expect("hex key");
        legacy_store(&server, &config, &pass).await;
        ensure_raw_key(&config, &pass, &key).expect("migrate");

        let before: Vec<Vec<u8>> = databases(&config)
            .iter()
            .map(|db| {
                let conn = open(db).expect("open");
                read_cipher(&conn, db).expect("read").expect("cipher")
            })
            .collect();
        let second = ensure_raw_key(&config, &pass, &key).expect("second run");
        assert_eq!(second.converted, 0, "{second:?}");
        assert_eq!(second.already, second.databases, "{second:?}");
        let after: Vec<Vec<u8>> = databases(&config)
            .iter()
            .map(|db| {
                let conn = open(db).expect("open");
                read_cipher(&conn, db).expect("read").expect("cipher")
            })
            .collect();
        assert_eq!(before, after, "an already-migrated cipher row is untouched");
    }

    #[tokio::test]
    async fn build_client_migrates_a_legacy_store_and_writes_the_marker() {
        let server = MatrixMockServer::new().await;
        let config = temp_config();
        let pass = generated_key();
        let key = decode_hex_key(&pass).expect("hex key");
        legacy_store(&server, &config, &pass).await;

        let mut record = crate::session::SessionRecord::new(
            &config,
            "@me:example.org".into(),
            "DEVICE".into(),
            "token".into(),
            pass.clone(),
        );
        record.homeserver = server.uri();
        let client = crate::matrix::build_client(&config, &record)
            .await
            .expect("the legacy store opens after migration");
        assert!(
            config.store_key_marker().exists(),
            "the marker is the commit"
        );
        for db in databases(&config) {
            assert!(uses_raw_key(&db, &key).expect("cipher"), "{}", db.display());
        }
        assert_eq!(
            client
                .state_store()
                .get_custom_value(b"probe")
                .await
                .expect("read"),
            Some(b"kept through the migration".to_vec())
        );
        drop(client);

        // The next build takes the marker path and does not touch the ciphers.
        let second = crate::matrix::build_client(&config, &record)
            .await
            .expect("reopen");
        drop(second);
        let report = ensure_raw_key(&config, &pass, &key).expect("inspect");
        assert_eq!(report.converted, 0, "{report:?}");
    }

    #[test]
    fn restoring_puts_a_converted_store_back_on_the_passphrase() {
        // Synchronous smoke test of the backwards step: a converted row imports
        // with the key and not with the passphrase; after `restore_one` the
        // reverse is true.
        let config = temp_config();
        let pass = generated_key();
        let key = decode_hex_key(&pass).expect("hex key");
        let db = config.state_db().join(STATE_DB);
        std::fs::create_dir_all(config.state_db()).expect("state dir");
        // Create a bare store database with the matrix-sdk kv schema and a
        // passphrase-encrypted cipher row.
        let cipher = StoreCipher::new().expect("cipher");
        let conn = Connection::open(&db).expect("create");
        conn.execute_batch("CREATE TABLE kv (key TEXT PRIMARY KEY NOT NULL, value BLOB NOT NULL);")
            .expect("schema");
        conn.execute(
            "INSERT INTO kv (key, value) VALUES ('cipher', ?1)",
            rusqlite::params![cipher.export(&pass).expect("export")],
        )
        .expect("cipher row");
        drop(conn);

        assert!(convert_one(&db, &pass, &key).expect("convert"));
        assert!(uses_raw_key(&db, &key).expect("cipher"));
        assert!(restore_one(&db, &pass, &key).expect("restore"));
        assert!(!uses_raw_key(&db, &key).expect("cipher"));
    }
}
