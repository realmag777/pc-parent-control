'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const { decide, normalizePolicy } = require('../src/lib/policy');
const totp = require('../src/lib/totp');
const tz = require('../src/lib/tz');
const model = require('../src/lib/model');

test('shared decision vectors (same file as the Rust agent)', () => {
  const file = path.join(__dirname, '..', '..', 'shared', 'decision-vectors.json');
  const cases = JSON.parse(fs.readFileSync(file, 'utf8'));
  assert.ok(cases.length >= 10);
  for (const c of cases) {
    const got = decide(c.policy, c.state, c.now, c.now.utc_ms, c.server_silent_sec ?? null);
    assert.deepStrictEqual(got, c.expect, c.name);
  }
});

test('TOTP matches RFC 6238 SHA1 vectors', () => {
  const key = Buffer.from('12345678901234567890');
  for (const [t, want] of [[59, '94287082'], [1111111109, '07081804'], [1111111111, '14050471'], [1234567890, '89005924'], [2000000000, '69279037']]) {
    assert.strictEqual(totp.hotp(key, totp.stepAt(t), 8), want);
  }
  assert.strictEqual(totp.base32Encode(key), 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ');
  const s = totp.newSecret();
  const now = 1796900000;
  assert.strictEqual(totp.matchStep(s, totp.codeAt(s, now), now), totp.stepAt(now));
  assert.strictEqual(totp.matchStep(s, totp.codeAt(s, now + 60), now), null);
});

test('time zone: Madrid offsets and DST change', () => {
  const winter = Date.UTC(2026, 11, 7, 12, 0);
  const l = tz.localAt(winter, 'Europe/Madrid');
  assert.deepStrictEqual([l.date, l.weekday, l.hhmm, l.offsetMin], ['2026-12-07', 0, '13:00', 60]);
  const info = tz.tzInfo(winter, 'Europe/Madrid');
  assert.strictEqual(info.offset_min, 60);
  assert.strictEqual(info.next_change_ms, Date.UTC(2027, 2, 28, 1, 0)); // last Sunday of March, 01:00 UTC
  assert.strictEqual(info.next_offset_min, 120);
  assert.strictEqual(tz.tzInfo(winter, 'UTC').next_change_ms, null);
});

test('secrets fingerprint matches the Rust formula', () => {
  const s = { totp_secret: 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ', code_hash: 'abc', code_salt: 'salt1' };
  const want = crypto.createHash('sha256').update('GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ|abc|salt1').digest('hex').slice(0, 16);
  assert.strictEqual(model.secretsFingerprint(s), want);
  assert.strictEqual(model.secretsFingerprint({}), '');
  // Same pinned value in agent/src/core/unlock.rs (fingerprint_vector_shared_with_server).
  assert.strictEqual(want, 'f0969910a01088f8');
});

test('policy validation', () => {
  const ok = normalizePolicy({ days: Array(7).fill({ windows: [[960, 1200], [600, 700]], limit_min: 90 }) });
  assert.deepStrictEqual(ok.days[0].windows, [[600, 700], [960, 1200]]);
  assert.throws(() => normalizePolicy({ days: [] }), /days_must_have_7/);
  assert.throws(() => normalizePolicy({ days: Array(7).fill({ windows: [[100, 50]] }) }), /bad_window/);
  assert.throws(() => normalizePolicy({ days: Array(7).fill({ windows: [[0, 600], [500, 700]] }) }), /overlapping/);
});
