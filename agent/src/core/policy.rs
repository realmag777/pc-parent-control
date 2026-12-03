//! The lock decision. The server runs the same algorithm (server/src/policy.js);
//! both are checked against `shared/decision-vectors.json`.
//!
//! Order:
//!   grant active            -> unlocked
//!   manual lock             -> locked "manual"
//!   outside allowed windows -> locked "hours"
//!   daily limit used up     -> locked "limit"
//!   fail-closed + silent    -> locked "offline"
//!   otherwise               -> unlocked

use serde::{Deserialize, Serialize};

use super::time::LocalTime;

/// Rules for one weekday.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayRule {
    /// Allowed windows `[start, end)` in minutes since local midnight. Empty = no
    /// use that day. `[[0, 1440]]` = the whole day.
    pub windows: Vec<[u16; 2]>,
    /// Daily limit in minutes; 0 = no limit.
    #[serde(default)]
    pub limit_min: u32,
}

impl DayRule {
    pub fn whole_day() -> Self {
        DayRule { windows: vec![[0, 1440]], limit_min: 0 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    /// Monday .. Sunday.
    pub days: Vec<DayRule>,
    /// Lock completely when the server has been silent this many minutes; 0 = off.
    #[serde(default)]
    pub fail_closed_min: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Policy { days: (0..7).map(|_| DayRule::whole_day()).collect(), fail_closed_min: 0 }
    }
}

/// Today's state of the child, as known from the server (plus local additions).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildState {
    #[serde(default)]
    pub manual_lock: bool,
    /// Extra minutes added to today's limit.
    #[serde(default)]
    pub extra_min: u32,
    /// Timed unlock end, UTC milliseconds.
    #[serde(default)]
    pub grant_until_ms: Option<i64>,
    /// Seconds used today (all of the child's devices).
    #[serde(default)]
    pub used_sec: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Manual,
    Hours,
    Limit,
    Offline,
}

impl Reason {
    pub fn code(self) -> &'static str {
        match self {
            Reason::Manual => "manual",
            Reason::Hours => "hours",
            Reason::Limit => "limit",
            Reason::Offline => "offline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub locked: bool,
    pub reason: Option<Reason>,
    /// Minutes until the next lock while unlocked; None = nothing ahead today.
    pub minutes_left: Option<u32>,
    /// While locked by "hours": local "HH:MM" when the next window opens today.
    pub opens_at: Option<String>,
}

fn day(policy: &Policy, weekday: u8) -> DayRule {
    policy.days.get(weekday as usize).cloned().unwrap_or_else(DayRule::whole_day)
}

/// Minutes until the current allowed window closes, following a window that runs
/// to midnight into tomorrow's window that starts at 00:00. None if not in a window.
fn window_left(policy: &Policy, weekday: u8, minute: u16) -> Option<u32> {
    let today = day(policy, weekday);
    let w = today.windows.iter().find(|w| w[0] <= minute && minute < w[1])?;
    let mut left = (w[1] - minute) as u32;
    if w[1] >= 1440 {
        let tomorrow = day(policy, (weekday + 1) % 7);
        if let Some(n) = tomorrow.windows.iter().find(|n| n[0] == 0) {
            if n[1] >= 1440 {
                return None; // open around the clock: nothing ahead
            }
            left += n[1] as u32;
        }
    }
    Some(left)
}

fn next_opening(policy: &Policy, weekday: u8, minute: u16) -> Option<String> {
    day(policy, weekday)
        .windows
        .iter()
        .filter(|w| w[0] > minute)
        .map(|w| w[0])
        .min()
        .map(|m| format!("{:02}:{:02}", m / 60, m % 60))
}

pub fn decide(
    policy: &Policy,
    state: &ChildState,
    now: &LocalTime,
    now_utc_ms: i64,
    server_silent_sec: Option<u64>,
) -> Decision {
    // 1. A timed unlock wins over everything.
    if let Some(until) = state.grant_until_ms {
        if now_utc_ms < until {
            let left = ((until - now_utc_ms + 59_999) / 60_000) as u32;
            return Decision { locked: false, reason: None, minutes_left: Some(left), opens_at: None };
        }
    }
    let locked = |r: Reason, opens_at: Option<String>| Decision {
        locked: true,
        reason: Some(r),
        minutes_left: None,
        opens_at,
    };
    if state.manual_lock {
        return locked(Reason::Manual, None);
    }
    let rule = day(policy, now.weekday);
    let in_window = rule.windows.iter().any(|w| w[0] <= now.minute && now.minute < w[1]);
    if !in_window {
        return locked(Reason::Hours, next_opening(policy, now.weekday, now.minute));
    }
    let used_min = (state.used_sec / 60) as u32;
    let limit_left = if rule.limit_min > 0 {
        let total = rule.limit_min + state.extra_min;
        if used_min >= total {
            return locked(Reason::Limit, None);
        }
        Some(total - used_min)
    } else {
        None
    };
    if policy.fail_closed_min > 0 {
        if let Some(s) = server_silent_sec {
            if s >= policy.fail_closed_min as u64 * 60 {
                return locked(Reason::Offline, None);
            }
        }
    }
    let wl = window_left(policy, now.weekday, now.minute);
    let minutes_left = match (limit_left, wl) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    Decision { locked: false, reason: None, minutes_left, opens_at: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Now {
        weekday: u8,
        minute: u16,
        utc_ms: i64,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        policy: Policy,
        state: ChildState,
        now: Now,
        #[serde(default)]
        server_silent_sec: Option<u64>,
        expect: Decision,
    }

    /// Shared vectors: the server's policy.js must pass the same file.
    #[test]
    fn shared_decision_vectors() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../../shared/decision-vectors.json")).unwrap();
        assert!(cases.len() >= 10);
        for c in cases {
            let now = LocalTime {
                date: "2026-12-07".into(),
                weekday: c.now.weekday,
                minute: c.now.minute,
                hhmm: String::new(),
            };
            let got = decide(&c.policy, &c.state, &now, c.now.utc_ms, c.server_silent_sec);
            assert_eq!(got, c.expect, "case: {}", c.name);
        }
    }
}
