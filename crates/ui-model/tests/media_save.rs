//! booplet-nhu: a saved attachment's original streams to disk, so a file of any
//! size costs one bounded buffer, and an encrypted attachment is decrypted
//! through `AttachmentDecryptor` file-to-file.
//!
//! `MatrixMockServer` (wiremock) listens on loopback only: nothing here opens a
//! session, reads a stored account or reaches the network.

#![cfg(feature = "live")]

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use booplet_ui_model::live_media::stream_original;
use booplet_ui_model::model::{EncryptedFile as EncryptedFileJson, Media, MediaSpec};
use matrix_sdk::ruma::events::room::EncryptedFile;
use matrix_sdk::ruma::mxc_uri;
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_base::crypto::AttachmentEncryptor;
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, ResponseTemplate};

/// A one-off folder for a streamed save.
fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("booplet-nhu-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn file_spec(encrypted: Option<EncryptedFileJson>, size: u64) -> MediaSpec {
    MediaSpec {
        mxc: "mxc://example.org/large-lease".into(),
        encrypted,
        kind: Media::File,
        aspect: 0.75,
        width: 0,
        height: 0,
        duration_ms: None,
        blurhash: None,
        mimetype: Some("application/pdf".into()),
        size: Some(size),
        avatar: false,
        thumbnail: None,
    }
}

/// A 12 MiB payload encrypted the way a bridge does it: a random AES-256 key,
/// the ciphertext and the SHA-256 of that ciphertext on the event.
fn encrypted_payload(plain: &[u8]) -> (Vec<u8>, EncryptedFileJson) {
    let mut source = Cursor::new(plain.to_vec());
    let mut encryptor = AttachmentEncryptor::new(&mut source);
    let mut cipher = Vec::new();
    encryptor.read_to_end(&mut cipher).expect("encrypt");
    let info = encryptor.finish();
    let file = EncryptedFile::new(
        mxc_uri!("mxc://example.org/large-lease").to_owned(),
        info.encryption_info,
        info.hashes,
    );
    let json = serde_json::to_value(&file).expect("encrypted file json");
    (cipher, EncryptedFileJson { json })
}

async fn mock_download(server: &MatrixMockServer, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path_regex("^/_matrix/client/v1/media/download/"))
        .respond_with(response)
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_large_encrypted_original_streams_and_decrypts_without_holding_it() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    // 12 MiB of deterministic bytes: bigger than any buffer the save is allowed
    // to hold, small enough to be a quick test.
    let mut plain = vec![0u8; 12 * 1024 * 1024];
    for (i, byte) in plain.iter_mut().enumerate() {
        *byte = (i % 251) as u8;
    }
    let (cipher, encrypted) = encrypted_payload(&plain);
    mock_download(
        &server,
        ResponseTemplate::new(200).set_body_bytes(cipher.clone()),
    )
    .await;

    let dir = tmpdir("encrypted");
    let part = dir.join("lease.pdf.part");
    let mut reports: Vec<(u64, Option<u64>)> = Vec::new();
    let written = stream_original(
        &client,
        &file_spec(Some(encrypted), plain.len() as u64),
        &part,
        |received, total| {
            reports.push((received, total));
        },
    )
    .await
    .expect("the original streams and decrypts");

    assert_eq!(
        written,
        cipher.len() as u64,
        "progress counts the ciphertext that crossed the wire"
    );
    assert_eq!(
        std::fs::read(&part).expect("the decrypted original"),
        plain,
        "the file on disk is the decrypted plaintext"
    );
    assert_eq!(
        files(&dir),
        vec!["lease.pdf.part".to_string()],
        "the ciphertext part is gone and nothing else is left"
    );
    assert!(!reports.is_empty(), "the save reported progress");
    assert!(
        reports.windows(2).all(|w| w[0].0 <= w[1].0),
        "progress only moves forward: {reports:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_failed_download_removes_its_partial_file() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    mock_download(&server, ResponseTemplate::new(500)).await;
    let dir = tmpdir("failed");
    let part = dir.join("lease.pdf.part");
    let spec = file_spec(None, 4 * 1024 * 1024);
    let result = stream_original(&client, &spec, &part, |_, _| {}).await;
    assert!(result.is_err(), "a 500 is a failed save");
    assert!(
        files(&dir).is_empty(),
        "no partial file survives: {:?}",
        files(&dir)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_corrupt_encrypted_download_fails_the_hash_and_leaves_nothing() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let plain = vec![7u8; 1024 * 1024];
    let (mut cipher, encrypted) = encrypted_payload(&plain);
    // Flip one ciphertext byte: the decryptor's SHA-256 check must catch it
    // instead of writing a file that opens as garbage.
    cipher[1024] ^= 0xff;
    mock_download(&server, ResponseTemplate::new(200).set_body_bytes(cipher)).await;
    let dir = tmpdir("corrupt");
    let part = dir.join("lease.pdf.part");
    let result = stream_original(
        &client,
        &file_spec(Some(encrypted), plain.len() as u64),
        &part,
        |_, _| {},
    )
    .await;
    assert!(result.is_err(), "a hash mismatch is not a saved file");
    assert!(
        files(&dir).is_empty(),
        "neither part file survives: {:?}",
        files(&dir)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
