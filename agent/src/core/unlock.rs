//! Unlock codes typed on the lock wall, checked by the agent itself so they work
//! without the server:
//!   * TOTP from the parent's authenticator app (each 30 s step usable once);
//!   * the parent's static emergency code (can be dictated to someone).
//! Every 3rd wrong attempt in a row starts a lockout of 60 s, 300 s, then 900 s.
//! The whole state is persisted, so a restart does not reset lockouts or replay
//! protection (vigil keeps it in memory only).

use serde::{Deserialize, Serialize};

use super::signing::{random_bytes, sha256_hex};
use super::totp;

pub const LOCKOUTS_SEC: [u64; 3] = [60, 300, 900];
pub const MAX_GRANT_MIN: u32 = 240;

/// Secrets pushed by the server (signed response), stored with DPAPI on Windows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockSecrets {
    /// Base32 TOTP secret.
    #[serde(default)]
    pub totp_secret: Option<String>,
    /// hex(sha256(salt || code)) of the static emergency code.
    #[serde(default)]
    pub code_hash: Option<String>,
    #[serde(default)]
    pub code_salt: Option<String>,
}

impl UnlockSecrets {
    /// Fingerprint sent in heartbeats so the server re-sends secrets only when the
    /// device's copy is outdated. Must match server/src/secrets.js.
    pub fn fingerprint(&self) -> String {
        let s = format!(
            "{}|{}|{}",
            self.totp_secret.as_deref().unwrap_or(""),
            self.code_hash.as_deref().unwrap_or(""),
            self.code_salt.as_deref().unwrap_or("")
        );
        if s == "||" {
            return String::new();
        }
        sha256_hex(s.as_bytes())[..16].to_string()
    }

    pub fn configured(&self) -> bool {
        self.totp_secret.is_some() || self.code_hash.is_some()
    }
}

pub fn hash_code(salt: &str, code: &str) -> String {
    sha256_hex(format!("{salt}{code}").as_bytes())
}

