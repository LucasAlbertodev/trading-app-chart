//! Secrets live in the operating system's credential store (Windows Credential Manager), never in
//! a plain file. The trait lets tests use memory instead.

use std::collections::HashMap;
use std::sync::Mutex;

pub const SERVICE: &str = "AlbertosCharts";

pub trait SecretStore: Send + Sync {
    fn get(&self, user: &str) -> Result<Option<String>, String>;
    fn set(&self, user: &str, secret: &str) -> Result<(), String>;
    /// Removing what isn't there is not an error.
    fn delete(&self, user: &str) -> Result<(), String>;
}

/// The system credential store, one entry per `user` under the service name.
pub struct SystemStore {
    service: String,
}

impl SystemStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self { service: service.into() }
    }

    fn entry(&self, user: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.service, user).map_err(|e| e.to_string())
    }
}

impl Default for SystemStore {
    fn default() -> Self {
        Self::new(SERVICE)
    }
}

impl SecretStore for SystemStore {
    fn get(&self, user: &str) -> Result<Option<String>, String> {
        match self.entry(user)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, user: &str, secret: &str) -> Result<(), String> {
        self.entry(user)?.set_password(secret).map_err(|e| e.to_string())
    }

    fn delete(&self, user: &str) -> Result<(), String> {
        match self.entry(user)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, user: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(user).cloned())
    }

    fn set(&self, user: &str, secret: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(user.to_string(), secret.to_string());
        Ok(())
    }

    fn delete(&self, user: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(user);
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Runs on the Windows runner only: the real Credential Manager round trip.
    #[test]
    fn credential_manager_round_trip() {
        let store = SystemStore::new("AlbertosCharts-test");
        store.delete("probe").unwrap();
        assert_eq!(store.get("probe").unwrap(), None);
        store.set("probe", "s3cret").unwrap();
        assert_eq!(store.get("probe").unwrap().as_deref(), Some("s3cret"));
        store.delete("probe").unwrap();
        assert_eq!(store.get("probe").unwrap(), None);
    }
}
