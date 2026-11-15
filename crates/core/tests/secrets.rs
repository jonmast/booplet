//! Opt-in integration check for the real Secret Service on this host.
//!
//! Run with:
//!   cargo test -p beeper-lite-core --test secrets -- --ignored --nocapture
//!
//! It writes a throwaway item ("beeper-lite selftest") and deletes it again.

use beeper_lite_core::{
    Config,
    secrets::{PlatformStore, SecretStore, Storage},
};

#[tokio::test]
#[ignore = "touches the user's org.freedesktop.secrets collection"]
async fn secret_service_roundtrip() {
    let dir = std::env::temp_dir().join(format!("beeper-lite-secret-test-{}", std::process::id()));
    let config = Config {
        data_dir: dir,
        domain: "beeper.com".into(),
    };
    config.ensure_dirs().unwrap();

    let store = PlatformStore::new(&config);
    let backend = store
        .save("selftest", b"beeper-lite-selftest")
        .await
        .unwrap();
    eprintln!("secret backend: {backend}");
    #[cfg(target_os = "linux")]
    assert!(
        matches!(backend, Storage::SecretService),
        "expected Secret Service, got {backend}"
    );
    #[cfg(target_os = "macos")]
    assert!(
        matches!(backend, Storage::Keychain),
        "expected macOS Keychain, got {backend}"
    );

    let loaded = store.load("selftest").await.unwrap();
    assert_eq!(loaded.as_deref(), Some(b"beeper-lite-selftest".as_slice()));

    store.delete("selftest").await.unwrap();
    assert!(store.load("selftest").await.unwrap().is_none());
}
