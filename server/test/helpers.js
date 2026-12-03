'use strict';
const crypto = require('crypto');
const { open } = require('../src/lib/db');
const { createApp } = require('../src/app');
const auth = require('../src/lib/auth');

const ADMIN_TOKEN = 'test-admin-token-0123456789';

// Start an app on a random port with an in-memory DB and a controllable clock.
async function startServer({ nowMs = Date.UTC(2026, 11, 7, 15, 0, 0), timezone = 'Europe/Madrid' } = {}) {
  const db = open(':memory:');
  db.setCfg('timezone', timezone);
  const clock = { now: nowMs };
  const server = createApp({ db, adminToken: ADMIN_TOKEN, now: () => clock.now });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}`;
  return { db, clock, server, base, close: () => new Promise((r) => server.close(r)) };
}

async function adminApi(base, method, path, body) {
  const r = await fetch(`${base}/admin/api/${path}`, {
    method,
    headers: { Authorization: `Bearer ${ADMIN_TOKEN}`, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const j = await r.json();
  if (!r.ok) { const e = new Error(`${method} ${path} -> ${r.status} ${JSON.stringify(j)}`); e.status = r.status; e.body = j; throw e; }
  return j;
}

// A device that signs like the Rust agent.
function device(base, keyB64url, clock) {
  const key = Buffer.from(keyB64url, 'base64url');
  return {
    async post(path, obj, { ts = clock.now, nonce = crypto.randomBytes(16).toString('base64url'), tamper = null } = {}) {
      const body = Buffer.from(JSON.stringify(obj));
      const sig = crypto.createHmac('sha256', key).update(auth.canonical('POST', path, ts, nonce, body)).digest('base64');
      const r = await fetch(`${base}${path}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Timestamp': String(ts), 'X-Nonce': nonce, 'X-Signature': sig },
        body: tamper ? Buffer.from(tamper) : body,
      });
      const raw = Buffer.from(await r.arrayBuffer());
      const rsig = r.headers.get('x-signature');
      let signedOk = false;
      if (rsig) {
        const want = crypto.createHmac('sha256', key).update(Buffer.concat([Buffer.from(nonce), raw])).digest('base64');
        signedOk = want === rsig;
      }
      return { status: r.status, json: JSON.parse(raw.toString() || '{}'), signedOk, serverTime: r.headers.get('x-server-time'), nonce };
    },
  };
}

function hb(extra = {}) {
  return {
    session_active: true, locked: false, lock_reason: null, pc_time_utc: new Date().toISOString(),
    client_version: '0.2.0', instance_id: 'inst-1', awake_ms: 1000, awake_ms_at_start: 0,
    failed_attempts: 0, secrets_fp: '', usage: [], grants: [], events: [], child_admin: false, ...extra,
  };
}

async function pairNewDevice(srv, name = 'PC') {
  const { id } = await adminApi(srv.base, 'POST', 'children', { name: 'Kid' });
  const { code } = await adminApi(srv.base, 'POST', 'pairing', { child_id: id, device_name: name });
  const r = await fetch(`${srv.base}/v1/pair`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ code }) });
  const { signing_key } = await r.json();
  return { childId: id, key: signing_key, dev: device(srv.base, signing_key, srv.clock) };
}

module.exports = { startServer, adminApi, device, hb, pairNewDevice, ADMIN_TOKEN };
