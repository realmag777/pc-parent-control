'use strict';
// HTTP layer: device API (/v1), first-run setup, login, admin API, panel files.

const http = require('http');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const auth = require('./lib/auth');
const model = require('./lib/model');
const events = require('./lib/events');
const heartbeat = require('./lib/heartbeat');
const admin = require('./lib/admin');
const { isValidTz } = require('./lib/tz');

const BODY_LIMIT = 256 * 1024;
const COOKIE = 'pc_session';
const PANEL_DIR = path.join(__dirname, '..', 'panel');

function readBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    req.on('data', (c) => {
      size += c.length;
      if (size > BODY_LIMIT) { reject(new Error('too_large')); req.destroy(); return; }
      chunks.push(c);
    });
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

function sendJson(res, status, obj, extraHeaders = {}) {
  const body = Buffer.from(JSON.stringify(obj));
  res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8', 'Content-Length': body.length, 'Cache-Control': 'no-store', ...extraHeaders });
  res.end(body);
  return body;
}

function parseJson(buf) {
  if (!buf.length) return {};
  try { const v = JSON.parse(buf.toString('utf8')); return v && typeof v === 'object' ? v : null; } catch { return null; }
}

function cookies(req) {
  const out = {};
  for (const part of String(req.headers.cookie || '').split(';')) {
    const i = part.indexOf('=');
    if (i > 0) out[part.slice(0, i).trim()] = decodeURIComponent(part.slice(i + 1).trim());
  }
  return out;
}

const remoteOf = (req) => req.socket.remoteAddress || '';

