//! OS keyring storage for the CurseForge API key (M4.2b).
//!
//! Stored in the system Secret Service under service `fixpack`, entry
//! `curseforge-api-key`. The key is never written to any file. When no keyring
//! service is available, callers get [`KeyringError::NoKeyringService`] and can
//! still pass a session key in memory to [`crate::download_curseforge_mods`].

use thiserror::Error;

/// Service name used in the OS keyring.
pub const KEYRING_SERVICE: &str = "fixpack";
/// Entry name used in the OS keyring for the CurseForge API key.
pub const CURSEFORGE_KEYRING_ENTRY: &str = "curseforge-api-key";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KeyringError {
    #[error(
        "Системное хранилище ключей недоступно (нужен Secret Service / gnome-keyring в сессии): {0}"
    )]
    NoKeyringService(String),
    #[error("Ключ API не может быть пустым")]
    EmptyKey,
    #[error("Ошибка системного хранилища ключей: {0}")]
    Other(String),
}

/// Minimal keyring interface; production uses [`OsKeyringStore`], tests inject
/// an in-memory mock without touching the real OS keyring.
pub trait KeyringStore {
    fn get_key(&self) -> Result<Option<String>, KeyringError>;
    fn set_key(&self, key: &str) -> Result<(), KeyringError>;
    fn delete_key(&self) -> Result<(), KeyringError>;
}

/// Real OS keyring store backed by the `keyring` crate (Linux Secret Service
/// via D-Bus / gnome-keyring).
pub struct OsKeyringStore;

impl OsKeyringStore {
    fn entry() -> Result<keyring::Entry, KeyringError> {
        keyring::Entry::new(KEYRING_SERVICE, CURSEFORGE_KEYRING_ENTRY).map_err(map_keyring_error)
    }
}

impl KeyringStore for OsKeyringStore {
    fn get_key(&self) -> Result<Option<String>, KeyringError> {
        let entry = Self::entry()?;
        match entry.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    fn set_key(&self, key: &str) -> Result<(), KeyringError> {
        let key = key.trim();
        if key.is_empty() {
            return Err(KeyringError::EmptyKey);
        }
        let entry = Self::entry()?;
        entry.set_password(key).map_err(map_keyring_error)
    }

    fn delete_key(&self) -> Result<(), KeyringError> {
        let entry = Self::entry()?;
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(map_keyring_error(error)),
        }
    }
}

fn map_keyring_error(error: keyring::Error) -> KeyringError {
    match error {
        keyring::Error::NoStorageAccess(error) | keyring::Error::PlatformFailure(error) => {
            KeyringError::NoKeyringService(error.to_string())
        }
        keyring::Error::NoEntry => KeyringError::Other("запись не найдена".to_string()),
        other => KeyringError::Other(other.to_string()),
    }
}

/// Reads the stored API key (trimmed, empty treated as absent).
pub fn load_api_key<K: KeyringStore + ?Sized>(store: &K) -> Result<Option<String>, KeyringError> {
    let value = store.get_key()?;
    Ok(value
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty()))
}

/// Saves a trimmed, non-empty API key into the supplied store.
pub fn save_api_key<K: KeyringStore + ?Sized>(store: &K, key: &str) -> Result<(), KeyringError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(KeyringError::EmptyKey);
    }
    store.set_key(key)
}

/// Deletes the stored API key (absent entry is not an error).
pub fn delete_api_key<K: KeyringStore + ?Sized>(store: &K) -> Result<(), KeyringError> {
    store.delete_key()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockStore {
        value: Mutex<Option<String>>,
        calls: Mutex<Vec<&'static str>>,
        fail_with: Mutex<Option<KeyringError>>,
    }

    impl KeyringStore for MockStore {
        fn get_key(&self) -> Result<Option<String>, KeyringError> {
            self.calls.lock().unwrap().push("get");
            if let Some(error) = self.fail_with.lock().unwrap().clone() {
                return Err(error);
            }
            Ok(self.value.lock().unwrap().clone())
        }

        fn set_key(&self, key: &str) -> Result<(), KeyringError> {
            self.calls.lock().unwrap().push("set");
            if let Some(error) = self.fail_with.lock().unwrap().clone() {
                return Err(error);
            }
            *self.value.lock().unwrap() = Some(key.to_string());
            Ok(())
        }

        fn delete_key(&self) -> Result<(), KeyringError> {
            self.calls.lock().unwrap().push("delete");
            if let Some(error) = self.fail_with.lock().unwrap().clone() {
                return Err(error);
            }
            *self.value.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn save_load_delete_with_mock_store() {
        let store = MockStore::default();
        assert_eq!(load_api_key(&store).unwrap(), None);
        assert_eq!(save_api_key(&store, "  secret-key  ").unwrap(), ());
        assert_eq!(load_api_key(&store).unwrap().as_deref(), Some("secret-key"));
        assert!(matches!(
            save_api_key(&store, "   "),
            Err(KeyringError::EmptyKey)
        ));
        assert_eq!(delete_api_key(&store).unwrap(), ());
        assert_eq!(load_api_key(&store).unwrap(), None);
        assert_eq!(
            *store.calls.lock().unwrap(),
            vec!["get", "set", "get", "delete", "get"]
        );
    }

    #[test]
    fn no_keyring_service_is_propagated() {
        let store = MockStore::default();
        *store.fail_with.lock().unwrap() = Some(KeyringError::NoKeyringService(
            "D-Bus unavailable".to_string(),
        ));
        let error = load_api_key(&store).unwrap_err();
        assert!(matches!(error, KeyringError::NoKeyringService(_)));
        let message = error.to_string();
        assert!(message.contains("Secret Service"), "got {message}");
        assert!(message.contains("gnome-keyring"), "got {message}");
        assert!(matches!(
            save_api_key(&store, "key"),
            Err(KeyringError::NoKeyringService(_))
        ));
        assert!(matches!(
            delete_api_key(&store),
            Err(KeyringError::NoKeyringService(_))
        ));
    }

    #[test]
    fn keyring_constants_are_documented_convention() {
        assert_eq!(KEYRING_SERVICE, "fixpack");
        assert_eq!(CURSEFORGE_KEYRING_ENTRY, "curseforge-api-key");
    }
}
