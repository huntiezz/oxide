//! Profile-local encrypted data for one enabled extension. A randomly named
//! OS-vault entry contains only a 32-byte wrapping key. There is no global
//! credential search, plaintext fallback or use of external keychain tools.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead, digest,
    rand::{SecureRandom, SystemRandom},
};
use std::{collections::BTreeMap, io::Read};
use zeroize::Zeroizing;

const HEADER: &[u8; 8] = b"OXSEAL01";
const ID_SIZE: usize = 16;
const MAX_FILE: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const SERVICE: &str = "Oxide-Native-Extension-Secrets-v1";

pub(super) trait KeyStore: Send + Sync {
    fn read(&self, account: &str) -> Result<Zeroizing<Vec<u8>>, ()>;
    fn create(&self, account: &str, key: &[u8]) -> Result<(), ()>;
    fn rollback(&self, account: &str);
}
#[cfg(not(test))]
pub(super) struct OperatingSystem;

// The service, account, persistence mode and provider are all chosen by
// Rust. A caller cannot supply a keychain identifier or desktop command.
#[cfg(all(not(test), any(windows, target_os = "macos", target_os = "linux")))]
fn entry(account: &str) -> Result<keyring_core::Entry, ()> {
    #[cfg(target_os = "macos")]
    use apple_native_keyring_store::keychain::Store;
    #[cfg(windows)]
    use windows_native_keyring_store::Store;
    #[cfg(target_os = "linux")]
    use zbus_secret_service_keyring_store::Store;

    let store: Arc<keyring_core::CredentialStore> = Store::new().map_err(|_| ())?;
    #[cfg(windows)]
    let modifiers = HashMap::from([("persistence", "local")]);
    #[cfg(not(windows))]
    let modifiers = HashMap::new();
    keyring_core::Entry::new_in_store_with_modifiers(&store, SERVICE, account, &modifiers)
        .map_err(|_| ())
}
#[cfg(all(not(test), not(any(windows, target_os = "macos", target_os = "linux"))))]
fn entry(_: &str) -> Result<keyring_core::Entry, ()> {
    Err(())
}

#[cfg(not(test))]
impl KeyStore for OperatingSystem {
    fn read(&self, account: &str) -> Result<Zeroizing<Vec<u8>>, ()> {
        let encoded = Zeroizing::new(entry(account)?.get_password().map_err(|_| ())?);
        let key = Zeroizing::new(URL_SAFE_NO_PAD.decode(encoded.as_bytes()).map_err(|_| ())?);
        if key.len() != 32 {
            return Err(());
        }
        Ok(key)
    }
    fn create(&self, account: &str, key: &[u8]) -> Result<(), ()> {
        let slot = entry(account)?;
        if !matches!(slot.get_password(), Err(keyring_core::Error::NoEntry)) {
            return Err(());
        }
        // A text-only vault such as KDE Wallet can preserve this encoding.
        let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(key));
        slot.set_password(&encoded).map_err(|_| ())
    }
    fn rollback(&self, account: &str) {
        if let Ok(slot) = entry(account) {
            let _ = slot.delete_credential();
        }
    }
}

