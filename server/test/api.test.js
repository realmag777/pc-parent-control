'use strict';
const test = require('node:test');
const assert = require('node:assert');
const crypto = require('crypto');
const { startServer, adminApi, device, hb, pairNewDevice } = require('./helpers');
const totp = require('../src/lib/totp');

test('pairing: no code, wrong code, success, single use, attempt limit', async () => {
  const srv = await startServer();
  try {
    const pair = (code) => fetch(`${srv.base}/v1/pair`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ code }) });
    assert.strictEqual((await pair('12345678')).status, 404);
    const { id } = await adminApi(srv.base, 'POST', 'children', { name: 'Kid' });
    const { code } = await adminApi(srv.base, 'POST', 'pairing', { child_id: id, device_name: 'Desk' });
    assert.match(code, /^\d{4} \d{4}$/);
    const wrong = await pair('00000000');
    assert.strictEqual(wrong.status, 401);
    assert.strictEqual((await wrong.json()).attempts_left, 4);
    const ok = await pair(code);
    assert.strictEqual(ok.status, 200);
    assert.ok((await ok.json()).signing_key.length >= 40);
    assert.strictEqual((await pair(code)).status, 404); // single use

    const { code: c2 } = await adminApi(srv.base, 'POST', 'pairing', { child_id: id, device_name: 'Laptop' });
    for (let i = 0; i < 5; i++) await pair('11111111');
    assert.strictEqual((await pair(c2)).status, 404); // invalidated after 5 failures
    const ev = await adminApi(srv.base, 'GET', 'events?alerts=1');
    assert.ok(ev.events.some((e) => e.type === 'pairing_code_invalidated'));
  } finally { await srv.close(); }
});

test('signed heartbeat: auth checks, signed response, replay and clock rules', async () => {
  const srv = await startServer();
  try {
    const { dev } = await pairNewDevice(srv);
    const r = await dev.post('/v1/heartbeat', hb());
    assert.strictEqual(r.status, 200);
    assert.ok(r.signedOk, 'response must be signed with the device key');
    assert.strictEqual(r.serverTime, String(srv.clock.now));
    assert.strictEqual(r.json.tz.offset_min, 60);
    assert.ok(r.json.secrets && r.json.secrets.totp_secret, 'secrets sent when fingerprint is empty');

    // Replayed nonce
    const again = await dev.post('/v1/heartbeat', hb(), { nonce: r.nonce });
    assert.deepStrictEqual([again.status, again.json.detail], [401, 'duplicate_nonce']);
    // Old and future timestamps
    assert.strictEqual((await dev.post('/v1/heartbeat', hb(), { ts: srv.clock.now - 61000 })).json.detail, 'timestamp_too_old');
    assert.strictEqual((await dev.post('/v1/heartbeat', hb(), { ts: srv.clock.now + 6000 })).json.detail, 'timestamp_in_future');
    // Tampered body
    const t = await dev.post('/v1/heartbeat', hb(), { tamper: JSON.stringify(hb({ locked: true })) });
    assert.strictEqual(t.json.detail, 'invalid_signature');
    // Unknown key
    const stranger = device(srv.base, crypto.randomBytes(32).toString('base64url'), srv.clock);
    assert.strictEqual((await stranger.post('/v1/heartbeat', hb())).json.detail, 'invalid_signature');
    // Unsigned
    const u = await fetch(`${srv.base}/v1/heartbeat`, { method: 'POST', body: '{}' });
    assert.strictEqual((await u.json()).detail, 'missing_auth_headers');
  } finally { await srv.close(); }
});

test('secrets are re-sent only when the device fingerprint is outdated', async () => {
  const srv = await startServer();
  try {
    const { dev } = await pairNewDevice(srv);
    await adminApi(srv.base, 'POST', 'emergency_code', { code: '4821' });
    const first = await dev.post('/v1/heartbeat', hb());
    const s = first.json.secrets;
    assert.ok(s.code_hash && s.code_salt && s.totp_secret);
    assert.strictEqual(s.code_hash, crypto.createHash('sha256').update(s.code_salt + '4821').digest('hex'));
    const fp = crypto.createHash('sha256').update(`${s.totp_secret}|${s.code_hash}|${s.code_salt}`).digest('hex').slice(0, 16);
    const second = await dev.post('/v1/heartbeat', hb({ secrets_fp: fp }));
    assert.strictEqual(second.json.secrets, undefined);
    await adminApi(srv.base, 'POST', 'totp/regenerate');
    const third = await dev.post('/v1/heartbeat', hb({ secrets_fp: fp }));
    assert.ok(third.json.secrets);
  } finally { await srv.close(); }
});

test('usage is cumulative (max per date) and summed over the child\'s devices', async () => {
  const srv = await startServer();
  try {
    const a = await pairNewDevice(srv, 'A');
    const { code } = await adminApi(srv.base, 'POST', 'pairing', { child_id: a.childId, device_name: 'B' });
    const kb = (await (await fetch(`${srv.base}/v1/pair`, { method: 'POST', body: JSON.stringify({ code }) })).json()).signing_key;
    const b = device(srv.base, kb, srv.clock);
    const date = '2026-12-07';
    await a.dev.post('/v1/heartbeat', hb({ usage: [{ date, seconds: 600 }] }));
    await a.dev.post('/v1/heartbeat', hb({ usage: [{ date, seconds: 500 }] })); // stale retry: ignored
    const r = await b.post('/v1/heartbeat', hb({ usage: [{ date, seconds: 300 }] }));
    assert.strictEqual(r.json.state.used_sec, 900);
  } finally { await srv.close(); }
});