function createApp({ db, adminToken = null, now = () => Date.now(), trustProxy = false }) {
  db.now = now; // journal timestamps follow the app clock (tests move it)
  if (!db.cfg('session_secret')) db.setCfg('session_secret', crypto.randomBytes(32).toString('base64url'));
  model.ensureTotp(db);
  const loginFails = new Map(); // ip -> { n, until }

  const isSetUp = () => !!db.cfg('password_hash');
  const sessionGen = () => Number(db.cfg('session_gen', '0'));
  const secure = (req) => trustProxy && req.headers['x-forwarded-proto'] === 'https';
  const clientIp = (req) => (trustProxy && req.headers['x-forwarded-for'] ? String(req.headers['x-forwarded-for']).split(',')[0].trim() : remoteOf(req));

  function isAdmin(req, nowMs) {
    const h = String(req.headers.authorization || '');
    const m = h.match(/^Bearer\s+(.+)$/i);
    if (m) {
      const tok = m[1].trim();
      if (adminToken && tok.length === adminToken.length && crypto.timingSafeEqual(Buffer.from(tok), Buffer.from(adminToken))) return true;
      const stored = db.cfg('api_token_hash');
      if (stored && crypto.timingSafeEqual(Buffer.from(auth.sha256hex(tok)), Buffer.from(stored))) return true;
      return false;
    }
    return auth.checkSession(db.cfg('session_secret'), sessionGen(), cookies(req)[COOKIE], nowMs);
  }

  function sessionCookie(req, nowMs) {
    const tok = auth.makeSession(db.cfg('session_secret'), sessionGen(), nowMs);
    return `${COOKIE}=${tok}; Path=/; HttpOnly; SameSite=Strict; Max-Age=86400${secure(req) ? '; Secure' : ''}`;
  }

  async function handleV1(req, res, route, nowMs) {
    const body = await readBody(req);
    const timeHeader = { 'X-Server-Time': String(nowMs) };
    if (route === '/v1/pair') {
      const j = parseJson(body);
      if (!j) return sendJson(res, 422, { detail: 'bad_json' }, timeHeader);
      const r = model.redeemPairingCode(db, j.code, clientIp(req), nowMs);
      return sendJson(res, r.status, r.body, timeHeader);
    }
    const v = auth.verifyDevice(db, req, route, body, nowMs);
    if (v.error) return sendJson(res, 401, { detail: v.error }, timeHeader);
    const j = parseJson(body);
    let status = 200;
    let out;
    if (!j) { status = 422; out = { detail: 'bad_json' }; } else if (route === '/v1/heartbeat') {
      out = heartbeat.handle(db, v.device, j, nowMs);
    } else if (route === '/v1/goodbye') {
      out = heartbeat.goodbye(db, v.device, j, nowMs);
    } else { status = 404; out = { detail: 'not_found' }; }
    const buf = Buffer.from(JSON.stringify(out));
    res.writeHead(status, {
      'Content-Type': 'application/json; charset=utf-8',
      'Content-Length': buf.length,
      'X-Signature': auth.signResponse(v.device, v.nonce, buf),
      ...timeHeader,
    });
    res.end(buf);
  }

  function login(req, res, j, nowMs) {
    const ip = clientIp(req);
    const f = loginFails.get(ip) || { n: 0, until: 0 };
    if (f.until > nowMs) return sendJson(res, 429, { detail: 'locked', wait_sec: Math.ceil((f.until - nowMs) / 1000) });
    if (!auth.checkPassword(String(j.password || ''), db.cfg('password_hash'))) {
      f.n += 1;
      if (f.n % 5 === 0) {
        const sec = [60, 300, 900][Math.min(f.n / 5, 3) - 1];
        f.until = nowMs + sec * 1000;
        events.log(db, 'admin_login_locked', { details: { ip, seconds: sec } });
      } else {
        events.log(db, 'admin_login_failed', { details: { ip } });
      }
      loginFails.set(ip, f);
      return sendJson(res, 401, { detail: 'wrong_password' });
    }
    loginFails.delete(ip);
    events.log(db, 'admin_login', { details: { ip } });
    return sendJson(res, 200, { ok: true }, { 'Set-Cookie': sessionCookie(req, nowMs) });
  }

  function setup(req, res, j, nowMs) {
    if (isSetUp()) return sendJson(res, 409, { detail: 'already_configured' });
    if (typeof j.password !== 'string' || j.password.length < 8) return sendJson(res, 422, { detail: 'password_min_8' });
    const tz = j.timezone || 'UTC';
    if (!isValidTz(tz)) return sendJson(res, 422, { detail: 'unknown_timezone' });
    db.setCfg('password_hash', auth.hashPassword(j.password));
    db.setCfg('timezone', tz);
    if (j.child_name) model.createChild(db, String(j.child_name).trim() || 'Child', nowMs);
    if (j.emergency_code) {
      try { model.setEmergencyCode(db, j.emergency_code); } catch (e) { return sendJson(res, 422, { detail: e.message }); }
    }
    events.log(db, 'setup_completed');
    return sendJson(res, 200, { ok: true }, { 'Set-Cookie': sessionCookie(req, nowMs) });
  }

  function serveFile(res, file) {
    const types = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon' };
    const full = path.join(PANEL_DIR, file);
    if (!full.startsWith(PANEL_DIR) || !fs.existsSync(full) || fs.statSync(full).isDirectory()) return false;
    const buf = fs.readFileSync(full);
    res.writeHead(200, { 'Content-Type': types[path.extname(full)] || 'application/octet-stream', 'Content-Length': buf.length, 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff', 'X-Frame-Options': 'DENY' });
    res.end(buf);
    return true;
  }

  async function route(req, res) {
    const nowMs = now();
    const url = new URL(req.url, 'http://localhost');
    const p = url.pathname;
    try {
      if (p === '/health' && req.method === 'GET') return sendJson(res, 200, { ok: true, setup: isSetUp() });
      if (p.startsWith('/v1/') && req.method === 'POST') return await handleV1(req, res, p, nowMs);

      if (p === '/api/setup' && req.method === 'POST') {
        const j = parseJson(await readBody(req));
        return j ? setup(req, res, j, nowMs) : sendJson(res, 422, { detail: 'bad_json' });
      }
      if (p === '/api/login' && req.method === 'POST') {
        const j = parseJson(await readBody(req));
        return j ? login(req, res, j, nowMs) : sendJson(res, 422, { detail: 'bad_json' });
      }
      if (p === '/api/logout' && req.method === 'POST') {
        if (isAdmin(req, nowMs)) db.setCfg('session_gen', sessionGen() + 1);
        return sendJson(res, 200, { ok: true }, { 'Set-Cookie': `${COOKIE}=; Path=/; Max-Age=0` });
      }
      if (p.startsWith('/admin/api/')) {
        if (!isAdmin(req, nowMs)) return sendJson(res, 401, { detail: 'login_required' });
        // CSRF: cookie-authenticated writes must come from our own page.
        if (req.method !== 'GET' && !req.headers.authorization && req.headers['x-requested-with'] !== 'panel') {
          return sendJson(res, 403, { detail: 'csrf' });
        }
        const raw = req.method === 'GET' ? Buffer.alloc(0) : await readBody(req);
        const body = parseJson(raw);
        if (body === null) return sendJson(res, 422, { detail: 'bad_json' });
        const query = Object.fromEntries(url.searchParams);
        const out = admin.dispatch(req.method, p.slice('/admin/api/'.length), { db, body, query, nowMs });
        return sendJson(res, 200, out);
      }
      if (req.method === 'GET') {
        if (p === '/') { res.writeHead(302, { Location: isSetUp() ? '/admin' : '/setup' }); return res.end(); }
        const page = { '/admin': 'admin.html', '/setup': 'setup.html', '/login': 'login.html' }[p];
        if (page && serveFile(res, page)) return undefined;
        if (p.startsWith('/static/') && serveFile(res, p.slice('/static/'.length))) return undefined;
      }
      return sendJson(res, 404, { detail: 'not_found' });
    } catch (e) {
      if (e instanceof admin.HttpError) return sendJson(res, e.status, { detail: e.message });
      if (e.message === 'too_large') return sendJson(res, 413, { detail: 'too_large' });
      console.error('request failed', req.method, p, e);
      return sendJson(res, 500, { detail: 'internal_error' });
    }
  }

  return http.createServer((req, res) => { route(req, res); });
}

module.exports = { createApp };
