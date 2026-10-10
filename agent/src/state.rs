//! Decision logic: given the server directive, the local schedule and any
//! local parent override, decide whether the screen should be locked.

use serde::{Deserialize, Serialize};

use crate::schedule::WeeklySchedule;

/// What the server currently wants. Mirrors the JSON returned by
/// GET /api/v1/device/:id/directive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Directive {
    /// "scheduled" | "force_lock" | "force_unlock"
    pub mode: String,
    /// Unix seconds: timed unlock expiry (overrides schedule until then).
    #[serde(default)]
    pub unlock_until: Option<i64>,
    /// Text shown on the wall.
    #[serde(default)]
    pub message: Option<String>,
    /// Server config version; if higher than local, a config push is attached.
    #[serde(default)]
    pub config_version: u64,
    /// Optional pushed config fields.
    #[serde(default)]
    pub schedule: Option<WeeklySchedule>,
    #[serde(default)]
    pub blocklist: Option<crate::block::Blocklist>,
    #[serde(default)]
    pub password_hash: Option<String>,
    #[serde(default)]
    pub emergency_code_hash: Option<String>,
    #[serde(default)]
    pub poll_interval_secs: Option<u64>,
}

impl Default for Directive {
    fn default() -> Self {
        Directive {
            mode: "scheduled".to_string(),
            unlock_until: None,
            message: None,
            config_version: 0,
            schedule: None,
            blocklist: None,
            password_hash: None,
            emergency_code_hash: None,
            poll_interval_secs: None,
        }
    }
}

fn now_unix() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Combines the latest directive with the local schedule and a local parent
/// override (manual unlock granted by typing the password).
pub struct Decider<'a> {
    pub directive: &'a Directive,
    pub schedule: &'a WeeklySchedule,
    /// Unix seconds until which a local manual unlock is in effect.
    pub local_unlock_until: Option<i64>,
}

impl<'a> Decider<'a> {
    pub fn should_be_locked(&self) -> bool {
        let now = now_unix();

        // 1. Local parent override (password unlock) wins.
        if let Some(until) = self.local_unlock_until {
            if now < until {
                return false;
            }
        }

        // 2. Server timed unlock.
        if let Some(until) = self.directive.unlock_until {
            if now < until {
                return false;
            }
        }

        // 3. Explicit server mode.
        match self.directive.mode.as_str() {
            "force_unlock" => return false,
            "force_lock" => return true,
            _ => {}
        }

        // 4. Fall back to schedule.
        !self.schedule.allowed_now()
    }

    pub fn wall_message(&self) -> String {
        self.directive
            .message
            .clone()
            .unwrap_or_else(|| "Компьютер заблокирован.\nПопроси папу разблокировать.".to_string())
    }
}
