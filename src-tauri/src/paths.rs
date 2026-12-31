//! Where the app keeps its files: `%APPDATA%\AlbertosCharts\` on Windows, the same folder name the
//! Electron app uses, so data is portable between the two builds. Other systems (development only)
//! use `AlbertosCharts-rust`, so a test run never touches the Mac app's own files.

use std::path::{Path, PathBuf};

pub const APP_FOLDER: &str = "AlbertosCharts";

#[derive(Clone, Debug)]
pub struct AppPaths {
    root: PathBuf,
}

impl AppPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The per-user data folder of this operating system (not created until something is saved).
    pub fn default_root() -> PathBuf {
        let base = if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else if cfg!(target_os = "macos") {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
        } else {
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        };
        let folder = if cfg!(windows) { APP_FOLDER.to_string() } else { format!("{APP_FOLDER}-rust") };
        base.unwrap_or_else(std::env::temp_dir).join(folder)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn proxy_file(&self) -> PathBuf {
        self.root.join("proxy.json")
    }

    pub fn gpu_file(&self) -> PathBuf {
        self.root.join("gpu.json")
    }

    pub fn capital_file(&self) -> PathBuf {
        self.root.join("capital.json")
    }
}

impl Default for AppPaths {
    fn default() -> Self {
        Self::new(Self::default_root())
    }
}
