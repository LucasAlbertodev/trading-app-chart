//! GPU acceleration of the charts. The charts are drawn on a <canvas>; WebView2 (Chromium) rasterizes
//! it and composes the window on the GPU through ANGLE, which talks to Direct3D 11 (the default on
//! Windows), Vulkan or OpenGL. The backend is chosen in Data sources -> GPU acceleration, saved in
//! `gpu.json` and applied through WebView2's launch arguments, so a change needs a restart.

use serde_json::{json, Value};
use std::path::PathBuf;

#[cfg(windows)]
const BACKENDS: &[&str] = &["auto", "d3d11", "vulkan", "gl", "off"];
#[cfg(target_os = "macos")]
const BACKENDS: &[&str] = &["auto", "metal", "gl", "off"];
#[cfg(not(any(windows, target_os = "macos")))]
const BACKENDS: &[&str] = &["auto", "vulkan", "gl", "off"];

const AUTO: &str = if cfg!(windows) { "d3d11" } else if cfg!(target_os = "macos") { "metal" } else { "vulkan" };

pub struct Gpu {
    file: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub backend: String,
    pub fell_back: Option<String>,
}

impl Gpu {
    pub fn new(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn available() -> Vec<&'static str> {
        BACKENDS.to_vec()
    }

    pub fn load(&self) -> Saved {
        let j: Value = std::fs::read_to_string(&self.file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let backend = j.get("backend").and_then(Value::as_str).filter(|b| BACKENDS.contains(b)).unwrap_or("auto").to_string();
        Saved { backend, fell_back: j.get("fellBack").and_then(Value::as_str).map(str::to_string) }
    }

    /// The backend in force this run: `WICKLINE_GPU` (for testing) over the saved one; `auto` resolved.
    pub fn chosen(&self) -> String {
        std::env::var("WICKLINE_GPU").ok().filter(|b| BACKENDS.contains(&b.as_str())).unwrap_or_else(|| self.load().backend)
    }

    pub fn effective(&self) -> String {
        match self.chosen().as_str() {
            "auto" => AUTO.to_string(),
            other => other.to_string(),
        }
    }

    /// What the page shows: the choice, the ones on offer, what is in use and why it may differ.
    pub fn state(&self) -> Value {
        let effective = self.effective();
        json!({
            "backend": self.chosen(),
            "available": BACKENDS,
            "active": effective,
            "renderer": "",
            "status": {},
            "fellBack": self.load().fell_back,
        })
    }

    /// Saves a backend for the next start. False when this system doesn't offer it.
    pub fn set(&self, backend: &str) -> bool {
        if !BACKENDS.contains(&backend) {
            return false;
        }
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&self.file, json!({ "backend": backend, "fellBack": Value::Null }).to_string()).is_ok()
    }
}

/// WebView2 (Chromium) launch arguments for a backend that is already resolved (never `auto`).
pub fn webview_args(effective: &str) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    match effective {
        "off" => s(&["--disable-gpu"]),
        other => {
            // Use the GPU even if Chromium's blocklist says no (old Intel GPUs, say) and rasterize the
            // charts' canvas on it, without intermediate copies.
            let mut args = s(&["--ignore-gpu-blocklist", "--enable-gpu-rasterization", "--enable-zero-copy", "--enable-features=CanvasOopRasterization"]);
            match other {
                "d3d11" => args.push("--use-angle=d3d11".into()),
                "gl" => args.push("--use-angle=gl".into()),
                "metal" => args.push("--use-angle=metal".into()),
                "vulkan" => {
                    args.push("--use-angle=vulkan".into());
                    args.push("--use-vulkan".into());
                    args[3] = "--enable-features=CanvasOopRasterization,Vulkan,VulkanFromANGLE,DefaultANGLEVulkan".into();
                }
                _ => {}
            }
            args
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("albertoscharts-gpu-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("gpu.json")
    }

    #[test]
    fn the_choice_is_saved_and_unknown_ones_are_refused() {
        let file = temp("save");
        let g = Gpu::new(file.clone());
        assert_eq!(g.load(), Saved { backend: "auto".into(), fell_back: None });
        assert!(g.set("gl"));
        assert_eq!(g.load().backend, "gl");
        assert!(!g.set("directx12"));
        assert_eq!(g.load().backend, "gl");
        std::fs::write(&file, "garbage").unwrap();
        assert_eq!(g.load().backend, "auto");
        std::fs::write(&file, r#"{"backend":"bogus","fellBack":"vulkan"}"#).unwrap();
        assert_eq!(g.load(), Saved { backend: "auto".into(), fell_back: Some("vulkan".into()) });
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn the_file_has_the_electron_apps_shape() {
        let file = temp("shape");
        let g = Gpu::new(file.clone());
        assert!(g.set("off"));
        assert_eq!(serde_json::from_str::<Value>(&std::fs::read_to_string(&file).unwrap()).unwrap(), json!({"backend":"off","fellBack":null}));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn windows_offers_direct3d_vulkan_opengl_and_off() {
        if cfg!(windows) {
            assert_eq!(Gpu::available(), ["auto", "d3d11", "vulkan", "gl", "off"]);
        }
        assert!(Gpu::available().contains(&"gl") && Gpu::available().contains(&"off") && Gpu::available()[0] == "auto");
    }

    #[test]
    fn each_backend_has_its_chromium_arguments() {
        assert_eq!(webview_args("off"), ["--disable-gpu"]);
        let d3d = webview_args("d3d11");
        assert!(d3d.contains(&"--use-angle=d3d11".to_string()) && d3d.contains(&"--ignore-gpu-blocklist".to_string()));
        assert!(webview_args("gl").contains(&"--use-angle=gl".to_string()));
        let vk = webview_args("vulkan");
        assert!(vk.contains(&"--use-angle=vulkan".to_string()) && vk.contains(&"--use-vulkan".to_string()));
        assert!(vk.iter().any(|a| a.starts_with("--enable-features=") && a.contains("Vulkan,VulkanFromANGLE,DefaultANGLEVulkan") && a.contains("CanvasOopRasterization")));
        assert_eq!(d3d.iter().filter(|a| a.starts_with("--enable-features=")).count(), 1, "one --enable-features, Chromium keeps only the last");
    }
}
