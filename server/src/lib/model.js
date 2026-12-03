'use strict';
// Domain logic shared by the device API, the admin API and MCP.

const crypto = require('crypto');
const { decide, defaultPolicy } = require('./policy');
const { localAt, tzInfo } = require('./tz');
const totp = require('./totp');
const events = require('./events');

const ONLINE_MS = 90000;

const timezone = (db) => db.cfg('timezone', 'UTC');

function childRow(db, id) {
  return db.get('SELECT * FROM children WHERE id = ?', id);
}

function parseChild(row) {
  return {
    id: row.id,
    name: row.name,
    policy: JSON.parse(row.policy_json),
    enforcement: { sites: [], apps: [], internet_off: false, ...JSON.parse(row.enforcement_json || '{}') },
    message: row.message || null,
    manual_lock: !!row.manual_lock,
    grant_until_ms: row.grant_until_ms,
  };
}

function createChild(db, name, nowMs = Date.now()) {
  const r = db.run(
    'INSERT INTO children (name, policy_json, enforcement_json, created_ms) VALUES (?, ?, ?, ?)',
    String(name).slice(0, 60), JSON.stringify(defaultPolicy()), '{}', nowMs,
  );
  events.log(db, 'child_added', { childId: Number(r.lastInsertRowid), details: { name } });
  return Number(r.lastInsertRowid);
}

// Today's state of a child: used seconds over all its devices, extra minutes, locks.
function childState(db, child, nowMs = Date.now()) {
  const local = localAt(nowMs, timezone(db));
  const used = db.get(
    `SELECT COALESCE(SUM(u.seconds), 0) AS s FROM device_usage u
     JOIN devices d ON d.id = u.device_id WHERE d.child_id = ? AND u.date = ?`,
    child.id, local.date,
  ).s;
  const daily = db.get('SELECT extra_min FROM child_daily WHERE child_id = ? AND date = ?', child.id, local.date);
  const grant = child.grant_until_ms && child.grant_until_ms > nowMs ? child.grant_until_ms : null;
  return {
    local,
    state: {
      manual_lock: child.manual_lock,
      extra_min: daily ? daily.extra_min : 0,
      grant_until_ms: grant,
      used_sec: used,
    },
  };
}

// --- unlock secrets ----------------------------------------------------------

function secrets(db) {
  const s = { totp_secret: db.cfg('totp_secret'), code_hash: db.cfg('code_hash'), code_salt: db.cfg('code_salt') };
  return s;
}

// Must match UnlockSecrets::fingerprint in agent/src/core/unlock.rs.
function secretsFingerprint(s) {
  const str = `${s.totp_secret || ''}|${s.code_hash || ''}|${s.code_salt || ''}`;
  if (str === '||') return '';
  return crypto.createHash('sha256').update(str).digest('hex').slice(0, 16);
}

function setEmergencyCode(db, code) {
  const digits = String(code).replace(/\D/g, '');
  if (digits.length < 4 || digits.length > 12) throw new Error('code_must_be_4_to_12_digits');
  const salt = crypto.randomBytes(12).toString('hex');
  db.setCfg('code_salt', salt);
  db.setCfg('code_hash', crypto.createHash('sha256').update(salt + digits).digest('hex'));
}

function ensureTotp(db) {
  if (!db.cfg('totp_secret')) db.setCfg('totp_secret', totp.newSecret());
  return db.cfg('totp_secret');
}

// --- status for panel / MCP ----------------------------------------------------

function deviceView(d, nowMs) {
  return {
    id: d.id,
    name: d.name,
    online: d.last_seen_ms != null && nowMs - d.last_seen_ms < ONLINE_MS,
    last_seen_ms: d.last_seen_ms,
    session_active: d.session_active == null ? null : !!d.session_active,
    locked: d.locked == null ? null : !!d.locked,
    lock_reason: d.lock_reason,
    client_version: d.client_version,
    child_admin: d.child_admin == null ? null : !!d.child_admin,
  };
}

function childStatus(db, child, nowMs = Date.now()) {
  const { local, state } = childState(db, child, nowMs);
  const decision = decide(child.policy, state, local, nowMs, null);
  const devices = db.all('SELECT * FROM devices WHERE child_id = ? ORDER BY id', child.id).map((d) => deviceView(d, nowMs));
  return {
    id: child.id,
    name: child.name,
    local_time: local.hhmm,
    date: local.date,
    state,
    decision,
    policy: child.policy,
    enforcement: child.enforcement,
    message: child.message,
    devices,
  };
}

