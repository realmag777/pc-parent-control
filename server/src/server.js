'use strict';
/*
 * Parental-control control server ("the parent's pult").
 *
 * Two audiences:
 *   - The agent on the child's PC polls GET /directive (Bearer = device token)
 *     and POSTs /heartbeat. It never receives commands it didn't ask for.
 *   - The parent (directly, or via the MCP server) calls the control endpoints
 *     with the admin token to lock / unlock / set schedule / rotate secrets.
 *
 * Zero external dependencies on purpose: pure Node http so the Docker image is
 * tiny and never fails to build. State is a JSON file under ./data.
 */

const http = require('http');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const PORT = parseInt(process.env.PORT || '8300', 10);
const ADMIN_TOKEN = process.env.ADMIN_TOKEN || 'admin-token';
const DATA_DIR = process.env.DATA_DIR || path.join(__dirname, '..', 'data');
const STATE_FILE = path.join(DATA_DIR, 'state.json');

function sha256(s) {
  return crypto.createHash('sha256').update(String(s)).digest('hex');
}

function nowUnix() {
  return Math.floor(Date.now() / 1000);
}

// --- state -----------------------------------------------------------------

function defaultDevice(token) {
  return {
    token: token || 'test-token',
    mode: 'scheduled', // scheduled | force_lock | force_unlock
    unlock_until: null,
    message: null,
    config_version: 1,
    schedule: allowAll(),
    blocklist: { sites: [], apps: [] },
    password_hash: sha256('admin'),
    emergency_code_hash: sha256('000000'),
    poll_interval_secs: 30,
    last_heartbeat: null,
  };
}

function allowAll() {
  const full = [{ start_min: 0, end_min: 1440 }];
  return { days: [full, full, full, full, full, full, full] };
}

let state = { devices: {} };

function loadState() {
  try {
    state = JSON.parse(fs.readFileSync(STATE_FILE, 'utf8'));
  } catch (_) {
    state = { devices: {} };
  }
  // Seed a demo device so the local Docker test works out of the box.
  if (!state.devices['child-pc-1']) {
    state.devices['child-pc-1'] = defaultDevice('test-token');
    saveState();
  }
}

function saveState() {
  try {
    fs.mkdirSync(DATA_DIR, { recursive: true });
    fs.writeFileSync(STATE_FILE, JSON.stringify(state, null, 2));
  } catch (e) {
    console.error('saveState failed:', e.message);
  }
}

function getDevice(id) {
  return state.devices[id];
}

// --- http helpers ----------------------------------------------------------

function send(res, code, obj) {
  const body = JSON.stringify(obj);
  res.writeHead(code, { 'Content-Type': 'application/json' });
  res.end(body);
}

function readBody(req) {
  return new Promise((resolve) => {
    let data = '';
    req.on('data', (c) => (data += c));
    req.on('end', () => {
      if (!data) return resolve({});
      try {
        resolve(JSON.parse(data));
      } catch (_) {
        resolve({});
      }
    });
  });
}

function bearer(req) {
  const h = req.headers['authorization'] || '';
  const m = h.match(/^Bearer\s+(.+)$/i);
  return m ? m[1] : null;
}

function directiveFor(dev) {
  return {
    mode: dev.mode,
    unlock_until: dev.unlock_until,
    message: dev.message,
    config_version: dev.config_version,
    schedule: dev.schedule,
    blocklist: dev.blocklist || { sites: [], apps: [] },
    password_hash: dev.password_hash,
    emergency_code_hash: dev.emergency_code_hash,
    poll_interval_secs: dev.poll_interval_secs,
  };
}

function publicStatus(id, dev) {
  return {
    device_id: id,
    mode: dev.mode,
    unlock_until: dev.unlock_until,
    unlock_remaining_secs: dev.unlock_until ? Math.max(0, dev.unlock_until - nowUnix()) : 0,
    message: dev.message,
    config_version: dev.config_version,
    poll_interval_secs: dev.poll_interval_secs,
    blocklist: dev.blocklist || { sites: [], apps: [] },
    last_heartbeat: dev.last_heartbeat,
  };
}

