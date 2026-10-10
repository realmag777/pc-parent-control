//! Weekly allowed-time schedule. For each weekday the parent defines zero or
//! more allowed windows (local time). Outside every window the screen is
//! locked by schedule.

use serde::{Deserialize, Serialize};

/// A single allowed window within a day, in minutes from midnight.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Window {
    pub start_min: u32, // inclusive, 0..=1440
    pub end_min: u32,   // exclusive, 0..=1440
}

impl Window {
    pub fn contains(&self, minutes: u32) -> bool {
        minutes >= self.start_min && minutes < self.end_min
    }
}

/// Allowed windows per weekday. Index 0 = Monday .. 6 = Sunday.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeeklySchedule {
    pub days: [Vec<Window>; 7],
}

impl WeeklySchedule {
    /// Always allowed (no schedule restriction) — the default until the parent
    /// sets windows.
    pub fn allow_all() -> Self {
        let full = vec![Window { start_min: 0, end_min: 1440 }];
        WeeklySchedule {
            days: [
                full.clone(),
                full.clone(),
                full.clone(),
                full.clone(),
                full.clone(),
                full.clone(),
                full,
            ],
        }
    }

    /// Is the current local time inside an allowed window?
    pub fn allowed_now(&self) -> bool {
        let (idx, minutes) = local_weekday_and_minutes();
        self.days[idx].iter().any(|w| w.contains(minutes))
    }
}

/// Returns (weekday index Mon=0..Sun=6, minutes since local midnight).
#[cfg(windows)]
fn local_weekday_and_minutes() -> (usize, u32) {
    use winapi::um::minwinbase::SYSTEMTIME;
    use winapi::um::sysinfoapi::GetLocalTime;
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    // wDayOfWeek: 0 = Sunday .. 6 = Saturday -> Mon=0..Sun=6.
    let idx = if st.wDayOfWeek == 0 { 6 } else { (st.wDayOfWeek - 1) as usize };
    let minutes = st.wHour as u32 * 60 + st.wMinute as u32;
    (idx, minutes)
}

#[cfg(not(windows))]
fn local_weekday_and_minutes() -> (usize, u32) {
    (0, 0)
}
