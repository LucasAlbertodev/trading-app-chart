//! The Capital.com credentials the user saves in the settings dialog. The identifier, API key and
//! password go to the credential store (Windows Credential Manager, service `AlbertosCharts`, users
//! `capital.identifier`, `capital.apiKey`, `capital.password`); `capital.json` keeps only the
//! environment and whether secrets exist.

use crate::capital::{Capital, Config};
use crate::secrets::SecretStore;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const USERS: [&str; 3] = ["capital.identifier", "capital.apiKey", "capital.password"];

pub struct CapitalSettings {
    capital: Arc<Capital>,
    file: PathBuf,
    store: Arc<dyn SecretStore>,
    saved: Mutex<Config>,
}

fn clip(v: Option<&Value>, max: usize) -> String {
    v.and_then(Value::as_str).map(|s| s.trim().chars().take(max).collect()).unwrap_or_default()
}

impl CapitalSettings {
    pub fn new(capital: Arc<Capital>, file: PathBuf, store: Arc<dyn SecretStore>) -> Self {
        Self { capital, file, store, saved: Mutex::new(Config::default()) }
    }

    /// Reads what was saved before and hands it to the Capital.com client. Nothing saved is fine.
    pub fn load(&self) {
        let mut cfg = Config::default();
        if let Some(j) = std::fs::read_to_string(&self.file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            cfg.live = j.get("env").and_then(Value::as_str) == Some("live");
            let secret = |user: &str| self.store.get(user).ok().flatten().unwrap_or_default();
            cfg.identifier = secret(USERS[0]);
            cfg.api_key = secret(USERS[1]);
            cfg.password = secret(USERS[2]);
        }
        *self.saved.lock().unwrap() = cfg.clone();
        self.capital.set_config(cfg);
    }

    /// What the dialog shows: never the API key or the password, only that they exist.
    pub fn get(&self) -> Value {
        let c = self.saved.lock().unwrap();
        json!({ "env": c.env(), "identifier": c.identifier, "hasApiKey": !c.api_key.is_empty(), "hasPassword": !c.password.is_empty() })
    }

    /// Saves new credentials after checking they log in. A blank API key or password keeps the saved one.
    pub async fn set(&self, input: &Value) -> Value {
        let previous = self.saved.lock().unwrap().clone();
        let password = input.get("password").and_then(Value::as_str).filter(|p| !p.is_empty()).map(|p| p.chars().take(300).collect::<String>());
        let next = Config {
            live: input.get("env").and_then(Value::as_str) == Some("live"),
            identifier: clip(input.get("identifier"), 200),
            api_key: Some(clip(input.get("apiKey"), 300)).filter(|k| !k.is_empty()).unwrap_or(previous.api_key.clone()),
            password: password.unwrap_or(previous.password.clone()),
        };
        self.capital.set_config(next.clone());
        let status = self.capital.status().await;
        if status["configured"] == true && status["ok"] != true {
            self.capital.set_config(previous);
            return json!({ "ok": false, "error": status["error"] });
        }
        *self.saved.lock().unwrap() = next.clone();
        match self.persist(&next) {
            Ok(()) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": e }),
        }
    }

    fn persist(&self, c: &Config) -> Result<(), String> {
        let any = [&c.identifier, &c.api_key, &c.password].iter().any(|s| !s.is_empty());
        for (user, value) in USERS.iter().zip([&c.identifier, &c.api_key, &c.password]) {
            if value.is_empty() { self.store.delete(user) } else { self.store.set(user, value) }?;
        }
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.file, json!({ "env": c.env(), "has_secrets": any }).to_string()).map_err(|e| e.to_string())
    }
}