// --- routing ---------------------------------------------------------------

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, `http://localhost:${PORT}`);
  const parts = url.pathname.split('/').filter(Boolean); // e.g. api v1 device <id> <action>

  // Health check.
  if (req.method === 'GET' && url.pathname === '/health') {
    return send(res, 200, { ok: true, devices: Object.keys(state.devices) });
  }

  // /api/v1/device/:id/:action
  if (parts.length === 5 && parts[0] === 'api' && parts[1] === 'v1' && parts[2] === 'device') {
    const id = parts[3];
    const action = parts[4];
    const dev = getDevice(id);

    // Agent-facing endpoints (device token).
    if (action === 'directive' && req.method === 'GET') {
      if (!dev) return send(res, 404, { error: 'unknown device' });
      if (bearer(req) !== dev.token) return send(res, 401, { error: 'bad device token' });
      // Expire a lapsed timed unlock.
      if (dev.unlock_until && dev.unlock_until <= nowUnix()) {
        dev.unlock_until = null;
        saveState();
      }
      return send(res, 200, directiveFor(dev));
    }

    if (action === 'heartbeat' && req.method === 'POST') {
      if (!dev) return send(res, 404, { error: 'unknown device' });
      if (bearer(req) !== dev.token) return send(res, 401, { error: 'bad device token' });
      const body = await readBody(req);
      dev.last_heartbeat = { ...body, ts: nowUnix() };
      saveState();
      return send(res, 200, { ok: true });
    }

    // Parent/MCP control endpoints (admin token).
    if (bearer(req) !== ADMIN_TOKEN) {
      return send(res, 401, { error: 'bad admin token' });
    }
    if (!dev && action !== 'register') {
      return send(res, 404, { error: 'unknown device' });
    }
    const body = req.method === 'POST' ? await readBody(req) : {};

    switch (action) {
      case 'status':
        return send(res, 200, publicStatus(id, dev));
      case 'unlock': {
        const hours = Number(body.hours || 1);
        dev.unlock_until = nowUnix() + Math.round(hours * 3600);
        dev.mode = 'scheduled'; // timed unlock overlays the schedule
        saveState();
        return send(res, 200, publicStatus(id, dev));
      }
      case 'lock':
        dev.mode = 'force_lock';
        dev.unlock_until = null;
        saveState();
        return send(res, 200, publicStatus(id, dev));
      case 'clear': // back to schedule
        dev.mode = 'scheduled';
        dev.unlock_until = null;
        saveState();
        return send(res, 200, publicStatus(id, dev));
      case 'schedule':
        if (body.schedule) dev.schedule = body.schedule;
        dev.config_version += 1;
        saveState();
        return send(res, 200, publicStatus(id, dev));
      case 'message':
        dev.message = body.message || null;
        saveState();
        return send(res, 200, publicStatus(id, dev));
      case 'blocklist':
        dev.blocklist = {
          sites: Array.isArray(body.sites) ? body.sites : (dev.blocklist?.sites || []),
          apps: Array.isArray(body.apps) ? body.apps : (dev.blocklist?.apps || []),
        };
        dev.config_version += 1;
        saveState();
        return send(res, 200, { ok: true, config_version: dev.config_version, blocklist: dev.blocklist });
      case 'password':
        dev.password_hash = sha256(body.password || '');
        dev.config_version += 1;
        saveState();
        return send(res, 200, { ok: true, config_version: dev.config_version });
      case 'emergency-code':
        dev.emergency_code_hash = sha256(body.code || '');
        dev.config_version += 1;
        saveState();
        return send(res, 200, { ok: true, config_version: dev.config_version });
      case 'register': {
        const token = body.token || crypto.randomBytes(12).toString('hex');
        state.devices[id] = defaultDevice(token);
        saveState();
        return send(res, 200, { ok: true, device_id: id, token });
      }
      default:
        return send(res, 404, { error: 'unknown action' });
    }
  }

  send(res, 404, { error: 'not found' });
});

loadState();
server.listen(PORT, () => {
  console.log(`parental-control server listening on :${PORT}`);
  console.log(`seeded devices: ${Object.keys(state.devices).join(', ')}`);
});
