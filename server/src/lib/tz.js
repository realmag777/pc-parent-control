'use strict';
// Time-zone helpers on Intl only (no dependencies).

const fmtCache = new Map();
function fmt(tz) {
  if (!fmtCache.has(tz)) {
    fmtCache.set(tz, new Intl.DateTimeFormat('en-US', {
      timeZone: tz, hourCycle: 'h23', year: 'numeric', month: '2-digit', day: '2-digit',
      hour: '2-digit', minute: '2-digit', second: '2-digit', weekday: 'short',
    }));
  }
  return fmtCache.get(tz);
}

function isValidTz(tz) {
  try { fmt(tz); return true; } catch { return false; }
}

const WD = { Mon: 0, Tue: 1, Wed: 2, Thu: 3, Fri: 4, Sat: 5, Sun: 6 };

// Local wall time of `utcMs` in `tz`: { date, weekday (Mon = 0), minute, hhmm, offsetMin }
function localAt(utcMs, tz) {
  const p = {};
  for (const part of fmt(tz).formatToParts(new Date(utcMs))) p[part.type] = part.value;
  const y = +p.year, mo = +p.month, d = +p.day, h = +p.hour, mi = +p.minute, s = +p.second;
  const asUtc = Date.UTC(y, mo - 1, d, h, mi, s);
  const offsetMin = Math.round((asUtc - Math.floor(utcMs / 1000) * 1000) / 60000);
  return {
    date: `${p.year}-${p.month}-${p.day}`,
    weekday: WD[p.weekday],
    minute: h * 60 + mi,
    hhmm: `${p.hour}:${p.minute}`,
    offsetMin,
  };
}

const offsetAt = (utcMs, tz) => localAt(utcMs, tz).offsetMin;

// Next offset change within ~400 days, to the minute: { at_ms, offset_min } or null.
function nextChange(utcMs, tz) {
  const cur = offsetAt(utcMs, tz);
  const DAY = 86400000;
  let lo = utcMs;
  let hi = null;
  for (let t = utcMs + DAY; t < utcMs + 400 * DAY; t += DAY) {
    if (offsetAt(t, tz) !== cur) { hi = t; break; }
    lo = t;
  }
  if (hi == null) return null;
  while (hi - lo > 1000) {
    const mid = lo + Math.floor((hi - lo) / 2);
    if (offsetAt(mid, tz) === cur) lo = mid; else hi = mid;
  }
  // The change happens on a minute boundary T with lo < T <= hi < lo + 1 s.
  hi = Math.floor(hi / 60000) * 60000;
  return { at_ms: hi, offset_min: offsetAt(hi, tz) };
}

// TzInfo as the agent expects it. Cached per tz for an hour.
const infoCache = new Map();
function tzInfo(utcMs, tz) {
  const c = infoCache.get(tz);
  if (c && utcMs >= c.from && utcMs < c.from + 3600000 && (!c.info.next_change_ms || utcMs < c.info.next_change_ms)) {
    return c.info;
  }
  const n = nextChange(utcMs, tz);
  const info = { offset_min: offsetAt(utcMs, tz), next_change_ms: n ? n.at_ms : null, next_offset_min: n ? n.offset_min : null };
  infoCache.set(tz, { from: utcMs, info });
  return info;
}

module.exports = { localAt, offsetAt, nextChange, tzInfo, isValidTz };