function allStatus(db, nowMs = Date.now()) {
  const children = db.all('SELECT * FROM children ORDER BY id').map((r) => childStatus(db, parseChild(r), nowMs));
  return {
    timezone: timezone(db),
    alerts_unacked: events.unackedCount(db),
    pairing: pairingInfo(db, nowMs),
    children,
  };
}

// --- pairing -------------------------------------------------------------------

const PAIR_TTL_MS = 10 * 60 * 1000;
const PAIR_ATTEMPTS = 5;

function createPairingCode(db, { childId, deviceName, deviceId }, nowMs = Date.now()) {
  if ((childId == null) === (deviceId == null)) throw new Error('give_child_id_or_device_id');
  if (childId != null) {
    if (!childRow(db, childId)) throw new Error('unknown_child');
    if (!deviceName || !String(deviceName).trim()) throw new Error('device_name_required');
  } else if (!db.get('SELECT id FROM devices WHERE id = ?', deviceId)) {
    throw new Error('unknown_device');
  }
  const code = String(crypto.randomInt(0, 1e8)).padStart(8, '0');
  db.setCfg('pairing', JSON.stringify({
    code_hash: crypto.createHash('sha256').update(code).digest('hex'),
    expires_ms: nowMs + PAIR_TTL_MS,
    attempts: 0,
    child_id: childId ?? null,
    device_name: deviceName ? String(deviceName).slice(0, 60) : null,
    device_id: deviceId ?? null,
  }));
  events.log(db, 'pairing_code_created', { childId, deviceId, details: { device_name: deviceName || null } });
  return { code: `${code.slice(0, 4)} ${code.slice(4)}`, expires_ms: nowMs + PAIR_TTL_MS };
}

function pairingInfo(db, nowMs) {
  const p = JSON.parse(db.cfg('pairing', 'null'));
  if (!p || p.expires_ms <= nowMs) return null;
  return { expires_ms: p.expires_ms, child_id: p.child_id, device_id: p.device_id, device_name: p.device_name };
}

// Returns { status, body } for POST /v1/pair.
function redeemPairingCode(db, rawCode, remote, nowMs = Date.now()) {
  if (typeof rawCode !== 'string' || rawCode.length > 32) return { status: 422, body: { detail: 'code_must_be_string' } };
  const code = rawCode.replace(/\D/g, '');
  return db.tx(() => {
    const p = JSON.parse(db.cfg('pairing', 'null'));
    if (!p || p.expires_ms <= nowMs) return { status: 404, body: { detail: 'no_active_pairing_code' } };
    const hash = crypto.createHash('sha256').update(code).digest('hex');
    if (!crypto.timingSafeEqual(Buffer.from(hash), Buffer.from(p.code_hash))) {
      p.attempts += 1;
      events.log(db, 'pairing_failed', { details: { remote, attempts: p.attempts } });
      if (p.attempts >= PAIR_ATTEMPTS) {
        db.setCfg('pairing', null);
        events.log(db, 'pairing_code_invalidated', { details: { reason: 'too_many_attempts' } });
        return { status: 401, body: { detail: 'invalid_code', attempts_left: 0 } };
      }
      db.setCfg('pairing', JSON.stringify(p));
      return { status: 401, body: { detail: 'invalid_code', attempts_left: PAIR_ATTEMPTS - p.attempts } };
    }
    const key = crypto.randomBytes(32).toString('base64url');
    let deviceId;
    let childId;
    if (p.device_id != null) {
      deviceId = p.device_id;
      childId = db.get('SELECT child_id FROM devices WHERE id = ?', deviceId).child_id;
      db.run("UPDATE devices SET signing_key = ?, paired_ms = ?, instance_id = '', awake_ms = -1, goodbye = '' WHERE id = ?", key, nowMs, deviceId);
    } else {
      childId = p.child_id;
      deviceId = Number(db.run(
        'INSERT INTO devices (child_id, name, signing_key, paired_ms) VALUES (?, ?, ?, ?)',
        childId, p.device_name, key, nowMs,
      ).lastInsertRowid);
    }
    db.setCfg('pairing', null);
    events.log(db, 'device_paired', { childId, deviceId, details: { remote } });
    return { status: 200, body: { signing_key: key } };
  });
}

module.exports = {
  timezone, childRow, parseChild, createChild, childState, childStatus, allStatus,
  secrets, secretsFingerprint, setEmergencyCode, ensureTotp,
  createPairingCode, redeemPairingCode, pairingInfo, tzInfo, localAt, ONLINE_MS,
};
