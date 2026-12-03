'use strict';
// Entry point. Environment:
//   PORT (8300), HOST (0.0.0.0), DATA_DIR (./data)
//   ADMIN_TOKEN    optional static API token (MCP, tests)
//   ADMIN_PASSWORD optional: completes first-run setup with this password
//   TIMEZONE       optional IANA zone for first-run setup
//   TRUST_PROXY=1  behind an HTTPS reverse proxy (X-Forwarded-For / -Proto)

const path = require('path');
const { open } = require('./lib/db');
const { createApp } = require('./app');
const auth = require('./lib/auth');
const { isValidTz } = require('./lib/tz');

const PORT = Number(process.env.PORT || 8300);
const HOST = process.env.HOST || '0.0.0.0';
const DATA_DIR = process.env.DATA_DIR || path.join(__dirname, '..', 'data');

const db = open(path.join(DATA_DIR, 'pc-parent-control.sqlite'));

if (process.env.ADMIN_PASSWORD && !db.cfg('password_hash')) {
  db.setCfg('password_hash', auth.hashPassword(process.env.ADMIN_PASSWORD));
  const tz = process.env.TIMEZONE;
  if (tz && isValidTz(tz)) db.setCfg('timezone', tz);
  console.log('first-run setup completed from ADMIN_PASSWORD');
}

const server = createApp({
  db,
  adminToken: process.env.ADMIN_TOKEN || null,
  trustProxy: process.env.TRUST_PROXY === '1',
});

server.listen(PORT, HOST, () => console.log(`PC Parent Control server on ${HOST}:${PORT}`));

for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => server.close(() => process.exit(0)));
