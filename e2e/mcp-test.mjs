// Drives server/src/mcp.js with the official MCP client, like a parent's agent would.
// Runs inside the panel stand network (see e2e/docker-compose.panel.yml).
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';

const transport = new StdioClientTransport({
  command: 'node', args: ['/srv/src/mcp.js'],
  env: { ...process.env, CONTROL_URL: 'http://server:8300', API_TOKEN: 'panel-dev-token' },
});
const client = new Client({ name: 'e2e', version: '1.0.0' });
await client.connect(transport);
let fails = 0;
const check = (name, ok, info = '') => { console.log(`${ok ? '  ok  ' : '  FAIL'} ${name} ${info}`); if (!ok) fails++; };
const tool = async (name, args = {}) => {
  const r = await client.callTool({ name, arguments: args });
  const text = r.content.map((c) => c.text).join('');
  try { return { err: !!r.isError, data: JSON.parse(text) }; } catch { return { err: !!r.isError, data: text }; }
};
const agent = async () => (await fetch('http://agent:7070/state')).json();
const until = async (fn, ms = 20000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await fn()) return true; await new Promise((r) => setTimeout(r, 500)); } return false; };

const tools = (await client.listTools()).tools.map((t) => t.name);
check('12 tools listed', tools.length === 12, tools.join(','));

let r = await tool('get_status', { child: 'ana' });
check('get_status by name', !r.err && r.data.child === 'Ana', JSON.stringify(r.data.status));

r = await tool('lock_computer', { child: 'Ana' });
check('lock_computer', !r.err && r.data.status.startsWith('locked'));
check('child PC actually locked', await until(async () => (await agent()).locked));

r = await tool('get_unlock_code');
check('get_unlock_code', !r.err && /^\d{6}$/.test(r.data.code), `code=${r.data.code}`);

r = await tool('unlock_for', { child: 'Ana', minutes: 60 });
check('unlock_for 60', !r.err && r.data.status === 'open' && r.data.open_until);
check('child PC actually open', await until(async () => !(await agent()).locked));

r = await tool('set_schedule', { child: 'Ana', days: { weekdays: { windows: '16:00-20:00', limit_min: 90 }, weekend: { windows: '10:00-13:00, 15:00-21:00', limit_min: 180 } } });
check('set_schedule', !r.err && r.data.schedule[0] === 'mon: 16:00-20:00; limit 90', r.data.schedule && r.data.schedule[5]);
check('child PC got the schedule', await until(async () => (await agent()).policy.days[0].limit_min === 90));

r = await tool('set_schedule', { child: 'Ana', days: { mon: { windows: '25:00-30:00' } } });
check('bad time window is rejected', r.err, typeof r.data === 'string' ? r.data.slice(0, 60) : '');

r = await tool('add_time', { child: 'Ana', minutes: 15 });
check('add_time', !r.err && r.data.extra_min_today === 15);

r = await tool('set_controls', { child: 'Ana', blocked_sites: ['youtube.com'], blocked_programs: ['roblox.exe'], message: 'Homework first' });
check('set_controls', !r.err && r.data.controls.sites[0] === 'youtube.com' && r.data.message === 'Homework first');

r = await tool('back_to_schedule', { child: 'Ana' });
check('back_to_schedule', !r.err && r.data.manual_lock === false && r.data.open_until === null);

r = await tool('get_journal', { days: 1 });
check('get_journal', !r.err && r.data.some((e) => e.type === 'manual_lock_set'), `${r.data.length} events`);

r = await tool('add_computer', { child: 'Ana', computer_name: 'Tablet' });
check('add_computer', !r.err && /^\d{4} \d{4}$/.test(r.data.code), r.data.code);

r = await tool('get_status', { child: 'Nobody' });
check('unknown child is a clear error', r.err && String(r.data).includes('no child'));

await client.close();
console.log(`mcp: ${fails} failure(s)`);
process.exit(fails ? 1 : 0);
