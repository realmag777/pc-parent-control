//! Wire format between the agent and the server (`POST /v1/heartbeat`, `/v1/pair`).
//! Field names are snake_case on both sides; see server/src/heartbeat.js.

use serde::{Deserialize, Serialize};

use super::policy::{ChildState, Policy};
use super::time::TzInfo;
use super::unlock::{GrantReport, UnlockSecrets};
use super::usage::UsageDay;

/// Something the agent noticed and must tell the parent (tamper, offline unlock…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub at_ms: i64,
    #[serde(default)]
    pub details: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatReq {
    pub session_active: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    /// Raw PC clock, for drift detection only.
    pub pc_time_utc: String,
    pub client_version: String,
    pub instance_id: String,
    pub awake_ms: u64,
    pub awake_ms_at_start: u64,
    pub failed_attempts: u32,
    pub secrets_fp: String,
    pub usage: Vec<UsageDay>,
    pub grants: Vec<GrantReport>,
    pub events: Vec<AgentEvent>,
    pub child_admin: Option<bool>,
}

/// Site / app / internet controls for the child's session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enforcement {
    #[serde(default)]
    pub sites: Vec<String>,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub internet_off: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HeartbeatResp {
    pub policy: Policy,
    pub state: ChildState,
    pub tz: TzInfo,
    #[serde(default)]
    pub enforcement: Enforcement,
    /// Parent's text for the lock wall.
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default = "default_next_check")]
    pub next_check_sec: u32,
    /// Present only when the device's `secrets_fp` is outdated.
    #[serde(default)]
    pub secrets: Option<UnlockSecrets>,
    #[serde(default)]
    pub acked_grants: Vec<String>,
    #[serde(default)]
    pub acked_events: Vec<String>,
}

fn default_next_check() -> u32 {
    5
}

#[derive(Debug, Serialize)]
pub struct PairReq<'a> {
    pub code: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct PairResp {
    pub signing_key: String,
}
