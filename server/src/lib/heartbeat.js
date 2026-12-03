'use strict';
// POST /v1/heartbeat — the agent's only regular call.

const model = require('./model');
const events = require('./events');

const MAX_DAY_SEC = 86400;
const GRANT_MAX_MIN = 240;
const DRIFT_ALERT_SEC = 180;
const SILENT_GAP_SEC = 90;

const AGENT_EVENT_TYPES = new Set([
  'tamper_lockscreen_killed', 'tamper_guardian_repaired', 'code_lockout', 'ui_error', 'test',
]);

function processTelemetry(db, dev, req, nowMs) {
  if (typeof req.instance_id !== 'string' || !req.instance_id) return;
  const awake = Number(req.awake_ms);
  const awakeAtStart = Number(req.awake_ms_at_start);
  if (!Number.isFinite(awake) || !Number.isFinite(awakeAtStart)) return;
  const ctx = { childId: dev.child_id, deviceId: dev.id };
  if (dev.instance_id && dev.awake_ms >= 0) {
    if (req.instance_id !== dev.instance_id) {
      const sameBoot = awakeAtStart >= dev.awake_ms;
      if (sameBoot && !String(dev.goodbye).startsWith(dev.instance_id + ':')) {
        events.log(db, 'tamper_agent_restarted', { ...ctx, ts: nowMs, details: { down_awake_sec: Math.round((awakeAtStart - dev.awake_ms) / 1000) } });
      } else {
        events.log(db, 'agent_started', { ...ctx, ts: nowMs, details: { same_boot: sameBoot } });
      }
    } else {
      const gapSec = (awake - dev.awake_ms) / 1000;
      if (gapSec > SILENT_GAP_SEC) {
        const type = Number(req.failed_attempts) > 0 ? 'agent_offline' : 'tamper_agent_silent';
        events.log(db, type, { ...ctx, ts: nowMs - Math.round(gapSec * 1000), details: { awake_gap_sec: Math.round(gapSec), failed_attempts: Number(req.failed_attempts) || 0 } });
      }
    }
  }
  db.run('UPDATE devices SET instance_id = ?, awake_ms = ? WHERE id = ?', req.instance_id, Math.max(0, Math.round(awake)), dev.id);
}

