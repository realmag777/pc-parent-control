'use strict';
/*
 * MCP server: the parent's AI agent controls the computers through the admin API.
 *
 *   CONTROL_URL=https://kids.example.com  API_TOKEN=<key from panel Settings>  node src/mcp.js
 *
 * Needs `npm install` (@modelcontextprotocol/sdk, zod). The control server itself
 * has no dependencies. Children are addressed by name or id; with one child the
 * name can be left out.
 */

const { McpServer } = require('@modelcontextprotocol/sdk/server/mcp.js');
const { StdioServerTransport } = require('@modelcontextprotocol/sdk/server/stdio.js');
const { z } = require('zod');

const CONTROL_URL = (process.env.CONTROL_URL || 'http://127.0.0.1:8300').replace(/\/$/, '');
const API_TOKEN = process.env.API_TOKEN || process.env.ADMIN_TOKEN || '';

async function call(method, path, body) {
  const res = await fetch(`${CONTROL_URL}/admin/api/${path}`, {
    method,
    headers: { Authorization: `Bearer ${API_TOKEN}`, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let json;
  try { json = JSON.parse(text); } catch { json = { raw: text }; }
  if (!res.ok) throw new Error(`${method} ${path}: ${res.status} ${json.detail || text}`);
  return json;
}

const out = (obj) => ({ content: [{ type: 'text', text: typeof obj === 'string' ? obj : JSON.stringify(obj, null, 2) }] });
const fail = (e) => ({ isError: true, content: [{ type: 'text', text: String(e.message || e) }] });
const safe = (fn) => async (args) => { try { return await fn(args || {}); } catch (e) { return fail(e); } };

async function findChild(child) {
  const st = await call('GET', 'status');
  if (!st.children.length) throw new Error('no children yet; add one in the panel');
  if (child === undefined || child === null || child === '') {
    if (st.children.length === 1) return st.children[0];
    throw new Error(`several children (${st.children.map((c) => c.name).join(', ')}): say which`);
  }
  const s = String(child).trim().toLowerCase();
  const c = st.children.find((x) => String(x.id) === s || x.name.toLowerCase() === s)
    || st.children.find((x) => x.name.toLowerCase().startsWith(s));
  if (!c) throw new Error(`no child "${child}" (have: ${st.children.map((x) => x.name).join(', ')})`);
  return c;
}

const hm = (m) => `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
function summary(c) {
  const d = c.decision;
  const used = Math.floor(c.state.used_sec / 60);
  return {
    child: c.name,
    status: d.locked ? `locked (${d.reason})` : 'open',
    minutes_left: d.minutes_left,
    opens_at: d.opens_at,
    used_today_min: used,
    extra_min_today: c.state.extra_min,
    manual_lock: c.state.manual_lock,
    open_until: c.state.grant_until_ms ? new Date(c.state.grant_until_ms).toISOString() : null,
    local_time: c.local_time,
    computers: c.devices.map((dv) => ({ name: dv.name, online: dv.online, locked: dv.locked, child_is_admin: dv.child_admin })),
  };
}

// "16:00-20:00, 21:00-22:00" | "all day" | "" -> [[960,1200],...]
function parseWindows(v) {
  if (Array.isArray(v)) return v;
  const s = String(v || '').trim().toLowerCase();
  if (!s || s === 'none' || s === '-') return [];
  if (['all day', 'whole day', '*', '24h', 'весь день'].includes(s)) return [[0, 1440]];
  return s.split(/[,;]/).map((p) => {
    const m = p.trim().match(/^(\d{1,2})(?::(\d{2}))?\s*-\s*(\d{1,2})(?::(\d{2}))?$/);
    if (!m) throw new Error(`cannot read time window "${p.trim()}" (use HH:MM-HH:MM)`);
    return [+m[1] * 60 + +(m[2] || 0), +m[3] * 60 + +(m[4] || 0)];
  });
}
const DAY_NAMES = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'];

const server = new McpServer({ name: 'pc-parent-control', version: '0.2.0' });
const childArg = z.string().optional().describe('child name or id; optional when there is only one child');

server.tool('get_status', 'Who is locked or open right now, time used today, minutes left, computers online.',
  { child: childArg },
  safe(async ({ child }) => {
    if (child) return out(summary(await findChild(child)));
    const st = await call('GET', 'status');
    return out({ alerts_unconfirmed: st.alerts_unacked, children: st.children.map(summary) });
  }));

server.tool('lock_computer', "Lock the child's computers now (until unlocked or sent back to the schedule).",
  { child: childArg },
  safe(async ({ child }) => out(summary(await call('POST', `children/${(await findChild(child)).id}/lock`, { on: true })))));

server.tool('unlock_for', 'Open the computers for N minutes, ignoring schedule, limit and manual lock.',
  { child: childArg, minutes: z.number().int().min(1).max(1440).describe('how long, in minutes') },
  safe(async ({ child, minutes }) => out(summary(await call('POST', `children/${(await findChild(child)).id}/unlock`, { minutes })))));

server.tool('add_time', "Add minutes to today's daily limit (negative to take time away).",
  { child: childArg, minutes: z.number().int().min(-1440).max(1440) },
  safe(async ({ child, minutes }) => out(summary(await call('POST', `children/${(await findChild(child)).id}/extra`, { minutes })))));

server.tool('back_to_schedule', 'Remove the manual lock, timed unlock and extra time; the weekly schedule rules again.',
  { child: childArg },
  safe(async ({ child }) => out(summary(await call('POST', `children/${(await findChild(child)).id}/clear`)))));

server.tool('set_schedule',
  'Set allowed hours and daily limit. Give "days" for all seven days or only the days to change. windows: "16:00-20:00, 21:00-22:00", "all day" or "" (not allowed). limit_min 0 = no limit.',
  {
    child: childArg,
    days: z.record(z.enum(['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun', 'weekdays', 'weekend', 'every_day']),
      z.object({ windows: z.union([z.string(), z.array(z.array(z.number()))]).optional(), limit_min: z.number().int().min(0).max(1440).optional() })),
    lock_when_offline_min: z.number().int().min(0).max(1440).optional().describe('lock completely if the server is unreachable this long; 0 = never'),
  },
  safe(async ({ child, days, lock_when_offline_min }) => {
    const c = await findChild(child);
    const policy = JSON.parse(JSON.stringify(c.policy));
    const targets = { weekdays: [0, 1, 2, 3, 4], weekend: [5, 6], every_day: [0, 1, 2, 3, 4, 5, 6] };
    for (const [key, val] of Object.entries(days)) {
      for (const i of targets[key] || [DAY_NAMES.indexOf(key)]) {
        if (val.windows !== undefined) policy.days[i].windows = parseWindows(val.windows);
        if (val.limit_min !== undefined) policy.days[i].limit_min = val.limit_min;
      }
    }
    if (lock_when_offline_min !== undefined) policy.fail_closed_min = lock_when_offline_min;
    const r = await call('PATCH', `children/${c.id}`, { policy });
    return out({ saved: true, schedule: r.policy.days.map((d, i) => `${DAY_NAMES[i]}: ${d.windows.map((w) => `${hm(w[0])}-${hm(w[1])}`).join(', ') || 'not allowed'}; limit ${d.limit_min || 'none'}`) });
  }));

server.tool('set_controls', 'Blocked sites and programs, internet off, and the message shown on the lock screen. Omitted fields stay as they are.',
  {
    child: childArg,
    blocked_sites: z.array(z.string()).optional(),
    blocked_programs: z.array(z.string()).optional().describe('exe names, e.g. roblox.exe'),
    internet_off: z.boolean().optional(),
    message: z.string().max(200).nullable().optional(),
  },
  safe(async ({ child, blocked_sites, blocked_programs, internet_off, message }) => {
    const c = await findChild(child);
    const body = { enforcement: {} };
    if (blocked_sites) body.enforcement.sites = blocked_sites;
    if (blocked_programs) body.enforcement.apps = blocked_programs;
    if (internet_off !== undefined) body.enforcement.internet_off = internet_off;
    if (message !== undefined) body.message = message;
    const r = await call('PATCH', `children/${c.id}`, body);
    return out({ saved: true, controls: r.enforcement, message: r.message });
  }));

server.tool('get_unlock_code', 'The current 6-digit code (same as the authenticator app) to type on the lock screen; works offline on the PC.',
  {},
  safe(async () => { const r = await call('GET', 'totp/code'); return out({ code: r.code, valid_for_seconds: r.seconds_left }); }));

server.tool('set_emergency_code', 'Change the permanent emergency code typed on the lock screen (4-12 digits).',
  { code: z.string().regex(/^\d{4,12}$/) },
  safe(async ({ code }) => { await call('POST', 'emergency_code', { code }); return out('emergency code changed; computers get it within a minute'); }));

server.tool('get_journal', 'Recent events and alerts (tampering, unlocks with a code, logins).',
  { days: z.number().int().min(1).max(30).default(3), alerts_only: z.boolean().default(false) },
  safe(async ({ days, alerts_only }) => {
    const r = await call('GET', `events?days=${days}${alerts_only ? '&alerts=1' : ''}`);
    return out(r.events.slice(0, 100).map((e) => ({ id: e.id, at: new Date(e.ts_ms).toISOString(), type: e.type, child: e.child_name, computer: e.device_name, alert: e.alert && !e.acked, details: e.details })));
  }));

server.tool('confirm_alerts', 'Mark alerts as seen (all, or the given ids).',
  { ids: z.array(z.number().int()).optional() },
  safe(async ({ ids }) => out(await call('POST', 'alerts/ack', ids ? { ids } : {}))));

server.tool('add_computer', 'Get a one-time code (valid 10 minutes) to type in the installer on a new computer.',
  { child: childArg, computer_name: z.string().min(1).max(60) },
  safe(async ({ child, computer_name }) => {
    const c = await findChild(child);
    const r = await call('POST', 'pairing', { child_id: c.id, device_name: computer_name });
    return out({ server: CONTROL_URL, code: r.code, valid_until: new Date(r.expires_ms).toISOString() });
  }));

(async () => {
  await server.connect(new StdioServerTransport());
  console.error(`pc-parent-control MCP ready (${CONTROL_URL})`);
})();
