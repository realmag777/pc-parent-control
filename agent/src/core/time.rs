//! Local time of the child's PC, computed from server-corrected UTC and the
//! time-zone offset the server sends. The PC's own time zone setting is ignored on
//! purpose: a standard user may change the time zone, but not the server's.

use serde::{Deserialize, Serialize};

/// Offset information pushed by the server for the parent's configured time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TzInfo {
    /// Current UTC offset in minutes (e.g. 60 for CET).
    pub offset_min: i32,
    /// Next offset change (DST), UTC milliseconds, if known.
    #[serde(default)]
    pub next_change_ms: Option<i64>,
    /// Offset after `next_change_ms`.
    #[serde(default)]
    pub next_offset_min: Option<i32>,
}

impl Default for TzInfo {
    fn default() -> Self {
        TzInfo { offset_min: 0, next_change_ms: None, next_offset_min: None }
    }
}

impl TzInfo {
    /// Offset in effect at `utc_ms` (handles one pending DST change while offline).
    pub fn offset_at(&self, utc_ms: i64) -> i32 {
        match (self.next_change_ms, self.next_offset_min) {
            (Some(at), Some(next)) if utc_ms >= at => next,
            _ => self.offset_min,
        }
    }
}

/// A local wall-clock moment, reduced to what the policy needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTime {
    /// `YYYY-MM-DD`
    pub date: String,
    /// 0 = Monday .. 6 = Sunday
    pub weekday: u8,
    /// Minutes since local midnight, 0..1440
    pub minute: u16,
    /// "HH:MM" for display
    pub hhmm: String,
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's algorithm.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn local_at(utc_ms: i64, tz: &TzInfo) -> LocalTime {
    let local_ms = utc_ms + tz.offset_at(utc_ms) as i64 * 60_000;
    let days = local_ms.div_euclid(86_400_000);
    let ms_of_day = local_ms.rem_euclid(86_400_000);
    let minute = (ms_of_day / 60_000) as u16;
    let (y, m, d) = civil_from_days(days);
    // 1970-01-01 was a Thursday (index 3 with Monday = 0).
    let weekday = ((days + 3).rem_euclid(7)) as u8;
    LocalTime {
        date: format!("{y:04}-{m:02}-{d:02}"),
        weekday,
        minute,
        hhmm: format!("{:02}:{:02}", minute / 60, minute % 60),
    }
}

/// Format UTC milliseconds as an ISO-8601 string with a `Z` suffix.
pub fn iso_utc(utc_ms: i64) -> String {
    let days = utc_ms.div_euclid(86_400_000);
    let ms = utc_ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let s = ms / 1000;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        s / 3600,
        (s / 60) % 60,
        s % 60,
        ms % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_is_thursday() {
        let t = local_at(0, &TzInfo::default());
        assert_eq!(t.date, "1970-01-01");
        assert_eq!(t.weekday, 3);
        assert_eq!(t.minute, 0);
    }

    #[test]
    fn known_date_and_offset() {
        // 2026-12-03T22:30:00Z is a Thursday; +120 min -> Friday 00:30.
        let utc = 1_796_337_000_000;
        let t = local_at(utc, &TzInfo { offset_min: 0, next_change_ms: None, next_offset_min: None });
        assert_eq!((t.date.as_str(), t.weekday, t.hhmm.as_str()), ("2026-12-03", 3, "22:30"));
        let t = local_at(utc, &TzInfo { offset_min: 120, next_change_ms: None, next_offset_min: None });
        assert_eq!((t.date.as_str(), t.weekday, t.hhmm.as_str()), ("2026-12-04", 4, "00:30"));
    }

    #[test]
    fn pending_dst_change_applies_offline() {
        let tz = TzInfo { offset_min: 60, next_change_ms: Some(1000), next_offset_min: Some(120) };
        assert_eq!(tz.offset_at(999), 60);
        assert_eq!(tz.offset_at(1000), 120);
    }

    #[test]
    fn iso_format() {
        assert_eq!(iso_utc(1_796_337_000_123), "2026-12-03T22:30:00.123Z");
    }
}
