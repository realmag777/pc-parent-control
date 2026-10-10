'use strict';
/*
 * MCP server — the parent's control surface for an MCP-capable agent
 * (e.g. Claude). It exposes tools that drive the control server's admin API.
 * Run it as a stdio MCP server from your agent; point it at your deployed
 * control server with env CONTROL_URL + ADMIN_TOKEN.
 *
 * Requires: npm install  (pulls @modelcontextprotocol/sdk).
 * This is NOT needed for the plain REST demo — the agent only ever talks to
 * the REST server. The MCP layer is just a convenient parent cockpit.
 */

const { McpServer } = require('@modelcontextprotocol/sdk/server/mcp.js');
const { StdioServerTransport } = require('@modelcontextprotocol/sdk/server/stdio.js');
const { z } = require('zod');

const CONTROL_URL = (process.env.CONTROL_URL || 'http://127.0.0.1:8300').replace(/\/$/, '');
const ADMIN_TOKEN = process.env.ADMIN_TOKEN || 'admin-token';

async function control(method, deviceId, action, body) {
  const res = await fetch(`${CONTROL_URL}/api/v1/device/${deviceId}/${action}`, {
    method,
    headers: {
      'Authorization': `Bearer ${ADMIN_TOKEN}`,
      'Content-Type': 'application/json',
    },
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  let json;
  try { json = JSON.parse(text); } catch (_) { json = { raw: text }; }
  if (!res.ok) throw new Error(`control ${action} failed (${res.status}): ${text}`);
  return json;
}

function ok(obj) {
  return { content: [{ type: 'text', text: JSON.stringify(obj, null, 2) }] };
}

const server = new McpServer({ name: 'parental-control', version: '0.1.0' });

server.tool(
  'get_status',
  'Current lock state of a child device (mode, remaining unlock time, last heartbeat).',
  { device: z.string().describe('device id, e.g. child-pc-1') },
  async ({ device }) => ok(await control('GET', device, 'status')),
);

server.tool(
  'unlock_computer',
  'Temporarily unlock the computer for a number of hours (overlays the schedule).',
  { device: z.string(), hours: z.number().min(0.1).max(24).default(1) },
  async ({ device, hours }) => ok(await control('POST', device, 'unlock', { hours })),
);

server.tool(
  'lock_computer',
  'Lock the computer now (force lock until you clear it or unlock for a time).',
  { device: z.string() },
  async ({ device }) => ok(await control('POST', device, 'lock', {})),
);

server.tool(
  'back_to_schedule',
  'Clear any forced lock/unlock and return the device to its weekly schedule.',
  { device: z.string() },
  async ({ device }) => ok(await control('POST', device, 'clear', {})),
);

server.tool(
  'set_schedule',
  'Replace the weekly allowed-time schedule. days = array of 7 (Mon..Sun), each an array of {start_min,end_min}.',
  {
    device: z.string(),
    schedule: z.object({
      days: z.array(z.array(z.object({ start_min: z.number(), end_min: z.number() }))).length(7),
    }),
  },
  async ({ device, schedule }) => ok(await control('POST', device, 'schedule', { schedule })),
);

server.tool(
  'set_message',
  'Set the text shown on the lock wall.',
  { device: z.string(), message: z.string() },
  async ({ device, message }) => ok(await control('POST', device, 'message', { message })),
);

server.tool(
  'set_blocklist',
  'Set the targeted blocklist: sites (domains, redirected to 127.0.0.1 via hosts) and apps (exe names terminated on sight). Independent of the full-screen wall.',
  {
    device: z.string(),
    sites: z.array(z.string()).default([]),
    apps: z.array(z.string()).default([]),
  },
  async ({ device, sites, apps }) => ok(await control('POST', device, 'blocklist', { sites, apps })),
);

server.tool(
  'set_password',
  'Change the parent super-password (stored only as a hash on the device).',
  { device: z.string(), password: z.string().min(1) },
  async ({ device, password }) => ok(await control('POST', device, 'password', { password })),
);

server.tool(
  'set_emergency_code',
  'Change the offline emergency unlock code (works with no network; stored as a hash).',
  { device: z.string(), code: z.string().min(1) },
  async ({ device, code }) => ok(await control('POST', device, 'emergency-code', { code })),
);

(async () => {
  const transport = new StdioServerTransport();
  await server.connect(transport);
  console.error('parental-control MCP server ready (stdio)');
})();
