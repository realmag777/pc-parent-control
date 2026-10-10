//! Local configuration for the parental-control agent.
//! Stored as JSON next to the executable. Secrets (parent password, emergency
//! code) are kept only as SHA-256 hashes, never in clear text.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

use crate::block::Blocklist;
use crate::schedule::WeeklySchedule;

pub fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    let out = h.finalize();
    out.iter().map(|b| format!("{:02x}", b)).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Base URL of the parent's control server (e.g. https://kids.example.com).
    pub server_url: String,
    /// Stable id of this device, registered on the server.
    pub device_id: String,
    /// Shared token used to authenticate this device to the server.
    pub device_token: String,
    /// Seconds between polls of the server.
    pub poll_interval_secs: u64,
    /// Parent "super password" (hash only). Unlocks locally at any time.
    pub password_hash: String,
    /// Emergency offline code (hash only). Works with no network — fallback
    /// so the machine never depends on the server being reachable.
    pub emergency_code_hash: String,
    /// Weekly allowed-time schedule.
    pub schedule: WeeklySchedule,
    /// Optional targeted blocking (sites via hosts, apps by process name).
    #[serde(default)]
    pub blocklist: Blocklist,
    /// Bumped by the server whenever it pushes new config; lets the agent
    /// know a change arrived.
    pub config_version: u64,
}

impl Config {
    pub fn path() -> PathBuf {
        // Next to the executable, falling back to the working directory.
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                return dir.join("blocker-config.json");
            }
        }
        PathBuf::from("blocker-config.json")
    }

    pub fn load() -> Option<Config> {
        let p = Config::path();
        let data = std::fs::read_to_string(&p).ok()?;
        serde_json::from_str(&data).ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Config::path();
        let data = serde_json::to_string_pretty(self).expect("serialize config");
        std::fs::write(p, data)
    }

    /// A safe default used by `blocker install` as a starting point.
    pub fn default_for_setup() -> Config {
        Config {
            server_url: "http://127.0.0.1:8300".to_string(),
            device_id: "child-pc-1".to_string(),
            device_token: "CHANGE_ME".to_string(),
            poll_interval_secs: 30,
            // Default parent password "admin" — MUST be changed on setup.
            password_hash: sha256_hex("admin"),
            // Default emergency code "000000" — MUST be changed on setup.
            emergency_code_hash: sha256_hex("000000"),
            schedule: WeeklySchedule::allow_all(),
            blocklist: Blocklist::default(),
            config_version: 0,
        }
    }

    pub fn check_password(&self, attempt: &str) -> bool {
        sha256_hex(attempt) == self.password_hash
    }

    pub fn check_emergency(&self, attempt: &str) -> bool {
        sha256_hex(attempt) == self.emergency_code_hash
    }
}