// Returns the JSON response object. `dev` is the authenticated device row.
function handle(db, dev, req, nowMs = Date.now()) {
  const ctx = { childId: dev.child_id, deviceId: dev.id };
  const childRow = model.childRow(db, dev.child_id);
  const child = model.parseChild(childRow);
  const tz = model.timezone(db);

  return db.tx(() => {
    // 1. Usage: cumulative per date, keep the maximum (idempotent on retries).
    for (const u of Array.isArray(req.usage) ? req.usage.slice(0, 16) : []) {
      if (!/^\d{4}-\d{2}-\d{2}$/.test(u.date)) continue;
      const sec = Math.min(MAX_DAY_SEC, Math.max(0, Math.floor(Number(u.seconds) || 0)));
      db.run(
        `INSERT INTO device_usage (device_id, date, seconds) VALUES (?, ?, ?)
         ON CONFLICT(device_id, date) DO UPDATE SET seconds = MAX(seconds, excluded.seconds)`,
        dev.id, u.date, sec,
      );
    }

    // 2. Grants made on the PC with a code: extend the child's timed unlock once.
    const ackedGrants = [];
    for (const g of Array.isArray(req.grants) ? req.grants.slice(0, 50) : []) {
      if (typeof g.id !== 'string' || !g.id || g.id.length > 64) continue;
      ackedGrants.push(g.id);
      const fresh = db.run('INSERT OR IGNORE INTO applied_grants (device_id, grant_id) VALUES (?, ?)', dev.id, g.id).changes;
      if (!fresh) continue;
      const at = Math.min(Math.max(Number(g.at_ms) || nowMs, nowMs - 2 * 86400000), nowMs + 300000);
      const minutes = Math.min(Math.max(Number(g.minutes) || 0, 1), GRANT_MAX_MIN);
      const until = at + minutes * 60000;
      if (until > nowMs) {
        db.run('UPDATE children SET grant_until_ms = MAX(COALESCE(grant_until_ms, 0), ?) WHERE id = ?', until, dev.child_id);
      }
      events.log(db, 'pc_unlock', { ...ctx, ts: at, details: { minutes, method: g.method === 'totp' ? 'totp' : 'code' } });
    }

    // 3. Events from the agent (tamper etc.), deduplicated by the agent's id.
    const ackedEvents = [];
    for (const e of Array.isArray(req.events) ? req.events.slice(0, 50) : []) {
      if (typeof e.id !== 'string' || !e.id || e.id.length > 64) continue;
      ackedEvents.push(e.id);
      const type = AGENT_EVENT_TYPES.has(e.type) ? e.type : 'agent_event';
      const at = Math.min(Math.max(Number(e.at_ms) || nowMs, nowMs - 7 * 86400000), nowMs + 300000);
      const details = e.details && typeof e.details === 'object' ? e.details : {};
      if (type === 'agent_event') details.original_type = String(e.type).slice(0, 64);
      events.log(db, type, { ...ctx, ts: at, details, extId: `${dev.id}:${e.id}` });
    }

    // 4. Tamper telemetry and device bookkeeping.
    processTelemetry(db, dev, req, nowMs);
    if (typeof req.child_admin === 'boolean') {
      const now = req.child_admin ? 1 : 0;
      if (dev.child_admin === 0 && now === 1) events.log(db, 'tamper_child_admin', ctx);
      if (dev.child_admin === 1 && now === 0) events.log(db, 'child_admin_removed', ctx);
    }
    const pcMs = Date.parse(req.pc_time_utc);
    if (Number.isFinite(pcMs) && Math.abs(pcMs - nowMs) > DRIFT_ALERT_SEC * 1000) {
      const today = model.localAt(nowMs, tz).date;
      const key = `drift:${dev.id}:${today}`;
      events.log(db, 'clock_drift', { ...ctx, details: { drift_sec: Math.round((pcMs - nowMs) / 1000) }, extId: key });
    }
    db.run(
      `UPDATE devices SET last_seen_ms = ?, session_active = ?, locked = ?, lock_reason = ?,
       client_version = ?, child_admin = COALESCE(?, child_admin), failed_attempts = ? WHERE id = ?`,
      nowMs, req.session_active ? 1 : 0, req.locked ? 1 : 0,
      typeof req.lock_reason === 'string' ? req.lock_reason.slice(0, 32) : null,
      typeof req.client_version === 'string' ? req.client_version.slice(0, 32) : null,
      typeof req.child_admin === 'boolean' ? (req.child_admin ? 1 : 0) : null,
      Number(req.failed_attempts) || 0, dev.id,
    );

    // 5. Answer with the current rules and state.
    const fresh = model.parseChild(model.childRow(db, dev.child_id));
    const { state } = model.childState(db, fresh, nowMs);
    const resp = {
      policy: fresh.policy,
      state,
      tz: model.tzInfo(nowMs, tz),
      enforcement: fresh.enforcement,
      message: fresh.message,
      next_check_sec: req.session_active ? 5 : 30,
      acked_grants: ackedGrants,
      acked_events: ackedEvents,
    };
    const sec = model.secrets(db);
    if (req.secrets_fp !== model.secretsFingerprint(sec) && model.secretsFingerprint(sec) !== '') {
      resp.secrets = sec;
    }
    return resp;
  });
}

function goodbye(db, dev, req, nowMs = Date.now()) {
  const reason = ['shutdown', 'uninstall', 'update'].includes(req.reason) ? req.reason : 'service_stop';
  db.run('UPDATE devices SET goodbye = ? WHERE id = ?', `${String(req.instance_id || '').slice(0, 64)}:${reason}`, dev.id);
  const type = { shutdown: 'agent_shutdown', uninstall: 'agent_uninstalled', update: 'agent_updated', service_stop: 'tamper_service_stopped' }[reason];
  events.log(db, type, { childId: dev.child_id, deviceId: dev.id, ts: nowMs });
  return { ok: true };
}

module.exports = { handle, goodbye };
