//! Active-time book kept by the agent, per local date. Reported to the server as
//! cumulative totals (idempotent: the server keeps the maximum it has seen), so
//! time used while the server is unreachable is still counted.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Ticks longer than this are a sleep/suspend gap and count nothing.
pub const GAP_MS: u64 = 30_000;
/// Longest stretch one tick may add.
pub const MAX_DELTA_MS: u64 = 15_000;
const KEEP_DAYS: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageBook {
    /// date (YYYY-MM-DD) -> milliseconds of active use on this device
    pub days: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageDay {
    pub date: String,
    pub seconds: u64,
}

pub fn counted_delta(dt_ms: u64) -> u64 {
    if dt_ms > GAP_MS {
        0
    } else {
        dt_ms.min(MAX_DELTA_MS)
    }
}

impl UsageBook {
    pub fn add(&mut self, date: &str, ms: u64) {
        if ms == 0 {
            return;
        }
        *self.days.entry(date.to_string()).or_insert(0) += ms;
        while self.days.len() > KEEP_DAYS {
            let first = self.days.keys().next().cloned().unwrap();
            self.days.remove(&first);
        }
    }

    pub fn seconds(&self, date: &str) -> u64 {
        self.days.get(date).copied().unwrap_or(0) / 1000
    }

    pub fn report(&self) -> Vec<UsageDay> {
        self.days
            .iter()
            .map(|(d, ms)| UsageDay { date: d.clone(), seconds: ms / 1000 })
            .filter(|u| u.seconds > 0)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_and_caps() {
        assert_eq!(counted_delta(1000), 1000);
        assert_eq!(counted_delta(20_000), 15_000);
        assert_eq!(counted_delta(30_001), 0);
    }

    #[test]
    fn accumulates_and_prunes() {
        let mut b = UsageBook::default();
        for _ in 0..120 {
            b.add("2026-12-07", 500);
        }
        assert_eq!(b.seconds("2026-12-07"), 60);
        for d in 1..=10 {
            b.add(&format!("2026-11-{d:02}"), 1000);
        }
        assert_eq!(b.days.len(), 8);
        assert!(b.days.contains_key("2026-12-07"));
        assert_eq!(b.report().last().unwrap().seconds, 60);
    }
}
