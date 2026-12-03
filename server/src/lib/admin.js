'use strict';
// Admin API (JSON) for the panel and the MCP server. All routes require either the
// panel session cookie or `Authorization: Bearer <api token>`.

const crypto = require('crypto');
const model = require('./model');
const events = require('./events');
const auth = require('./auth');
const totp = require('./totp');
const { normalizePolicy } = require('./policy');
const { isValidTz } = require('./tz');

class HttpError extends Error {
  constructor(status, code) { super(code); this.status = status; }
}
const bad = (code) => new HttpError(422, code);
const notFound = (code = 'not_found') => new HttpError(404, code);

function getChild(db, id) {
  const r = model.childRow(db, Number(id));
  if (!r) throw notFound('unknown_child');
  return model.parseChild(r);
}

function intIn(v, lo, hi, code) {
  const n = Number(v);
  if (!Number.isInteger(n) || n < lo || n > hi) throw bad(code);
  return n;
}

function normalizeEnforcement(e, current) {
  const out = { ...current };
  if (e.sites !== undefined) {
    if (!Array.isArray(e.sites) || e.sites.length > 500) throw bad('sites_must_be_list');
    out.sites = e.sites.map((s) => String(s).trim().toLowerCase()).filter(Boolean).slice(0, 500);
  }
  if (e.apps !== undefined) {
    if (!Array.isArray(e.apps) || e.apps.length > 200) throw bad('apps_must_be_list');
    out.apps = e.apps.map((s) => String(s).trim().toLowerCase()).filter((s) => /^[\w .()+-]+\.exe$/.test(s));
  }
  if (e.internet_off !== undefined) out.internet_off = !!e.internet_off;
  return out;
}

// --- route table ---------------------------------------------------------------
// Each handler: ({ db, body, params, query, nowMs }) -> JSON

