'use strict';
// Journal and alerts.

// Event types that need the parent's attention (shown as alerts until confirmed).
const ALERT_TYPES = new Set([
  'tamper_lockscreen_killed', 'tamper_guardian_repaired', 'tamper_service_stopped',
  'tamper_agent_restarted', 'tamper_agent_silent', 'tamper_child_admin',
  'code_lockout', 'admin_login_locked', 'pairing_code_invalidated', 'clock_drift',
]);

function log(db, type, { childId = null, deviceId = null, details = {}, ts = null, extId = null } = {}) {
  if (ts == null) ts = db.now ? db.now() : Date.now();
  const alert = ALERT_TYPES.has(type) ? 1 : 0;
  try {
    db.run(
      'INSERT INTO events (ts_ms, type, child_id, device_id, details_json, alert, ext_id) VALUES (?, ?, ?, ?, ?, ?, ?)',
      ts, type, childId, deviceId, JSON.stringify(details || {}), alert, extId,
    );
    return true;
  } catch (e) {
    if (String(e.message).includes('UNIQUE')) return false; // duplicate ext_id
    throw e;
  }
}

function list(db, { sinceMs = 0, childId = null, alertsOnly = false, limit = 500 } = {}) {
  const where = ['e.ts_ms >= ?'];
  const args = [sinceMs];
  if (childId != null) { where.push('e.child_id = ?'); args.push(childId); }
  if (alertsOnly) where.push('e.alert = 1 AND e.acked_ms IS NULL');
  return db.all(
    `SELECT e.*, d.name AS device_name, c.name AS child_name FROM events e
     LEFT JOIN devices d ON d.id = e.device_id LEFT JOIN children c ON c.id = e.child_id
     WHERE ${where.join(' AND ')} ORDER BY e.ts_ms DESC, e.id DESC LIMIT ${Number(limit) | 0}`,
    ...args,
  ).map((e) => ({
    id: e.id, ts_ms: e.ts_ms, type: e.type, child_id: e.child_id, child_name: e.child_name,
    device_id: e.device_id, device_name: e.device_name, details: JSON.parse(e.details_json),
    alert: !!e.alert, acked: e.acked_ms != null,
  }));
}

function ack(db, ids, nowMs = Date.now()) {
  if (!ids || !ids.length) {
    return db.run('UPDATE events SET acked_ms = ? WHERE alert = 1 AND acked_ms IS NULL', nowMs).changes;
  }
  let n = 0;
  for (const id of ids) n += db.run('UPDATE events SET acked_ms = ? WHERE id = ? AND alert = 1 AND acked_ms IS NULL', nowMs, Number(id)).changes;
  return n;
}

const unackedCount = (db) => db.get('SELECT COUNT(*) AS n FROM events WHERE alert = 1 AND acked_ms IS NULL').n;

module.exports = { log, list, ack, unackedCount, ALERT_TYPES };