test('codes used on the PC become a timed unlock once; events are acked and deduplicated', async () => {
  const srv = await startServer();
  try {
    const { dev, childId } = await pairNewDevice(srv);
    const grant = { id: 'g1', at_ms: srv.clock.now, minutes: 30, method: 'code' };
    const ev = { id: 'e1', type: 'tamper_lockscreen_killed', at_ms: srv.clock.now, details: { kills: 3 } };
    const r1 = await dev.post('/v1/heartbeat', hb({ grants: [grant], events: [ev] }));
    assert.deepStrictEqual(r1.json.acked_grants, ['g1']);
    assert.deepStrictEqual(r1.json.acked_events, ['e1']);
    assert.strictEqual(r1.json.state.grant_until_ms, srv.clock.now + 30 * 60000);
    await dev.post('/v1/heartbeat', hb({ grants: [grant], events: [ev] })); // retry
    const list = (await adminApi(srv.base, 'GET', `events?child_id=${childId}`)).events;
    assert.strictEqual(list.filter((e) => e.type === 'pc_unlock').length, 1);
    const kills = list.filter((e) => e.type === 'tamper_lockscreen_killed');
    assert.strictEqual(kills.length, 1);
    assert.ok(kills[0].alert && !kills[0].acked);
    assert.strictEqual((await adminApi(srv.base, 'POST', 'alerts/ack', {})).acked >= 1, true);
  } finally { await srv.close(); }
});

test('parent controls show up in the heartbeat state', async () => {
  const srv = await startServer();
  try {
    const { dev, childId } = await pairNewDevice(srv);
    const days = Array.from({ length: 7 }, () => ({ windows: [[960, 1200]], limit_min: 60 }));
    await adminApi(srv.base, 'PATCH', `children/${childId}`, { policy: { days, fail_closed_min: 0 }, message: 'Homework first', enforcement: { sites: ['YouTube.com'], apps: ['game.exe', 'bad name'] } });
    await adminApi(srv.base, 'POST', `children/${childId}/lock`, { on: true });
    let r = await dev.post('/v1/heartbeat', hb());
    assert.strictEqual(r.json.state.manual_lock, true);
    assert.strictEqual(r.json.message, 'Homework first');
    assert.deepStrictEqual(r.json.enforcement, { sites: ['youtube.com'], apps: ['game.exe'], internet_off: false });
    assert.strictEqual(r.json.policy.days[0].limit_min, 60);

    const st = await adminApi(srv.base, 'POST', `children/${childId}/unlock`, { minutes: 60 });
    assert.strictEqual(st.decision.locked, false);
    await adminApi(srv.base, 'POST', `children/${childId}/extra`, { minutes: 15 });
    r = await dev.post('/v1/heartbeat', hb());
    assert.strictEqual(r.json.state.grant_until_ms, srv.clock.now + 3600000);
    assert.strictEqual(r.json.state.extra_min, 15);

    await adminApi(srv.base, 'POST', `children/${childId}/clear`);
    r = await dev.post('/v1/heartbeat', hb());
    assert.deepStrictEqual([r.json.state.manual_lock, r.json.state.grant_until_ms, r.json.state.extra_min], [false, null, 0]);

    const code = await adminApi(srv.base, 'GET', 'totp/code');
    const settings = await adminApi(srv.base, 'GET', 'settings');
    assert.strictEqual(code.code, totp.codeAt(settings.totp_secret, Math.floor(srv.clock.now / 1000)));
  } finally { await srv.close(); }
});

test('first-run setup, login lockout, session cookie and CSRF guard', async () => {
  const srv = await startServer();
  try {
    const post = (p, body, headers = {}) => fetch(`${srv.base}${p}`, { method: 'POST', headers: { 'Content-Type': 'application/json', ...headers }, body: JSON.stringify(body) });
    assert.strictEqual((await post('/api/setup', { password: 'short' })).status, 422);
    const s = await post('/api/setup', { password: 'correct horse', timezone: 'Europe/Madrid', child_name: 'Ana', emergency_code: '2468' });
    assert.strictEqual(s.status, 200);
    assert.strictEqual((await post('/api/setup', { password: 'another one' })).status, 409);

    for (let i = 0; i < 4; i++) assert.strictEqual((await post('/api/login', { password: 'nope' })).status, 401);
    assert.strictEqual((await post('/api/login', { password: 'nope' })).status, 401); // 5th -> lockout starts
    assert.strictEqual((await post('/api/login', { password: 'correct horse' })).status, 429);
    srv.clock.now += 61000;
    const ok = await post('/api/login', { password: 'correct horse' });
    assert.strictEqual(ok.status, 200);
    const cookie = ok.headers.get('set-cookie').split(';')[0];

    const status = await fetch(`${srv.base}/admin/api/status`, { headers: { Cookie: cookie } });
    assert.strictEqual(status.status, 200);
    assert.strictEqual((await status.json()).children[0].name, 'Ana');
    // Cookie-authenticated write without the panel header is refused (CSRF).
    assert.strictEqual((await post('/admin/api/children', { name: 'X' }, { Cookie: cookie })).status, 403);
    assert.strictEqual((await post('/admin/api/children', { name: 'X' }, { Cookie: cookie, 'X-Requested-With': 'panel' })).status, 200);
    assert.strictEqual((await fetch(`${srv.base}/admin/api/status`)).status, 401);
  } finally { await srv.close(); }
});
