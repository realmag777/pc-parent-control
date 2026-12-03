'use strict';
// Lock decision — must stay identical to agent/src/core/policy.rs.
// Both are tested against shared/decision-vectors.json.

const WHOLE_DAY = { windows: [[0, 1440]], limit_min: 0 };

function defaultPolicy() {
  return { days: Array.from({ length: 7 }, () => ({ windows: [[0, 1440]], limit_min: 0 })), fail_closed_min: 0 };
}

const day = (policy, wd) => (policy.days && policy.days[wd]) || WHOLE_DAY;

function windowLeft(policy, weekday, minute) {
  const w = day(policy, weekday).windows.find((x) => x[0] <= minute && minute < x[1]);
  if (!w) return null;
  let left = w[1] - minute;
  if (w[1] >= 1440) {
    const n = day(policy, (weekday + 1) % 7).windows.find((x) => x[0] === 0);
    if (n) {
      if (n[1] >= 1440) return null;
      left += n[1];
    }
  }
  return left;
}

function nextOpening(policy, weekday, minute) {
  const starts = day(policy, weekday).windows.filter((w) => w[0] > minute).map((w) => w[0]);
  if (!starts.length) return null;
  const m = Math.min(...starts);
  return `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
}

// now = { weekday (0 = Monday), minute }, nowUtcMs, serverSilentSec (or null)
function decide(policy, state, now, nowUtcMs, serverSilentSec) {
  const g = state.grant_until_ms;
  if (g != null && nowUtcMs < g) {
    return { locked: false, reason: null, minutes_left: Math.floor((g - nowUtcMs + 59999) / 60000), opens_at: null };
  }
  const locked = (reason, opensAt = null) => ({ locked: true, reason, minutes_left: null, opens_at: opensAt });
  if (state.manual_lock) return locked('manual');
  const rule = day(policy, now.weekday);
  const inWindow = rule.windows.some((w) => w[0] <= now.minute && now.minute < w[1]);
  if (!inWindow) return locked('hours', nextOpening(policy, now.weekday, now.minute));
  const usedMin = Math.floor((state.used_sec || 0) / 60);
  let limitLeft = null;
  if (rule.limit_min > 0) {
    const total = rule.limit_min + (state.extra_min || 0);
    if (usedMin >= total) return locked('limit');
    limitLeft = total - usedMin;
  }
  if (policy.fail_closed_min > 0 && serverSilentSec != null && serverSilentSec >= policy.fail_closed_min * 60) {
    return locked('offline');
  }
  const wl = windowLeft(policy, now.weekday, now.minute);
  let left = null;
  if (limitLeft != null && wl != null) left = Math.min(limitLeft, wl);
  else left = limitLeft != null ? limitLeft : wl;
  return { locked: false, reason: null, minutes_left: left, opens_at: null };
}

// Validates and normalizes a policy coming from the panel or MCP. Throws Error(code).
function normalizePolicy(p) {
  if (!p || !Array.isArray(p.days) || p.days.length !== 7) throw new Error('days_must_have_7_entries');
  const days = p.days.map((d, i) => {
    const windows = (d.windows || []).map((w) => {
      const [s, e] = w.map(Number);
      if (!Number.isInteger(s) || !Number.isInteger(e) || s < 0 || e > 1440 || s >= e) {
        throw new Error(`bad_window_day_${i}`);
      }
      return [s, e];
    }).sort((a, b) => a[0] - b[0]);
    for (let k = 1; k < windows.length; k++) {
      if (windows[k][0] < windows[k - 1][1]) throw new Error(`overlapping_windows_day_${i}`);
    }
    const limit = Number(d.limit_min || 0);
    if (!Number.isInteger(limit) || limit < 0 || limit > 1440) throw new Error(`bad_limit_day_${i}`);
    return { windows, limit_min: limit };
  });
  const fc = Number(p.fail_closed_min || 0);
  if (!Number.isInteger(fc) || fc < 0 || fc > 1440) throw new Error('bad_fail_closed_min');
  return { days, fail_closed_min: fc };
}

module.exports = { decide, defaultPolicy, normalizePolicy, windowLeft };
