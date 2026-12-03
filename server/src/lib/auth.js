'use strict';
// Device request signing (same as agent/src/core/signing.rs) and admin sessions.

const crypto = require('crypto');

const MAX_AGE_MS = 60000;
const MAX_FUTURE_MS = 5000;
const NONCE_KEEP_MS = 120000;

const sha256hex = (buf) => crypto.createHash('sha256').update(buf).digest('hex');
const hmacB64 = (key, msg) => crypto.createHmac('sha256', key).update(msg).digest('base64');
const keyBytes = (b64url) => Buffer.from(b64url, 'base64url');

function canonical(method, path, ts, nonce, body) {
  return `${method.toUpperCase()}\n${path}\n${ts}\n${nonce}\n${sha256hex(body)}`;
}

function safeEqB64(a, b) {
  const x = Buffer.from(String(a || ''), 'base64');
  const y = Buffer.from(String(b || ''), 'base64');
  return x.length === y.length && x.length > 0 && crypto.timingSafeEqual(x, y);
}

// Verify a signed device request. Returns { device } or { error }.
// Tries every device key without stopping early (hides the device count).
function verifyDevice(db, req, path, body, nowMs) {
  const ts = req.headers['x-timestamp'];
  const nonce = req.headers['x-nonce'];
  const sig = req.headers['x-signature'];
  if (!ts || !nonce || !sig) return { error: 'missing_auth_headers' };
  if (String(nonce).length > 256) return { error: 'nonce_too_long' };
  if (!/^\d{1,16}$/.test(ts)) return { error: 'malformed_auth_headers' };
  const msg = canonical('POST', path, ts, nonce, body);
  let found = null;
  for (const d of db.all('SELECT * FROM devices')) {
    if (safeEqB64(hmacB64(keyBytes(d.signing_key), msg), sig) && !found) found = d;
  }
  if (!found) return { error: 'invalid_signature' };
  const t = Number(ts);
  if (nowMs - t > MAX_AGE_MS) return { error: 'timestamp_too_old' };
  if (t - nowMs > MAX_FUTURE_MS) return { error: 'timestamp_in_future' };
  try {
    db.run('INSERT INTO nonces (nonce, ts_ms) VALUES (?, ?)', nonce, nowMs);
  } catch {
    return { error: 'duplicate_nonce' };
  }
  db.run('DELETE FROM nonces WHERE ts_ms < ?', nowMs - NONCE_KEEP_MS);
  return { device: found, nonce };
}

function signResponse(device, nonce, bodyBuf) {
  return hmacB64(keyBytes(device.signing_key), Buffer.concat([Buffer.from(nonce, 'ascii'), bodyBuf]));
}

function newKey() {
  return crypto.randomBytes(32).toString('base64url');
}

// --- admin password (argon2id) and session cookies ---------------------------

const ARGON = { parallelism: 1, tagLength: 32, memory: 65536, passes: 3 };

function hashPassword(pw) {
  const nonce = crypto.randomBytes(16);
  const tag = crypto.argon2Sync('argon2id', { message: Buffer.from(pw, 'utf8'), nonce, ...ARGON });
  return `argon2id$${nonce.toString('base64url')}$${tag.toString('base64url')}`;
}

function checkPassword(pw, stored) {
  try {
    const [alg, n, t] = String(stored).split('$');
    if (alg !== 'argon2id') return false;
    const tag = crypto.argon2Sync('argon2id', { message: Buffer.from(String(pw), 'utf8'), nonce: Buffer.from(n, 'base64url'), ...ARGON });
    const want = Buffer.from(t, 'base64url');
    return tag.length === want.length && crypto.timingSafeEqual(tag, want);
  } catch {
    return false;
  }
}

const SESSION_MS = 24 * 3600 * 1000;

function makeSession(secret, gen, nowMs) {
  const payload = Buffer.from(JSON.stringify({ gen, exp: nowMs + SESSION_MS })).toString('base64url');
  const mac = crypto.createHmac('sha256', secret).update(payload).digest('base64url');
  return `${payload}.${mac}`;
}

function checkSession(secret, gen, token, nowMs) {
  const [payload, mac] = String(token || '').split('.');
  if (!payload || !mac) return false;
  const want = crypto.createHmac('sha256', secret).update(payload).digest('base64url');
  if (want.length !== mac.length || !crypto.timingSafeEqual(Buffer.from(want), Buffer.from(mac))) return false;
  try {
    const p = JSON.parse(Buffer.from(payload, 'base64url').toString());
    return p.gen === gen && p.exp > nowMs;
  } catch {
    return false;
  }
}

module.exports = {
  canonical, verifyDevice, signResponse, newKey, sha256hex,
  hashPassword, checkPassword, makeSession, checkSession,
};
