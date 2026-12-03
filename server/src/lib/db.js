'use strict';
// SQLite storage on node:sqlite (Node 24, no npm dependencies).

const { DatabaseSync } = require('node:sqlite');
const fs = require('fs');
const path = require('path');

const SCHEMA = [
  // v1
  `CREATE TABLE config (key TEXT PRIMARY KEY, value TEXT NOT NULL);
   CREATE TABLE children (
     id INTEGER PRIMARY KEY AUTOINCREMENT,
     name TEXT NOT NULL,
     policy_json TEXT NOT NULL,
     enforcement_json TEXT NOT NULL DEFAULT '{}',
     message TEXT,
     manual_lock INTEGER NOT NULL DEFAULT 0,
     grant_until_ms INTEGER,
     created_ms INTEGER NOT NULL
   );
   CREATE TABLE child_daily (
     child_id INTEGER NOT NULL, date TEXT NOT NULL, extra_min INTEGER NOT NULL DEFAULT 0,
     PRIMARY KEY (child_id, date)
   );
   CREATE TABLE devices (
     id INTEGER PRIMARY KEY AUTOINCREMENT,
     child_id INTEGER NOT NULL,
     name TEXT NOT NULL,
     signing_key TEXT NOT NULL UNIQUE,
     paired_ms INTEGER NOT NULL,
     last_seen_ms INTEGER,
     session_active INTEGER,
     locked INTEGER,
     lock_reason TEXT,
     client_version TEXT,
     child_admin INTEGER,
     instance_id TEXT NOT NULL DEFAULT '',
     awake_ms INTEGER NOT NULL DEFAULT -1,
     goodbye TEXT NOT NULL DEFAULT '',
     failed_attempts INTEGER NOT NULL DEFAULT 0
   );
   CREATE TABLE device_usage (
     device_id INTEGER NOT NULL, date TEXT NOT NULL, seconds INTEGER NOT NULL,
     PRIMARY KEY (device_id, date)
   );
   CREATE TABLE applied_grants (
     device_id INTEGER NOT NULL, grant_id TEXT NOT NULL, PRIMARY KEY (device_id, grant_id)
   );
   CREATE TABLE events (
     id INTEGER PRIMARY KEY AUTOINCREMENT,
     ts_ms INTEGER NOT NULL,
     type TEXT NOT NULL,
     child_id INTEGER,
     device_id INTEGER,
     details_json TEXT NOT NULL DEFAULT '{}',
     alert INTEGER NOT NULL DEFAULT 0,
     acked_ms INTEGER,
     ext_id TEXT UNIQUE
   );
   CREATE INDEX events_ts ON events(ts_ms);
   CREATE TABLE nonces (nonce TEXT PRIMARY KEY, ts_ms INTEGER NOT NULL);`,
];

function open(file) {
  if (file !== ':memory:') fs.mkdirSync(path.dirname(file), { recursive: true });
  const db = new DatabaseSync(file);
  db.exec('PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;');
  db.exec('CREATE TABLE IF NOT EXISTS schema_version (v INTEGER NOT NULL)');
  const row = db.prepare('SELECT v FROM schema_version').get();
  let v = row ? row.v : 0;
  if (!row) db.prepare('INSERT INTO schema_version (v) VALUES (0)').run();
  for (; v < SCHEMA.length; v++) {
    db.exec('BEGIN');
    try {
      db.exec(SCHEMA[v]);
      db.prepare('UPDATE schema_version SET v = ?').run(v + 1);
      db.exec('COMMIT');
    } catch (e) {
      db.exec('ROLLBACK');
      throw e;
    }
  }
  return wrap(db);
}

function wrap(db) {
  const api = {
    raw: db,
    get: (sql, ...a) => db.prepare(sql).get(...a),
    all: (sql, ...a) => db.prepare(sql).all(...a),
    run: (sql, ...a) => db.prepare(sql).run(...a),
    tx(fn) {
      db.exec('BEGIN IMMEDIATE');
      try { const r = fn(); db.exec('COMMIT'); return r; } catch (e) { db.exec('ROLLBACK'); throw e; }
    },
    cfg(key, dflt = null) {
      const r = db.prepare('SELECT value FROM config WHERE key = ?').get(key);
      return r ? r.value : dflt;
    },
    setCfg(key, value) {
      if (value === null || value === undefined) db.prepare('DELETE FROM config WHERE key = ?').run(key);
      else db.prepare('INSERT INTO config (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value').run(key, String(value));
    },
  };
  return api;
}

module.exports = { open };
