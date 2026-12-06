//! Platform keystore for the vault data key.
//!
//! The data key is generated randomly when the vault is created and never appears
//! in the vault file or in any app-owned plaintext file. This module only hands it to
//! the OS credential store: Secret Service on Linux, Keychain on Apple platforms,
//! Windows Credential Manager on Windows, Android Keystore on Android.
//! The UI gate (see `gate.rs`) decides when the key may be read. Small non-secret
//! markers (the "remember this device" PIN marker) share the same store through the
//! `*_slot` methods; nothing of ours writes them to a file.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine;
use rand::Rng;
use zeroize::Zeroizing;

/// A named slot in the platform keystore, bound to one `vault_id`.
pub trait KeyStore: Send + Sync {
    fn load(&self, vault_id: &str) -> Result<Option<Zeroizing<[u8; 32]>>, String>;
    fn save(&self, vault_id: &str, key: &[u8; 32]) -> Result<(), String>;
    /// Remove the data key for this vault. Used by Settings' "clear local data";
    /// a missing entry is already clear and is not an error.
    fn delete(&self, vault_id: &str) -> Result<(), String>;
    /// Read one of the small, non-vault entries this app keeps beside the data key.
    fn load_slot(&self, slot: &str) -> Result<Option<String>, String>;
    fn save_slot(&self, slot: &str, value: &str) -> Result<(), String>;
    fn clear_slot(&self, slot: &str) -> Result<(), String>;
}

const SERVICE: &str = "totp-vault/data-key";
/// Extra convenience entries live in their own service so a vault id can never
/// collide with a slot name.
const SLOT_SERVICE: &str = "totp-vault/device";

/// The "remember this device" marker for the PIN gate. Its presence lets the unlock
/// screen open without retyping the PIN; it is written only after a PIN was proved and
/// is cleared whenever the PIN changes or the box is unticked. It is not the PIN and
/// not the vault key, and it grants nothing the OS keystore does not already hold.
pub const REMEMBER_SLOT: &str = "unlock-remember";

/// A random, app-owned value for the remember slot. Storing no user-chosen text keeps
/// a PIN that is reused elsewhere out of the credential store.
pub fn new_remember_token() -> String {
    let mut token = [0u8; 32];
    rand::rng().fill_bytes(&mut token);
    base64::engine::general_purpose::STANDARD.encode(token)
}

/// The real, OS-backed store. No file of ours holds this key in the clear.
#[derive(Default)]
pub struct OsKeyStore;

/// The key lives in the platform store as base64; both backends agree on that format so a
/// vault created on one platform keeps the same encoding when read on another.
fn encode(key: &[u8; 32]) -> String {
    base64::engine::general_purpose::STANDARD.encode(key)
}

fn decode(value: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(value.as_bytes())
        .map_err(|_| "keystore: damaged key".to_string())?;
    if raw.len() != 32 {
        return Err("keystore: damaged key length".to_string());
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&raw);
    Ok(key)
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
impl OsKeyStore {
    fn entry(vault_id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, vault_id).map_err(|e| format!("keystore: {e}"))
    }

    fn slot_entry(slot: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SLOT_SERVICE, slot).map_err(|e| format!("keystore: {e}"))
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
impl KeyStore for OsKeyStore {
    fn load(&self, vault_id: &str) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        match Self::entry(vault_id)?.get_password() {
            Ok(value) => decode(&value).map(Some),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("keystore read: {e}")),
        }
    }

    fn save(&self, vault_id: &str, key: &[u8; 32]) -> Result<(), String> {
        Self::entry(vault_id)?
            .set_password(&encode(key))
            .map_err(|e| format!("keystore write: {e}"))
    }

    fn delete(&self, vault_id: &str) -> Result<(), String> {
        match Self::entry(vault_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("keystore delete: {e}")),
        }
    }

    fn load_slot(&self, slot: &str) -> Result<Option<String>, String> {
        match Self::slot_entry(slot)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("keystore slot read: {e}")),
        }
    }

    fn save_slot(&self, slot: &str, value: &str) -> Result<(), String> {
        Self::slot_entry(slot)?
            .set_password(value)
            .map_err(|e| format!("keystore slot write: {e}"))
    }

    fn clear_slot(&self, slot: &str) -> Result<(), String> {
        match Self::slot_entry(slot)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("keystore slot delete: {e}")),
        }
    }
}

/// Android and iOS: `keyring`'s v1 facade has no backend for either (it errors with "must be
/// macOS, Windows, or a non-iOS, non-Android *nix variant"), so this build talks to the
/// platform store directly.
///
/// Android's `android-native-keyring-store` keeps the AES key in Android Keystore and only
/// ciphertext in SharedPreferences; the store's context comes from `ndk-context`, initialized
/// in `android_jni` from the VM ART hands `JNI_OnLoad`. iOS uses the data-protection Keychain
/// through `apple-native-keyring-store::protected`; a development profile supplies the app's
/// default keychain access group.
#[cfg(any(target_os = "android", target_os = "ios"))]
mod direct {
    use super::*;
    use std::sync::OnceLock;

    static STORE: OnceLock<Result<Arc<keyring_core::CredentialStore>, String>> = OnceLock::new();

