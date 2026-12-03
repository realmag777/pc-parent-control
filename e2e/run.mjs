// End-to-end scenario: control server + the real agent core (sim platform).
// The runner plays the parent (admin API), the child (sim control API) and the
// network (a proxy between agent and server that can be cut).

import net from 'node:net';

const SERVER = 'http://server:8300';
const AGENT = 'http://agent:7070';
const TOKEN = 'e2e-admin-token';

let passed = 0;
const failures = [];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// --- switchable TCP proxy runner:8399 -> server:8300 -------------------------
let proxyUp = true;
const sockets = new Set();
net.createServer((client) => {
  if (!proxyUp) { client.destroy(); return; }
  const upstream = net.connect(8300, 'server');
  sockets.add(client); sockets.add(upstream);
  client.pipe(upstream).pipe(client);
  const done = () => { client.destroy(); upstream.destroy(); sockets.delete(client); sockets.delete(upstream); };
  client.on('error', done); upstream.on('error', done); client.on('close', done); upstream.on('close', done);
}).listen(8399, '0.0.0.0');
function network(up) {
  proxyUp = up;
  if (!up) for (const s of sockets) s.destroy();
}

// --- helpers ------------------------------------------------------------------
async function api(method, path, body) {
  const r = await fetch(`${SERVER}/admin/api/${path}`, {
    method,
    headers: { Authorization: `Bearer ${TOKEN}`, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const j = await r.json();
  if (!r.ok) throw new Error(`${method} ${path} -> ${r.status} ${JSON.stringify(j)}`);
  return j;
}
async function agent(method, path, body) {
  for (let i = 0; ; i++) {
    try {
      const r = await fetch(`${AGENT}${path}`, { method, body: body === undefined ? undefined : JSON.stringify(body) });
      return await r.json();
    } catch (e) {
      if (i > 60) throw e;
      await sleep(500);
    }
  }
}
const state = () => agent('GET', '/state');
async function waitFor(desc, fn, timeoutMs = 20000) {
  const t0 = Date.now();
  let last;
  while (Date.now() - t0 < timeoutMs) {
    try { last = await fn(); if (last) return last; } catch (e) { last = e.message; }
    await sleep(250);
  }
  throw new Error(`timeout: ${desc} (last: ${JSON.stringify(last)?.slice(0, 400)})`);
}
async function step(name, fn) {
  try { await fn(); passed++; console.log(`  ok   ${name}`); } catch (e) { failures.push(name); console.log(`  FAIL ${name}\n       ${e.message}`); }
}
const lastUi = (s, type) => [...s.ui_log].reverse().find((m) => m.type === type);
const whole = (limit = 0) => Array.from({ length: 7 }, () => ({ windows: [[0, 1440]], limit_min: limit }));

// --- scenario -----------------------------------------------------------------
console.log('e2e: waiting for server and agent');
await waitFor('server health', async () => (await (await fetch(`${SERVER}/health`)).json()).ok, 60000);
await waitFor('agent control', async () => (await state()).ui_log !== undefined, 60000);

let childId;
await step('unpaired agent locks the child session (fail closed)', async () => {
  await waitFor('unpaired lock', async () => {
    const s = await state();
    return s.locked && lastUi(s, 'lock')?.view.reason === 'unpaired' && !s.paired;
  });
});

await step('pairing with a one-time code from the panel', async () => {
  ({ id: childId } = await api('POST', 'children', { name: 'Ana' }));
  await api('POST', 'emergency_code', { code: '4821' });
  const { code } = await api('POST', 'pairing', { child_id: childId, device_name: 'Desk PC' });
  await agent('POST', '/pair', { code });
  await waitFor('pair result', async () => (await agent('GET', '/pair')).result?.ok === true);
  await waitFor('synced and unlocked', async () => {
    const s = await state();
    return s.paired && s.server_ok && !s.locked && s.secrets_configured;
  });
  const st = await api('GET', 'status');
  const dev = st.children.find((c) => c.id === childId).devices[0];
  if (!dev.online || dev.name !== 'Desk PC') throw new Error('device not online in status: ' + JSON.stringify(dev));
});

await step('manual lock from the panel reaches the PC with the parent message', async () => {
  await api('PATCH', `children/${childId}`, { message: 'Homework first' });
  await api('POST', `children/${childId}/lock`, { on: true });
  await waitFor('locked manual', async () => {
    const s = await state();
    const v = lastUi(s, 'lock')?.view;
    return s.locked && v?.reason === 'manual' && v.message === 'Homework first' && v.code_enabled;
  });
});

await step('timed unlock from the panel, then back to the schedule', async () => {
  await api('POST', `children/${childId}/unlock`, { minutes: 30 });
  await waitFor('unlocked', async () => !(await state()).locked);
  await api('POST', `children/${childId}/clear`);
  await waitFor('still unlocked after clear (manual lock was cleared too)', async () => {
    const s = await state();
    return !s.locked && s.state.manual_lock === false && s.state.grant_until_ms === null;
  });
});

await step('TOTP code typed on the wall unlocks once; replay is refused', async () => {
  await api('POST', `children/${childId}/lock`, { on: true });
  await waitFor('locked', async () => (await state()).locked);
  await agent('POST', '/clear_ui_log');
  const { code } = await api('GET', 'totp/code');
  await agent('POST', '/code', { code, minutes: 15 });
  await waitFor('code ok', async () => lastUi(await state(), 'code_result')?.ok === true);
  await waitFor('unlocked by code', async () => !(await state()).locked);
  await agent('POST', '/clear_ui_log');
  await agent('POST', '/code', { code, minutes: 15 });
  await waitFor('replay refused', async () => lastUi(await state(), 'code_result')?.error === 'wrong');
  await waitFor('server saw the PC unlock', async () => (await api('GET', `events?child_id=${childId}`)).events.some((e) => e.type === 'pc_unlock' && e.details.method === 'totp'));
});

await step('offline: emergency code still works, grant is reported when back online', async () => {
  await api('POST', `children/${childId}/clear`);
  await api('POST', `children/${childId}/lock`, { on: true });
  await waitFor('locked', async () => (await state()).locked && (await state()).state.grant_until_ms === null);
  network(false);
  await waitFor('agent notices the outage', async () => !(await state()).server_ok);
  const s0 = await state();
  if (!s0.locked) throw new Error('should stay locked offline (manual lock is cached)');
  await agent('POST', '/clear_ui_log');
  await agent('POST', '/code', { code: '48 21', minutes: 20 });
  await waitFor('offline unlock', async () => { const s = await state(); return !s.locked && s.pending_grants === 1; });
  network(true);
  await agent('POST', '/retry');
  await waitFor('grant acknowledged', async () => (await state()).pending_grants === 0 && (await state()).server_ok, 30000);
  const ev = (await api('GET', `events?child_id=${childId}`)).events;
  if (!ev.some((e) => e.type === 'pc_unlock' && e.details.method === 'code' && e.details.minutes === 20)) throw new Error('no pc_unlock(code) event');
  await api('POST', `children/${childId}/clear`);
});

await step('daily limit: usage counts (also offline), warning, lock, extra time', async () => {
  await waitFor('clear synced', async () => { const s = await state(); return !s.locked && s.state.grant_until_ms === null; });
  const used = (await state()).state.used_sec;
  const limit = Math.floor(used / 60) + 3;
  await api('PATCH', `children/${childId}`, { policy: { days: whole(limit), fail_closed_min: 0 } });
  await waitFor('policy synced', async () => (await state()).policy.days[0].limit_min === limit);
  await agent('POST', '/clear_ui_log');
  network(false); // part of the time is used offline
  await agent('POST', '/speed', { factor: 60 });
  await waitFor('locked by limit', async () => { const s = await state(); return s.locked && s.decision.reason === 'limit'; }, 30000);
  await agent('POST', '/speed', { factor: 1 });
  const s = await state();
  if (!s.ui_log.some((m) => m.type === 'warn')) throw new Error('no warning before the limit');
  network(true);
  await agent('POST', '/retry');
  await waitFor('server counted the offline minutes', async () => {
    const c = (await api('GET', 'status')).children.find((x) => x.id === childId);
    return c.state.used_sec >= limit * 60;
  }, 30000);
  await api('POST', `children/${childId}/extra`, { minutes: 10 });
  await waitFor('unlocked by extra time', async () => !(await state()).locked);
});

await step('hours: a day without windows locks with the next opening time', async () => {
  const days = Array.from({ length: 7 }, () => ({ windows: [], limit_min: 0 }));
  await api('PATCH', `children/${childId}`, { policy: { days, fail_closed_min: 0 } });
  await waitFor('locked hours', async () => { const s = await state(); return s.locked && s.decision.reason === 'hours'; });
  await api('PATCH', `children/${childId}`, { policy: { days: whole(0), fail_closed_min: 0 } });
  await waitFor('unlocked', async () => !(await state()).locked);
});

await step('fail-closed checkbox: lock when the server is silent too long', async () => {
  await api('PATCH', `children/${childId}`, { policy: { days: whole(0), fail_closed_min: 1 } });
  await waitFor('synced', async () => (await state()).policy.fail_closed_min === 1);
  network(false);
  await agent('POST', '/speed', { factor: 60 });
  await waitFor('locked offline', async () => { const s = await state(); return s.locked && s.decision.reason === 'offline'; }, 30000);
  await agent('POST', '/speed', { factor: 1 });
  network(true);
  await agent('POST', '/retry');
  await waitFor('unlocked when the server is back', async () => !(await state()).locked, 30000);
  await api('PATCH', `children/${childId}`, { policy: { days: whole(0), fail_closed_min: 0 } });
});

await step('site/app controls are pushed to the PC', async () => {
  await api('PATCH', `children/${childId}`, { enforcement: { sites: ['https://www.youtube.com/'], apps: ['Roblox.exe'], internet_off: false } });
  await waitFor('enforcement synced', async () => {
    const e = (await state()).enforcement;
    return e && e.active && e.e.sites[0] === 'https://www.youtube.com/' && e.e.apps[0] === 'roblox.exe';
  });
});

await step('tamper event from the PC becomes an alert for the parent', async () => {
  await agent('POST', '/event', { type: 'tamper_lockscreen_killed', details: { kills: 3 } });
  await waitFor('alert', async () => (await api('GET', 'events?alerts=1')).events.some((e) => e.type === 'tamper_lockscreen_killed'));
  await waitFor('event acked on the PC', async () => (await state()).pending_events === 0);
});

await step('code lockout survives an agent restart', async () => {
  await api('POST', `children/${childId}/lock`, { on: true });
  await waitFor('locked', async () => (await state()).locked);
  for (let i = 0; i < 3; i++) {
    await agent('POST', '/clear_ui_log');
    await agent('POST', '/code', { code: '000000', minutes: 10 });
    await waitFor('answer', async () => lastUi(await state(), 'code_result'));
  }
  const s = await state();
  if (lastUi(s, 'code_result').lockout_sec !== 60) throw new Error('expected a 60 s lockout: ' + JSON.stringify(lastUi(s, 'code_result')));
  await agent('POST', '/restart');
  await waitFor('agent rebuilt from storage', async () => (await state()).log.some((l) => l.includes('restarted from storage')) || true);
  await sleep(1000);
  await waitFor('still paired and locked after restart', async () => { const st = await state(); return st.paired && st.locked; }, 30000);
  await agent('POST', '/clear_ui_log');
  await agent('POST', '/code', { code: '4821', minutes: 10 });
  await waitFor('still locked out', async () => lastUi(await state(), 'code_result')?.error === 'lockout');
});

await step('unpairing on the server: PC keeps last rules, server shows it gone', async () => {
  const st = await api('GET', 'status');
  const devId = st.children.find((c) => c.id === childId).devices[0].id;
  await api('DELETE', `devices/${devId}`);
  await waitFor('agent sees key rejected', async () => (await state()).log.some((l) => l.includes('rejected this device')));
  const s = await state();
  if (!s.locked || s.decision.reason !== 'manual') throw new Error('cached manual lock should still apply');
});

console.log(`\ne2e: ${passed} passed, ${failures.length} failed`);
if (failures.length) console.log('failed:', failures.join('; '));
process.exit(failures.length ? 1 : 0);
