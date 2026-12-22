use super::*;
#[test]
fn selected_native_store_supports_the_expected_thread_safe_backend() {
    // Compile the actual platform type, but do not construct a store or
    // access a user's OS vault in a test process.
    fn check<T: keyring_core::api::CredentialStoreApi + Send + Sync>() {}
    #[cfg(windows)]
    check::<windows_native_keyring_store::Store>();
    #[cfg(target_os = "macos")]
    check::<apple_native_keyring_store::keychain::Store>();
    #[cfg(target_os = "linux")]
    check::<zbus_secret_service_keyring_store::Store>();
}
#[derive(Default)]
pub(super) struct Memory(std::sync::Mutex<HashMap<String, Zeroizing<Vec<u8>>>>);
impl vault::KeyStore for Memory {
    fn create(&self, name: &str, key: &[u8]) -> Result<(), ()> {
        let mut map = self.0.lock().unwrap();
        if map.contains_key(name) {
            return Err(());
        }
        map.insert(name.into(), Zeroizing::new(key.to_vec()));
        Ok(())
    }
    fn read(&self, name: &str) -> Result<Zeroizing<Vec<u8>>, ()> {
        self.0.lock().unwrap().get(name).cloned().ok_or(())
    }
    fn rollback(&self, name: &str) {
        self.0.lock().unwrap().remove(name);
    }
}
fn job(action: &str, name: &str, data: Option<&str>) -> Operation {
    Operation::parse(&json!({"action":action,"name":name,"data":data})).unwrap()
}
#[test]
fn secrets_are_encrypted_and_separated_by_package_origin_user_profile_and_signature() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let base = root.join("profile");
    let origin = root.join("extensions");
    let sample = vault::Scope::new(&base, "fixture.sample", &origin, true);
    let store = Memory::default();
    let live = AtomicBool::new(true);
    let key = "fixture-private-key";
    let value = "fixture-private-value";
    let get = job("get", key, None);
    let write = job("store", key, Some(value));
    let list = Operation::Keys;
    assert!(sample.execute(&store, &get, &live).unwrap()["value"].is_null());
    assert_eq!(
        sample.execute(&store, &list, &live).unwrap()["value"],
        json!([])
    );
    assert!(store.0.lock().unwrap().is_empty());
    assert_eq!(
        sample.execute(&store, &write, &live).unwrap()["changed"],
        true
    );
    assert_eq!(sample.execute(&store, &get, &live).unwrap()["value"], value);
    assert_eq!(
        sample.execute(&store, &list, &live).unwrap()["value"],
        json!([key])
    );
    let dir = base.join("vault-v1");
    let path = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|s| s == "sealed"))
        .unwrap();
    let old = fs::read(&path).unwrap();
    let raw = String::from_utf8_lossy(&old);
    assert!(!raw.contains(key) && !raw.contains(value));
    assert!(!path.to_string_lossy().contains(key));
    assert_eq!(store.0.lock().unwrap().len(), 1);
    for other in [
        vault::Scope::new(&base, "fixture.other", &origin, true),
        vault::Scope::new(&base, "fixture.sample", &origin, false),
        vault::Scope::new(&base, "fixture.sample", &root.join("other-origin"), true),
        vault::Scope::new(&root.join("other-profile"), "fixture.sample", &origin, true),
    ] {
        assert!(other.execute(&store, &get, &live).unwrap()["value"].is_null());
        other
            .execute(&store, &job("store", key, Some("independent value")), &live)
            .unwrap();
        assert_eq!(sample.execute(&store, &get, &live).unwrap()["value"], value);
    }
    assert_eq!(store.0.lock().unwrap().len(), 5);
    let reopened = vault::Scope::new(&base, "fixture.sample", &origin, true);
    assert_eq!(
        reopened.execute(&store, &get, &live).unwrap()["value"],
        value
    );
    assert!(reopened.execute(&Memory::default(), &write, &live).is_err());
    assert_eq!(fs::read(&path).unwrap(), old);
    reopened
        .execute(&store, &job("store", key, Some("updated 🔑")), &live)
        .unwrap();
    let new = fs::read(&path).unwrap();
    assert_ne!(old, new);
    assert_eq!(
        sample.execute(&store, &get, &live).unwrap()["value"],
        "updated 🔑"
    );
    let remove = job("delete", key, None);
    assert_eq!(
        sample.execute(&store, &remove, &live).unwrap()["changed"],
        true
    );
    assert_eq!(
        sample.execute(&store, &remove, &live).unwrap()["changed"],
        false
    );
    assert_eq!(
        sample.execute(&store, &list, &live).unwrap()["value"],
        json!([])
    );
}
#[test]
fn damaged_files_missing_vault_and_revoked_grants_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Memory::default();
    let scope = vault::Scope::new(tmp.path(), "fixture.ext", tmp.path(), false);
    let live = AtomicBool::new(false);
    let write = job("store", "test", Some("fixture secret"));
    assert!(scope.execute(&store, &write, &live).is_err());
    assert!(store.0.lock().unwrap().is_empty());
    live.store(true, Ordering::Release);
    scope.execute(&store, &write, &live).unwrap();
    let data = fs::read_dir(tmp.path().join("vault-v1"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|s| s == "sealed"))
        .unwrap();
    let mut broken = fs::read(&data).unwrap();
    broken.pop();
    fs::write(&data, &broken).unwrap();
    assert!(scope.execute(&store, &write, &live).is_err());
    assert_eq!(fs::read(&data).unwrap(), broken);
    assert_eq!(store.0.lock().unwrap().len(), 1);
}
#[test]
fn grants_are_explicit_per_enabled_extension_and_revoked_before_dispatch() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("profile");
    let dir = tmp.path().join("extensions");
    let mut broker = Broker::session(
        &base,
        &[
            json!({"id":"fixture.active","dir":dir}),
            json!({"id":"fixture.other","dir":dir}),
            json!({"id":"fixture.theme","dir":dir,"manifestOnly":true}),
        ],
    );
    assert!(!broker.allow(&json!({"extension":"fixture.theme"})));
    assert!(!broker.allow(&json!({"extension":"fixture.unknown"})));
    let message = json!({"extension":"fixture.active","action":"store","key":1,"name":"fixture","data":"test"});
    assert!(broker.request(&message).is_none());
    assert!(broker.allow(&json!({"extension":"fixture.active"})));
    assert!(broker.request(&message).is_some());
    assert!(broker.request(&message).is_none());
    assert!(
        broker
            .request(&json!({"extension":"fixture.other","action":"keys","key":2}))
            .is_none()
    );
    assert!(
        broker
            .request(
                &json!({"extension":"fixture.active","action":"get","key":3,"name":"x".repeat(513)})
            )
            .is_none()
    );
    assert!(broker.request(&json!({"extension":"fixture.active","action":"store","key":4,"name":"x","data":"x".repeat(65537)})).is_none());
    let (active, keys) = broker.revoke();
    assert!(active);
    assert_eq!(keys, [1]);
    assert!(broker.request(&message).is_none());
    assert!(broker.poll(&Context::default()).is_none());
    assert!(!base.exists());
}