#[derive(Clone)]
pub(super) struct Scope {
    root: PathBuf,
    ident: String,
}
#[derive(Default)]
struct Secrets(BTreeMap<String, String>);
struct Archive {
    id: [u8; ID_SIZE],
    key: Zeroizing<Vec<u8>>,
    values: Secrets,
    create: bool,
}
impl Drop for Secrets {
    fn drop(&mut self) {
        for (mut key, mut value) in std::mem::take(&mut self.0) {
            key.zeroize();
            value.zeroize();
        }
    }
}
fn random<const N: usize>() -> Result<[u8; N], ()> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| ())?;
    Ok(bytes)
}
fn hash(parts: &[&[u8]]) -> String {
    let mut context = digest::Context::new(&digest::SHA256);
    for part in parts {
        context.update(&(part.len() as u64).to_le_bytes());
        context.update(part);
    }
    URL_SAFE_NO_PAD.encode(context.finish())
}
fn regular(path: &Path) -> Result<bool, ()> {
    match fs::symlink_metadata(path) {
        Ok(stat) if stat.is_file() && stat.len() <= MAX_FILE as u64 => Ok(true),
        Ok(_) => Err(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(()),
    }
}
fn directory(dir: &Path) -> Result<(), ()> {
    fs::create_dir_all(dir).map_err(|_| ())?;
    if !fs::symlink_metadata(dir).map_err(|_| ())?.is_dir() {
        return Err(());
    }
    Ok(())
}
fn cipher(key: &[u8]) -> Result<aead::LessSafeKey, ()> {
    let key = aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| ())?;
    Ok(aead::LessSafeKey::new(key))
}
impl Scope {
    pub(super) fn new(base: &Path, extension: &str, origin: &Path, signed: bool) -> Self {
        // A local package or separate extension directory cannot inherit a
        // gallery package's data simply by sharing a publisher/name pair.
        let identity = hash(&[
            SERVICE.as_bytes(),
            base.as_os_str().as_encoded_bytes(),
            extension.as_bytes(),
            if signed { b"signed" } else { b"local" },
            origin.as_os_str().as_encoded_bytes(),
        ]);
        Self {
            root: base.to_owned(),
            ident: identity,
        }
    }
    fn account(&self, id: &[u8]) -> String {
        hash(&[SERVICE.as_bytes(), self.ident.as_bytes(), id])
    }
    fn open(&self, file: &Path, store: &dyn KeyStore) -> Result<Archive, ()> {
        let mut bytes = Zeroizing::new(Vec::new());
        fs::File::open(file)
            .map_err(|_| ())?
            .take((MAX_FILE + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        if !bytes.starts_with(HEADER)
            || bytes.len() > MAX_FILE
            || bytes.len() < HEADER.len() + ID_SIZE + aead::NONCE_LEN + 16
        {
            return Err(());
        }
        let (_, body) = bytes.split_at_mut(HEADER.len());
        let (id, body) = body.split_at_mut(ID_SIZE);
        let id: [u8; ID_SIZE] = id.try_into().map_err(|_| ())?;
        let account = self.account(&id);
        let key = store.read(&account)?;
        let (nonce, data) = body.split_at_mut(aead::NONCE_LEN);
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| ())?;
        let raw = cipher(&key)?
            .open_in_place(nonce, aead::Aad::from(account.as_bytes()), data)
            .map_err(|_| ())?;
        let map = Secrets(serde_json::from_slice(raw).map_err(|_| ())?);
        if map.0.len() > MAX_ENTRIES {
            return Err(());
        }
        Ok(Archive {
            id,
            key,
            values: map,
            create: false,
        })
    }
    fn commit(
        &self,
        file: &Path,
        store: &dyn KeyStore,
        archive: &Archive,
        live: &AtomicBool,
    ) -> Result<(), ()> {
        let Archive {
            id,
            key,
            values: map,
            create,
        } = archive;
        if map.0.len() > MAX_ENTRIES {
            return Err(());
        }
        let account = self.account(id);
        let nonce = random::<{ aead::NONCE_LEN }>()?;
        let mut bytes = Zeroizing::new(serde_json::to_vec(&map.0).map_err(|_| ())?);
        if bytes.len() + HEADER.len() + ID_SIZE + aead::NONCE_LEN + 16 > MAX_FILE {
            return Err(());
        }
        cipher(key)?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(account.as_bytes()),
                &mut *bytes,
            )
            .map_err(|_| ())?;
        let mut temp = tempfile::NamedTempFile::new_in(file.parent().ok_or(())?).map_err(|_| ())?;
        for part in [&HEADER[..], id, &nonce, &bytes] {
            temp.write_all(part).map_err(|_| ())?;
        }
        temp.as_file().sync_all().map_err(|_| ())?;
        if !live.load(Ordering::Acquire) {
            return Err(());
        }
        if *create {
            store.create(&account, key)?;
            if !live.load(Ordering::Acquire) || temp.persist_noclobber(file).is_err() {
                store.rollback(&account);
                return Err(());
            }
        } else {
            temp.persist(file).map_err(|_| ())?;
        }
        Ok(())
    }
    pub(super) fn execute(
        &self,
        store: &dyn KeyStore,
        operation: &Operation,
        live: &AtomicBool,
    ) -> Result<Value, ()> {
        if !live.load(Ordering::Acquire) {
            return Err(());
        }
        directory(&self.root)?;
        let dir = self.root.join("vault-v1");
        directory(&dir)?;
        let file = dir.join(format!("{}.sealed", self.ident));
        let lockfile = file.with_extension("lock");
        regular(&lockfile)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lockfile)
            .map_err(|_| ())?;
        lock.try_lock().map_err(|_| ())?;
        let exists = regular(&file)?;
        let mut archive = if exists {
            self.open(&file, store)?
        } else if matches!(operation, Operation::Store(..)) {
            let mut key = Zeroizing::new(vec![0; 32]);
            SystemRandom::new().fill(&mut key).map_err(|_| ())?;
            Archive {
                id: random()?,
                key,
                values: Secrets::default(),
                create: true,
            }
        } else {
            return Ok(match operation {
                Operation::Keys => json!({"ok":true,"value":[]}),
                _ => json!({"ok":true,"changed":false}),
            });
        };
        if !live.load(Ordering::Acquire) {
            return Err(());
        }
        let map = &mut archive.values;
        let changed = match operation {
            Operation::Get(name) => return Ok(json!({"ok":true,"value":map.0.get(name.as_str())})),
            Operation::Keys => {
                return Ok(json!({"ok":true,"value":map.0.keys().collect::<Vec<_>>()}));
            }
            Operation::Store(name, value) => {
                if let Some(mut old) = map.0.insert(name.to_string(), value.to_string()) {
                    old.zeroize();
                }
                true
            }
            Operation::Delete(name) => {
                if let Some((mut k, mut old)) = map.0.remove_entry(name.as_str()) {
                    k.zeroize();
                    old.zeroize();
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.commit(&file, store, &archive, live)?;
        }
        Ok(json!({"ok":true,"changed":changed}))
    }
}
