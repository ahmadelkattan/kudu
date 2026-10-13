//! The one test that touches the real OS key store. Ignored by default because a rebuilt,
//! unsigned binary can trigger a macOS access prompt; run it with
//! `cargo test -p solo-core --test keychain -- --ignored`.

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
#[ignore = "uses the real OS key store"]
fn real_keychain_round_trip() {
    use solo_core::key::{load_or_create, KeyProvider, KeychainKeyProvider};
    use solo_core::store::Store;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let keys = KeychainKeyProvider::new(format!("solo-test-{}-{nanos}", std::process::id()));
    assert!(keys.load().unwrap().is_none());
    let (key, created) = load_or_create(&keys).unwrap();
    assert!(created);
    assert_eq!(keys.load().unwrap(), Some(key));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("k.db");
    let store = Store::open(&path, &keys).unwrap();
    store.wipe(&keys).unwrap();
    assert!(
        keys.load().unwrap().is_none(),
        "wipe removed the keychain item"
    );
    assert!(!path.exists());
}
