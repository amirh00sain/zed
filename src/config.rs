use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::OnceLock;

use rustls::pki_types::ServerName;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub bind: IpAddr,
    pub port: u16,
    pub sni: String,
    /// Point the OS / desktop proxy at zed while connected.
    pub sysproxy: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bind: IpAddr::from([127, 0, 0, 1]),
            port: 8080,
            sni: "google.com".to_string(),
            sysproxy: true,
        }
    }
}

static DIR_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Use `dir` instead of the platform default (Android has no HOME; tests use a temp dir).
/// Only the first call has an effect. Returns false if a directory was already chosen.
pub fn set_config_dir(dir: PathBuf) -> bool {
    DIR_OVERRIDE.set(dir).is_ok()
}

/// Windows: %APPDATA%\zed   Linux: ~/.config/zed   Android: whatever set_config_dir was given
pub fn config_dir() -> PathBuf {
    if let Some(dir) = DIR_OVERRIDE.get() {
        return dir.clone();
    }
    if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(crate::trust::home_dir)
            .join("zed")
    } else {
        crate::trust::home_dir().join(".config").join("zed")
    }
}

pub fn validate_port(s: &str) -> Result<u16, String> {
    s.trim()
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or_else(|| format!("invalid port: {} (use 1-65535)", s.trim()))
}

pub fn validate_sni(s: &str) -> Result<String, String> {
    let s = s.trim().to_string();
    if s.is_empty() || ServerName::try_from(s.clone()).is_err() {
        return Err(format!("invalid SNI hostname: '{s}'"));
    }
    Ok(s)
}

pub fn load() -> Settings {
    let mut s = Settings::default();
    let Ok(text) = fs::read_to_string(config_dir().join("settings.json")) else {
        return s;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return s;
    };
    if let Some(p) = v
        .get("port")
        .and_then(|x| x.as_u64())
        .and_then(|p| u16::try_from(p).ok())
    {
        if p != 0 {
            s.port = p;
        }
    }
    if let Some(b) = v
        .get("bind")
        .and_then(|x| x.as_str())
        .and_then(|b| b.parse().ok())
    {
        s.bind = b;
    }
    if let Some(n) = v
        .get("sni")
        .and_then(|x| x.as_str())
        .and_then(|n| validate_sni(n).ok())
    {
        s.sni = n;
    }
    if let Some(b) = v.get("sysproxy").and_then(|x| x.as_bool()) {
        s.sysproxy = b;
    }
    s
}

pub fn save(s: &Settings) -> Result<(), String> {
    let dir = config_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let v = serde_json::json!({
        "port": s.port,
        "bind": s.bind.to_string(),
        "sni": s.sni,
        "sysproxy": s.sysproxy,
    });
    fs::write(
        dir.join("settings.json"),
        serde_json::to_string_pretty(&v).unwrap_or_default(),
    )
    .map_err(|e| format!("cannot save settings: {e}"))
}