const routes = [
  ['GET', /^status$/, ({ db, nowMs }) => model.allStatus(db, nowMs)],

  ['POST', /^children$/, ({ db, body }) => {
    const name = String(body.name || '').trim();
    if (!name) throw bad('name_required');
    return { id: model.createChild(db, name) };
  }],

  ['PATCH', /^children\/(\d+)$/, ({ db, body, params }) => {
    const c = getChild(db, params[0]);
    if (body.name !== undefined) {
      const name = String(body.name).trim();
      if (!name) throw bad('name_required');
      db.run('UPDATE children SET name = ? WHERE id = ?', name.slice(0, 60), c.id);
    }
    if (body.policy !== undefined) {
      let p;
      try { p = normalizePolicy(body.policy); } catch (e) { throw bad(e.message); }
      db.run('UPDATE children SET policy_json = ? WHERE id = ?', JSON.stringify(p), c.id);
      events.log(db, 'policy_changed', { childId: c.id });
    }
    if (body.enforcement !== undefined) {
      const e = normalizeEnforcement(body.enforcement || {}, c.enforcement);
      db.run('UPDATE children SET enforcement_json = ? WHERE id = ?', JSON.stringify(e), c.id);
      events.log(db, 'controls_changed', { childId: c.id, details: { sites: e.sites.length, apps: e.apps.length, internet_off: e.internet_off } });
    }
    if (body.message !== undefined) {
      const m = body.message == null ? null : String(body.message).slice(0, 200);
      db.run('UPDATE children SET message = ? WHERE id = ?', m || null, c.id);
    }
    return model.childStatus(db, getChild(db, c.id));
  }],

  ['DELETE', /^children\/(\d+)$/, ({ db, params }) => {
    const c = getChild(db, params[0]);
    if (db.get('SELECT COUNT(*) AS n FROM devices WHERE child_id = ?', c.id).n) throw new HttpError(409, 'child_has_devices');
    db.run('DELETE FROM children WHERE id = ?', c.id);
    db.run('DELETE FROM child_daily WHERE child_id = ?', c.id);
    events.log(db, 'child_removed', { details: { name: c.name } });
    return { ok: true };
  }],

  ['POST', /^children\/(\d+)\/lock$/, ({ db, body, params, nowMs }) => {
    const c = getChild(db, params[0]);
    const on = body.on !== false;
    db.run('UPDATE children SET manual_lock = ?, grant_until_ms = CASE WHEN ? THEN NULL ELSE grant_until_ms END WHERE id = ?', on ? 1 : 0, on ? 1 : 0, c.id);
    events.log(db, on ? 'manual_lock_set' : 'manual_lock_cleared', { childId: c.id });
    return model.childStatus(db, getChild(db, c.id), nowMs);
  }],

  ['POST', /^children\/(\d+)\/unlock$/, ({ db, body, params, nowMs }) => {
    const c = getChild(db, params[0]);
    const minutes = intIn(body.minutes ?? 60, 1, 1440, 'minutes_1_to_1440');
    const until = Math.max(c.grant_until_ms || 0, nowMs + minutes * 60000);
    db.run('UPDATE children SET grant_until_ms = ? WHERE id = ?', until, c.id);
    events.log(db, 'timed_unlock', { childId: c.id, details: { minutes, until_ms: until } });
    return model.childStatus(db, getChild(db, c.id), nowMs);
  }],

  ['POST', /^children\/(\d+)\/extra$/, ({ db, body, params, nowMs }) => {
    const c = getChild(db, params[0]);
    const minutes = intIn(body.minutes, -1440, 1440, 'minutes_out_of_range');
    const date = model.localAt(nowMs, model.timezone(db)).date;
    db.run(
      `INSERT INTO child_daily (child_id, date, extra_min) VALUES (?, ?, MAX(0, ?))
       ON CONFLICT(child_id, date) DO UPDATE SET extra_min = MAX(0, extra_min + excluded.extra_min)`,
      c.id, date, minutes,
    );
    events.log(db, 'extra_time', { childId: c.id, details: { minutes } });
    return model.childStatus(db, getChild(db, c.id), nowMs);
  }],

  ['POST', /^children\/(\d+)\/clear$/, ({ db, params, nowMs }) => {
    const c = getChild(db, params[0]);
    const date = model.localAt(nowMs, model.timezone(db)).date;
    db.run('UPDATE children SET manual_lock = 0, grant_until_ms = NULL WHERE id = ?', c.id);
    db.run('DELETE FROM child_daily WHERE child_id = ? AND date = ?', c.id, date);
    events.log(db, 'back_to_schedule', { childId: c.id });
    return model.childStatus(db, getChild(db, c.id), nowMs);
  }],

  ['POST', /^pairing$/, ({ db, body, nowMs }) => {
    try {
      return model.createPairingCode(db, {
        childId: body.child_id != null ? Number(body.child_id) : null,
        deviceName: body.device_name,
        deviceId: body.device_id != null ? Number(body.device_id) : null,
      }, nowMs);
    } catch (e) { throw bad(e.message); }
  }],

  ['DELETE', /^pairing$/, ({ db }) => { db.setCfg('pairing', null); return { ok: true }; }],

  ['PATCH', /^devices\/(\d+)$/, ({ db, body, params }) => {
    const d = db.get('SELECT * FROM devices WHERE id = ?', Number(params[0]));
    if (!d) throw notFound('unknown_device');
    const name = String(body.name || '').trim();
    if (!name) throw bad('name_required');
    db.run('UPDATE devices SET name = ? WHERE id = ?', name.slice(0, 60), d.id);
    return { ok: true };
  }],

  ['DELETE', /^devices\/(\d+)$/, ({ db, params }) => {
    const d = db.get('SELECT * FROM devices WHERE id = ?', Number(params[0]));
    if (!d) throw notFound('unknown_device');
    db.run('DELETE FROM devices WHERE id = ?', d.id);
    db.run('DELETE FROM device_usage WHERE device_id = ?', d.id);
    db.run('DELETE FROM applied_grants WHERE device_id = ?', d.id);
    events.log(db, 'device_unpaired', { childId: d.child_id, details: { name: d.name } });
    return { ok: true };
  }],

  ['GET', /^events$/, ({ db, query, nowMs }) => {
    const days = Math.min(Math.max(Number(query.days) || 3, 1), 30);
    return {
      events: events.list(db, {
        sinceMs: nowMs - days * 86400000,
        childId: query.child_id ? Number(query.child_id) : null,
        alertsOnly: query.alerts === '1' || query.alerts === 'true',
      }),
    };
  }],

  ['POST', /^alerts\/ack$/, ({ db, body }) => ({ acked: events.ack(db, Array.isArray(body.ids) ? body.ids : null) })],

  ['GET', /^settings$/, ({ db }) => ({
    timezone: model.timezone(db),
    has_emergency_code: !!db.cfg('code_hash'),
    totp_uri: totp.otpauthUri(model.ensureTotp(db)),
    totp_secret: model.ensureTotp(db),
  })],

  ['PATCH', /^settings$/, ({ db, body }) => {
    if (body.timezone !== undefined) {
      if (!isValidTz(body.timezone)) throw bad('unknown_timezone');
      db.setCfg('timezone', body.timezone);
    }
    return { ok: true, timezone: model.timezone(db) };
  }],

  ['POST', /^emergency_code$/, ({ db, body }) => {
    try { model.setEmergencyCode(db, body.code); } catch (e) { throw bad(e.message); }
    events.log(db, 'emergency_code_changed');
    return { ok: true };
  }],

  ['POST', /^totp\/regenerate$/, ({ db }) => {
    db.setCfg('totp_secret', totp.newSecret());
    events.log(db, 'totp_regenerated');
    const s = db.cfg('totp_secret');
    return { totp_secret: s, totp_uri: totp.otpauthUri(s) };
  }],

  // Current code, so the parent's agent can say it aloud ("tell me the unlock code").
  ['GET', /^totp\/code$/, ({ db, nowMs }) => {
    const s = model.ensureTotp(db);
    const sec = Math.floor(nowMs / 1000);
    return { code: totp.codeAt(s, sec), seconds_left: totp.PERIOD - (sec % totp.PERIOD) };
  }],

  ['POST', /^password$/, ({ db, body }) => {
    if (!auth.checkPassword(body.current, db.cfg('password_hash'))) throw new HttpError(403, 'wrong_current_password');
    if (typeof body.new !== 'string' || body.new.length < 8) throw bad('password_min_8');
    db.setCfg('password_hash', auth.hashPassword(body.new));
    db.setCfg('session_gen', Number(db.cfg('session_gen', '0')) + 1);
    events.log(db, 'admin_password_changed');
    return { ok: true, relogin: true };
  }],

  // New API token for MCP; shown once, stored hashed.
  ['POST', /^api_token$/, ({ db }) => {
    const token = crypto.randomBytes(24).toString('base64url');
    db.setCfg('api_token_hash', auth.sha256hex(token));
    events.log(db, 'api_token_created');
    return { token };
  }],
];

function dispatch(method, path, ctx) {
  for (const [m, re, fn] of routes) {
    if (m !== method) continue;
    const match = path.match(re);
    if (match) return fn({ ...ctx, params: match.slice(1) });
  }
  throw notFound();
}

module.exports = { dispatch, HttpError };
