# kz1: migrating legacy passphrase stores to the raw store key

Status: implemented on `main` (booplet-kz1). Code: `crates/core/src/store_migration.rs`,
the entry point in `crates/core/src/matrix.rs::build_client`.

## The problem

Booplet's login stores one secret in the session record (`store_passphrase`) and uses it for
all four matrix-sdk SQLite databases:

| database | directory |
|---|---|
| `matrix-sdk-state.sqlite3` | `<data_dir>/matrix-sdk-state.sqlite3/` (a directory) |
| `matrix-sdk-crypto.sqlite3` | same directory |
| `matrix-sdk-event-cache.sqlite3` | `<data_dir>/matrix-sdk-cache.sqlite3/` |
| `matrix-sdk-media.sqlite3` | same directory |

New stores pass the secret through `SqliteStoreConfig::key` (matrix-sdk 0.19.1,
`matrix-sdk-sqlite-0.19.1/src/lib.rs:208`), which stores it as `Secret::Key` and skips key
derivation. Stores created before the change have no `store-key-v1` marker and were opened
through `SqliteStoreConfig::passphrase` (`lib.rs:172`), which stores
`Secret::PassPhrase`. The secret itself is already 32 random bytes rendered as 64 hex
characters, so the *same bytes* are the raw key; only the way matrix-sdk derives the value keys
differs.

At 200 000 PBKDF2 rounds (`matrix-sdk-store-encryption-0.19.1/src/lib.rs:41`, `KDF_ROUNDS`;
the issue calls it Argon2, but the locked version uses PBKDF2-HMAC-SHA256 inside `export` /
`import`) a legacy open cost ~4.6 s to session-ready on the reference host, against ~0.2 s for
a raw-key store.

## What matrix-sdk stores

`SqliteKeyValueStoreAsyncConnExt::get_or_create_store_cipher`
(`matrix-sdk-sqlite-0.19.1/src/utils.rs:594`) keeps one row in the `kv` table:

```sql
CREATE TABLE "kv" ("key" TEXT PRIMARY KEY NOT NULL, "value" BLOB NOT NULL);
-- key = 'cipher'
```

The blob is an exported `StoreCipher` (`matrix-sdk-store-encryption-0.19.1`). The cipher holds
the actual encryption key and MAC seed; the blob is that cipher encrypted under either

* a passphrase-derived key (`KdfInfo::Pbkdf2ToChaCha20Poly1305 { rounds, kdf_salt }`), via
  `StoreCipher::export(passphrase)` / `StoreCipher::import(passphrase, blob)`, or
* a raw key (`KdfInfo::HkdfSha256`), via `StoreCipher::export_with_key(key)` /
  `StoreCipher::import_with_key(key, blob)`.

`Error::KdfMismatch` distinguishes the two mechanisms, and matrix-sdk itself uses that to
migrate Element X's random-key-as-base64-passphrase stores: `Secret::HighEntropyPassPhrase`
first tries `import_with_key`, and on `KdfMismatch` imports with the base64 passphrase,
re-exports with the key and rewrites the row (`utils.rs:609-632`). Booplet's legacy secret is
hex rather than base64, so that config variant cannot be used directly, but the operation is
the same.

Because the inner value keys do not change, replacing this one row re-keys the database. No
table or value has to be re-encrypted, and there is no generic public API to copy a
matrix-sdk SQLite store row-by-row into a fresh one. **This row rewrite is the in-place
migration**, and it is why an in-place design is safe here rather than a prompt.

## Design

`store_migration::ensure_raw_key(config, passphrase, key)`:

1. Enumerates the four database files that exist.
2. For each, reads the `cipher` row (a database without a `kv` table or cipher row is skipped;
   a later raw-key open creates its cipher).
3. Tries `StoreCipher::import_with_key(key, blob)`. Success means already migrated: the row is
   not rewritten (byte-for-byte untouched, covered by a test).
4. On `KdfMismatch`, imports with the passphrase, calls `export_with_key(key)`, and replaces
   the row inside one `rusqlite` transaction.

`build_client`:

* marker present → open with the raw key (the store is already migrated).
* no marker, no state directory → create the store with the raw key, then write the marker.
* no marker, store exists → convert every database, then build the client with the raw key.
  Only a *successful* open writes `store-key-v1`; that is the commit point.
* If the converted store does not open with the raw key, `restore_passphrase_secret` re-exports
  every raw-key cipher back under the passphrase and the legacy open is retried. If migration
  itself fails, the databases already converted by that call are restored before returning.

## Crash cases

| crash point | next start |
|---|---|
| before any cipher row is rewritten | marker absent, store legacy; migrate again |
| between databases (mixed store) | marker absent; each database is inspected on its own, migrated ones are left alone, legacy ones are converted, then the raw open runs |
| inside a cipher rewrite | SQLite rolls the transaction back; the row is old or new |
| after all rows, before the marker | marker absent, every row already raw; `import_with_key` succeeds on all and the raw open writes the marker |
| after the marker | raw-key open only |

Rollback is best effort by design: if the raw-key open fails after conversion, re-exporting
the cipher blobs with the passphrase puts every database back on the legacy secret. A crash
during rollback leaves a mixed store, which the forward path handles on the next start.

The tests in `store_migration.rs` cover: a legacy store migrates and reopens with the raw key
(the stored custom value survives; the raw open is faster than the passphrase open and under
two seconds), a single database converted out of band (the simulated crash) is finished on the
next run, an already-migrated store's cipher rows are byte-identical after a second run, and
`build_client` writes the marker only after a successful raw-key open.

## What is not migrated

A session record whose secret is not 64 hex characters (a human-chosen passphrase) cannot be
turned into a raw key without changing the secret in the session record. Those stores stay on
the legacy path; `raw_key_from_passphrase` returns an error and `build_client` uses the
passphrase. Booplet has only ever generated hex secrets for its own logins, so this is the
fallback rather than the expected path.