    /// The process-wide platform store. Built on first use: on Android the Activity exists by
    /// then, so `ActivityThread.currentApplication()` returns the app's `Application`.
    pub(super) fn entry(service: &str, account: &str) -> Result<keyring_core::Entry, String> {
        match STORE.get_or_init(|| {
            #[cfg(target_os = "android")]
            let store: Arc<keyring_core::CredentialStore> = {
                crate::android_jni::ensure_ndk_context()?;
                android_native_keyring_store::Store::new().map_err(|e| format!("keystore: {e}"))?
            };
            #[cfg(target_os = "ios")]
            let store: Arc<keyring_core::CredentialStore> =
                apple_native_keyring_store::protected::Store::new()
                    .map_err(|e| format!("keystore: {e}"))?;

            keyring_core::set_default_store(store.clone());
            Ok(store)
        }) {
            Ok(_) => {
                keyring_core::Entry::new(service, account).map_err(|e| format!("keystore: {e}"))
            }
            Err(e) => Err(e.clone()),
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
impl KeyStore for OsKeyStore {
    fn load(&self, vault_id: &str) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        match direct::entry(SERVICE, vault_id)?.get_password() {
            Ok(value) => decode(&value).map(Some),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("keystore read: {e}")),
        }
    }

    fn save(&self, vault_id: &str, key: &[u8; 32]) -> Result<(), String> {
        direct::entry(SERVICE, vault_id)?
            .set_password(&encode(key))
            .map_err(|e| format!("keystore write: {e}"))
    }

    fn delete(&self, vault_id: &str) -> Result<(), String> {
        match direct::entry(SERVICE, vault_id)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("keystore delete: {e}")),
        }
    }

    fn load_slot(&self, slot: &str) -> Result<Option<String>, String> {
        match direct::entry(SLOT_SERVICE, slot)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("keystore slot read: {e}")),
        }
    }

    fn save_slot(&self, slot: &str, value: &str) -> Result<(), String> {
        direct::entry(SLOT_SERVICE, slot)?
            .set_password(value)
            .map_err(|e| format!("keystore slot write: {e}"))
    }

    fn clear_slot(&self, slot: &str) -> Result<(), String> {
        match direct::entry(SLOT_SERVICE, slot)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("keystore slot delete: {e}")),
        }
    }
}

/// In-memory store used by headless tests and scenes. It must never be installed in
/// a running app: it has none of the OS protections this module exists for.
#[derive(Clone, Default)]
pub struct MemoryKeyStore {
    keys: Arc<Mutex<HashMap<String, Zeroizing<[u8; 32]>>>>,
    slots: Arc<Mutex<HashMap<String, String>>>,
}

impl KeyStore for MemoryKeyStore {
    fn load(&self, vault_id: &str) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        Ok(self
            .keys
            .lock()
            .map_err(|e| e.to_string())?
            .get(vault_id)
            .map(|k| Zeroizing::new(**k)))
    }

    fn save(&self, vault_id: &str, key: &[u8; 32]) -> Result<(), String> {
        self.keys
            .lock()
            .map_err(|e| e.to_string())?
            .insert(vault_id.to_string(), Zeroizing::new(*key));
        Ok(())
    }

    fn delete(&self, vault_id: &str) -> Result<(), String> {
        self.keys
            .lock()
            .map_err(|e| e.to_string())?
            .remove(vault_id);
        Ok(())
    }

    fn load_slot(&self, slot: &str) -> Result<Option<String>, String> {
        Ok(self
            .slots
            .lock()
            .map_err(|e| e.to_string())?
            .get(slot)
            .cloned())
    }

    fn save_slot(&self, slot: &str, value: &str) -> Result<(), String> {
        self.slots
            .lock()
            .map_err(|e| e.to_string())?
            .insert(slot.to_string(), value.to_string());
        Ok(())
    }

    fn clear_slot(&self, slot: &str) -> Result<(), String> {
        self.slots.lock().map_err(|e| e.to_string())?.remove(slot);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_is_scoped_to_vault_id() {
        let store = MemoryKeyStore::default();
        let a = [7u8; 32];
        let b = [9u8; 32];
        store.save("a", &a).unwrap();
        store.save("b", &b).unwrap();
        assert_eq!(&store.load("a").unwrap().unwrap()[..], &a[..]);
        assert_eq!(&store.load("b").unwrap().unwrap()[..], &b[..]);
        assert!(store.load("c").unwrap().is_none());
    }

    #[test]
    fn memory_store_slots_round_trip_and_clear() {
        let store = MemoryKeyStore::default();
        assert!(store.load_slot(REMEMBER_SLOT).unwrap().is_none());
        store.save_slot(REMEMBER_SLOT, "token").unwrap();
        assert_eq!(
            store.load_slot(REMEMBER_SLOT).unwrap().as_deref(),
            Some("token")
        );
        store.clear_slot(REMEMBER_SLOT).unwrap();
        assert!(store.load_slot(REMEMBER_SLOT).unwrap().is_none());
        assert!(store.load("token").unwrap().is_none());
    }

    #[test]
    fn remember_tokens_are_random_and_not_empty() {
        assert_ne!(new_remember_token(), new_remember_token());
        assert!(!new_remember_token().is_empty());
    }
}