/// A grant made on the PC, reported to the server until acknowledged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantReport {
    pub id: String,
    pub at_ms: i64,
    pub minutes: u32,
    /// "totp" | "code"
    pub method: String,
    #[serde(default)]
    pub step: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockState {
    pub last_totp_step: i64,
    pub failures: u32,
    /// Server-corrected UTC ms; survives reboots.
    pub lockout_until_ms: i64,
    pub pending: Vec<GrantReport>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    Granted { minutes: u32, method: &'static str },
    Wrong { lockout_sec: Option<u64> },
    LockedOut { seconds: u64 },
    NotConfigured,
}

fn normalize(input: &str) -> String {
    input.chars().filter(|c| c.is_ascii_digit()).collect()
}

fn const_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl UnlockState {
    pub fn try_code(
        &mut self,
        secrets: &UnlockSecrets,
        input: &str,
        now_ms: i64,
        minutes: u32,
    ) -> Attempt {
        if !secrets.configured() {
            return Attempt::NotConfigured;
        }
        if now_ms < self.lockout_until_ms {
            return Attempt::LockedOut { seconds: ((self.lockout_until_ms - now_ms + 999) / 1000) as u64 };
        }
        let code = normalize(input);
        let minutes = minutes.clamp(1, MAX_GRANT_MIN);

        // TOTP first: exactly 6 digits, step must be newer than the last one used.
        if let (Some(secret), 6) = (&secrets.totp_secret, code.len()) {
            if let Some(key) = totp::base32_decode(secret) {
                if let Some(step) = totp::match_step(&key, &code, now_ms.div_euclid(1000)) {
                    if step > self.last_totp_step {
                        self.last_totp_step = step;
                        return self.grant(now_ms, minutes, "totp", Some(step));
                    }
                }
            }
        }
        if let (Some(hash), Some(salt)) = (&secrets.code_hash, &secrets.code_salt) {
            if !code.is_empty() && const_eq(&hash_code(salt, &code), hash) {
                return self.grant(now_ms, minutes, "code", None);
            }
        }
        self.failures += 1;
        let mut lockout = None;
        if self.failures % 3 == 0 {
            let tier = ((self.failures / 3) as usize).min(LOCKOUTS_SEC.len()) - 1;
            let sec = LOCKOUTS_SEC[tier];
            self.lockout_until_ms = now_ms + sec as i64 * 1000;
            lockout = Some(sec);
        }
        Attempt::Wrong { lockout_sec: lockout }
    }

    fn grant(&mut self, now_ms: i64, minutes: u32, method: &'static str, step: Option<i64>) -> Attempt {
        self.failures = 0;
        self.lockout_until_ms = 0;
        let id: String = random_bytes(8).iter().map(|b| format!("{b:02x}")).collect();
        self.pending.push(GrantReport { id, at_ms: now_ms, minutes, method: method.into(), step });
        Attempt::Granted { minutes, method }
    }

    /// Latest end of a local grant still pending or recent.
    pub fn grant_until_ms(&self) -> Option<i64> {
        self.pending.iter().map(|g| g.at_ms + g.minutes as i64 * 60_000).max()
    }

    pub fn ack(&mut self, ids: &[String]) {
        self.pending.retain(|g| !ids.contains(&g.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::totp::{code_at, hotp, step_at};

    const SECRET_B32: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    const KEY: &[u8] = b"12345678901234567890";
    const NOW: i64 = 1_796_900_000_000;

    fn secrets() -> UnlockSecrets {
        UnlockSecrets {
            totp_secret: Some(SECRET_B32.into()),
            code_hash: Some(hash_code("salt1", "4821")),
            code_salt: Some("salt1".into()),
        }
    }

    #[test]
    fn totp_grants_once_per_step() {
        let mut st = UnlockState::default();
        let code = code_at(KEY, NOW / 1000);
        assert_eq!(st.try_code(&secrets(), &code, NOW, 60), Attempt::Granted { minutes: 60, method: "totp" });
        // Same code again (replay) is wrong.
        assert_eq!(st.try_code(&secrets(), &code, NOW + 1000, 60), Attempt::Wrong { lockout_sec: None });
        // An older step is rejected too.
        let prev = format!("{:06}", hotp(KEY, (step_at(NOW / 1000) - 1) as u64, 6));
        assert_eq!(st.try_code(&secrets(), &prev, NOW + 2000, 60), Attempt::Wrong { lockout_sec: None });
        assert_eq!(st.pending.len(), 1);
        assert_eq!(st.grant_until_ms(), Some(NOW + 3_600_000));
    }

    #[test]
    fn static_code_with_spaces_and_clamped_minutes() {
        let mut st = UnlockState::default();
        assert_eq!(st.try_code(&secrets(), " 48 21 ", NOW, 9999), Attempt::Granted { minutes: 240, method: "code" });
    }

    #[test]
    fn lockout_tiers_and_reset() {
        let mut st = UnlockState::default();
        let s = secrets();
        let mut t = NOW;
        let mut seen = vec![];
        for _ in 0..9 {
            match st.try_code(&s, "000000", t, 60) {
                Attempt::Wrong { lockout_sec: Some(l) } => {
                    seen.push(l);
                    // during lockout even the right code is refused
                    assert!(matches!(st.try_code(&s, "4821", t + 1000, 60), Attempt::LockedOut { .. }));
                    t += l as i64 * 1000;
                }
                Attempt::Wrong { lockout_sec: None } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(seen, vec![60, 300, 900]);
        assert!(matches!(st.try_code(&s, "4821", t, 60), Attempt::Granted { .. }));
        assert_eq!(st.failures, 0);
    }

    #[test]
    fn not_configured_without_secrets() {
        let mut st = UnlockState::default();
        assert_eq!(st.try_code(&UnlockSecrets::default(), "123456", NOW, 60), Attempt::NotConfigured);
    }

    #[test]
    fn state_survives_serialization() {
        let mut st = UnlockState::default();
        for _ in 0..3 {
            st.try_code(&secrets(), "999999", NOW, 60);
        }
        let back: UnlockState = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert!(matches!(back.clone().try_code(&secrets(), "4821", NOW + 1000, 60), Attempt::LockedOut { .. }));
    }

    #[test]
    fn fingerprint_vector_shared_with_server() {
        // Same pinned value in server/test/unit.test.js.
        let s = UnlockSecrets {
            totp_secret: Some(SECRET_B32.into()),
            code_hash: Some("abc".into()),
            code_salt: Some("salt1".into()),
        };
        assert_eq!(s.fingerprint(), "f0969910a01088f8");
    }

    #[test]
    fn fingerprint_changes_with_secrets() {
        let a = secrets();
        let mut b = secrets();
        b.code_hash = Some(hash_code("salt1", "0000"));
        assert_eq!(a.fingerprint().len(), 16);
        assert_ne!(a.fingerprint(), b.fingerprint());
        assert_eq!(UnlockSecrets::default().fingerprint(), "");
    }
}
