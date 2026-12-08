//! Isolated regression fixtures for authenticated directory manifests.
use ed25519_dalek::{Signer, SigningKey};
use qzoj_proto::directory::{verify, DirectoryCache};
use serde_json::{json, Value};

const NOW: u64 = 1_800_000_000;

fn manifest() -> Value {
    json!({
        "sequence": 7,
        "issued_at": NOW - 60,
        "expires_at": NOW + 60,
        "signals": ["127.0.0.1:21946", "127.0.0.1:22946"],
        "relays": ["127.0.0.1:21947", "127.0.0.1:22947"]
    })
}

fn envelope(payload: &Value, key: &SigningKey) -> Value {
    let bytes = serde_json::to_vec(payload).unwrap();
    let signature = key.sign(&bytes);
    json!({"payload": hex::encode(bytes), "signature": hex::encode(signature.to_bytes())})
}

fn check(envelope: &Value, key: &SigningKey, now: u64) -> bool {
    let bytes = serde_json::to_vec(envelope).unwrap();
    verify(&bytes, &key.verifying_key().to_bytes(), now).is_ok()
}

#[test]
fn mesh_directory_rejects_unauthenticated_or_expired_manifests() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let valid = envelope(&manifest(), &key);
    assert!(check(&valid, &key, NOW));

    let other = SigningKey::from_bytes(&[8; 32]);
    assert!(!check(&valid, &other, NOW));
    assert!(!check(&valid, &key, NOW + 61));

    let mut invalid_signature = valid.clone();
    invalid_signature["signature"] = json!("00".repeat(64));
    assert!(!check(&invalid_signature, &key, NOW));

    let mut corrupted_payload = valid.clone();
    corrupted_payload["payload"] = json!("invalid-hex");
    assert!(!check(&corrupted_payload, &key, NOW));

    let mut replaced_manifest = manifest();
    replaced_manifest["sequence"] = json!(8);
    let mut modified = valid.clone();
    modified["payload"] = json!(hex::encode(serde_json::to_vec(&replaced_manifest).unwrap()));
    assert!(!check(&modified, &key, NOW));
}

#[test]
fn mesh_directory_rejects_invalid_validly_signed_metadata() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let invalid_fields = [
        ("sequence", json!(0)),
        ("issued_at", json!(NOW + 1)),
        ("expires_at", json!(NOW)),
        ("signals", json!(["127.0.0.1:21946", "127.0.0.1:21946"])),
        ("relays", json!(["127.0.0.1:0"])),
    ];
    for (field, value) in invalid_fields {
        let mut invalid = manifest();
        invalid[field] = value;
        assert!(!check(&envelope(&invalid, &key), &key, NOW), "accepted invalid {field}");
    }
}

#[test]
fn mesh_directory_retains_last_valid_revision_after_restart() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let path = std::env::temp_dir().join(format!("qzoj-directory-test-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
    }
    let fixture = Cleanup(path);
    let public = key.verifying_key().to_bytes();
    let latest = serde_json::to_vec(&envelope(&manifest(), &key)).unwrap();
    let mut cache = DirectoryCache::open(&fixture.0, public).unwrap();
    assert_eq!(cache.accept(&latest, NOW).unwrap().sequence, 7);
    drop(cache);

    let mut cache = DirectoryCache::open(&fixture.0, public).unwrap();
    let mut older = manifest();
    older["sequence"] = json!(6);
    let older = serde_json::to_vec(&envelope(&older, &key)).unwrap();
    assert!(cache.accept(&older, NOW).is_err());
    assert!(cache.accept(b"invalid", NOW).is_err());
    let mut equivocation = manifest();
    equivocation["signals"] = json!(["127.0.0.1:22946"]);
    let equivocation = serde_json::to_vec(&envelope(&equivocation, &key)).unwrap();
    assert!(verify(&equivocation, &public, NOW).is_ok());
    assert!(cache.accept(&equivocation, NOW).is_err());
    assert_eq!(cache.cached(NOW).unwrap().sequence, 7);
    assert!(cache.cached(NOW + 60).is_none());
    drop(cache);

    let after_expiry = NOW + 61;
    let mut cache = DirectoryCache::open(&fixture.0, public).unwrap();
    assert!(cache.cached(after_expiry).is_none());
    let mut old_but_current = manifest();
    old_but_current["sequence"] = json!(6);
    old_but_current["expires_at"] = json!(NOW + 120);
    let old_but_current = serde_json::to_vec(&envelope(&old_but_current, &key)).unwrap();
    assert!(verify(&old_but_current, &public, after_expiry).is_ok());
    assert!(cache.accept(&old_but_current, after_expiry).is_err());
}

#[test]
fn mesh_directory_enforces_size_count_and_lifetime_limits() {
    use qzoj_proto::directory::{MAX_DIRECTORY_BYTES, MAX_LIFETIME, MAX_RELAYS, MAX_SIGNALS};
    let key = SigningKey::from_bytes(&[7; 32]);
    for (field, max) in [("signals", MAX_SIGNALS), ("relays", MAX_RELAYS)] {
        let mut candidate = manifest();
        let addresses: Vec<_> = (0..max).map(|i| format!("127.0.0.1:{}", 20000 + i)).collect();
        candidate[field] = json!(addresses);
        assert!(check(&envelope(&candidate, &key), &key, NOW));
        candidate[field].as_array_mut().unwrap().push(json!("127.0.0.1:29999"));
        assert!(!check(&envelope(&candidate, &key), &key, NOW));
    }

    let mut candidate = manifest();
    candidate["issued_at"] = json!(NOW);
    candidate["expires_at"] = json!(NOW + MAX_LIFETIME);
    assert!(check(&envelope(&candidate, &key), &key, NOW));
    candidate["expires_at"] = json!(NOW + MAX_LIFETIME + 1);
    assert!(!check(&envelope(&candidate, &key), &key, NOW));

    // The same authenticated envelope remains valid JSON when padded by whitespace.
    let mut bytes = serde_json::to_vec(&envelope(&manifest(), &key)).unwrap();
    bytes.resize(MAX_DIRECTORY_BYTES, b' ');
    let public = key.verifying_key().to_bytes();
    assert!(verify(&bytes, &public, NOW).is_ok());
    bytes.push(b' ');
    assert!(verify(&bytes, &public, NOW).is_err());
}

#[cfg(feature = "directory-fetch")]
#[test]
fn mesh_directory_trust_requires_explicit_local_configuration() {
    use qzoj_proto::directory::background::configured;
    if option_env!("QZ_DIRECTORY_URL").is_some() || option_env!("QZ_DIRECTORY_PUBLIC_KEY").is_some() {
        // A release build pins trust configuration at compile time.
        return;
    }
    let path = std::env::temp_dir().join(format!("qzoj-directory-source-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&path).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("directory-source.json"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let fixture = Cleanup(path);
    let cache = fixture.0.join("directory-cache.json");
    let source = fixture.0.join("directory-source.json");
    assert!(configured(&cache).unwrap().is_none());

    let key = SigningKey::from_bytes(&[7; 32]);
    let key_hex = hex::encode(key.verifying_key().to_bytes());
    for (url, public_key) in [("http://127.0.0.1:1/directory", key_hex.as_str()),
                              ("https://127.0.0.1:1/directory", "bad-key")] {
        let input = json!({"url": url, "public_key": public_key});
        std::fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
        assert!(configured(&cache).is_err());
    }
    let input = json!({"url": "https://127.0.0.1:1/directory", "public_key": key_hex});
    std::fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    assert!(configured(&cache).unwrap().is_some());
}
