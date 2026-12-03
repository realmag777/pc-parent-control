//! Server-corrected UTC. The offset is taken only from signed responses (vigil also
//! trusted the unsigned header), except for one provisional correction used to
//! retry a request the server rejected for a stale timestamp.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerClock {
    pub offset_ms: i64,
}

impl ServerClock {
    pub fn now(&self, pc_utc_ms: i64) -> i64 {
        pc_utc_ms + self.offset_ms
    }

    pub fn observe(&mut self, server_ms: i64, pc_utc_ms: i64) {
        self.offset_ms = server_ms - pc_utc_ms;
    }
}

pub fn parse_server_time(v: Option<&str>) -> Option<i64> {
    let v = v?.trim();
    (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).then(|| v.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_applies() {
        let mut c = ServerClock::default();
        c.observe(10_000, 7_000);
        assert_eq!(c.now(8_000), 11_000);
        assert_eq!(parse_server_time(Some(" 123 ")), Some(123));
        assert_eq!(parse_server_time(Some("12a")), None);
        assert_eq!(parse_server_time(None), None);
    }
}
