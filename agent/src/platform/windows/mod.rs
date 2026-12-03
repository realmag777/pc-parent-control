//! Windows platform: service, lock UI, protected storage, enforcement.

pub mod dpapi;
pub mod enforce;
pub mod pipe;
pub mod selftest;
pub mod service;
pub mod session;
pub mod strings;
pub mod ui;
pub mod util;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::brand;

pub fn data_dir() -> PathBuf {
    let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into());
    PathBuf::from(base).join(brand::DATA_SUBDIR)
}

pub fn install_dir() -> PathBuf {
    let base = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    PathBuf::from(base).join(brand::INSTALL_SUBDIR)
}

/// Non-secret settings written by the installer (`config.json` in the data dir).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalConfig {
    pub server_url: String,
    /// The child's account SID; None = every interactive session is the child's.
    #[serde(default)]
    pub child_sid: Option<String>,
}

impl LocalConfig {
    pub fn path() -> PathBuf {
        data_dir().join("config.json")
    }

    pub fn load() -> Option<LocalConfig> {
        serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()
    }
}

/// Append-only log with one rotation at 1 MB.
pub struct Logger {
    path: PathBuf,
}

impl Logger {
    pub fn new(name: &str) -> Logger {
        Logger { path: data_dir().join(name) }
    }

    pub fn line(&self, msg: &str) {
        use std::io::Write;
        if std::fs::metadata(&self.path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
            let _ = std::fs::rename(&self.path, self.path.with_extension("log.1"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let now = crate::core::time::iso_utc(service::pc_utc_ms());
            let _ = writeln!(f, "{now} {msg}");
        }
    }
}
