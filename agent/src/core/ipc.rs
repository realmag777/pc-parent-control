//! Messages between the service and the lock UI (JSON lines over a named pipe on
//! Windows). Only codes and data cross the pipe; the UI owns the wording.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockView {
    /// "manual" | "hours" | "limit" | "offline" | "unpaired"
    pub reason: String,
    /// Local "HH:MM" (server time, parent's time zone).
    pub clock: String,
    /// When the next allowed window opens today, "HH:MM".
    #[serde(default)]
    pub opens_at: Option<String>,
    /// Parent's message.
    #[serde(default)]
    pub message: Option<String>,
    /// Show the code field (secrets are configured).
    pub code_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToUi {
    Lock { view: LockView },
    Unlock,
    /// A few minutes left before the next lock.
    Warn { minutes: u32 },
    CodeResult {
        ok: bool,
        #[serde(default)]
        minutes: Option<u32>,
        /// "wrong" | "lockout" | "not_configured"
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        lockout_sec: Option<u64>,
    },
    Exit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromUi {
    Code { code: String, minutes: u32 },
    /// "Try again" on the offline wall: contact the server now.
    RetryNow,
}

pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    let mut v = serde_json::to_vec(msg).expect("serializable");
    v.push(b'\n');
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shape() {
        let m = ToUi::CodeResult { ok: false, minutes: None, error: Some("wrong".into()), lockout_sec: None };
        let s = String::from_utf8(encode(&m)).unwrap();
        assert!(s.starts_with("{\"type\":\"code_result\""));
        let back: FromUi = serde_json::from_str("{\"type\":\"code\",\"code\":\"123456\",\"minutes\":60}").unwrap();
        assert_eq!(back, FromUi::Code { code: "123456".into(), minutes: 60 });
    }
}
