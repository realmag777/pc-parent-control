# Design (v2, after studying vigil)

Owner's goal: a parent installs one program on the child's Windows PC, pairs it with
the parent's own server, ticks a few boxes, sets a code — done. Everything else is
controlled from a web panel or through MCP (an AI agent on the parent's phone).

Detailed notes on how vigil does each part: `docs/vigil-port/*.md`.
Prior-art survey: `docs/prior-art.md`.

## Components

| Part | Tech | Runs where |
|---|---|---|
| `pc-parent-control.exe` | Rust, one exe, subcommands | child's PC |
| control server | Node 24, zero npm deps, `node:sqlite`, `node:http` | parent's VPS, Docker, behind an HTTPS proxy |
| admin panel | static HTML + vanilla JS served by the server | parent's browser / phone |
| MCP server | Node, `@modelcontextprotocol/sdk`, calls the admin API | wherever the parent's agent runs |

### `pc-parent-control.exe` subcommands

| Subcommand | Who starts it | Job |
|---|---|---|
| (none) / `setup` | parent, as admin | GUI wizard: server + pairing code, child account, a few checkboxes, offline code, Install |
| `install / uninstall / verify / repair` | wizard or CI | scripted install steps (exit codes), no UI |
| `service` | SCM, LocalSystem | the brain: heartbeat, decisions, UI supervision, enforcement, tamper detection |
| `ui` | the service, in the child's session | lock wall per monitor, code field, warnings |
| `guardian` | scheduled task (SYSTEM, boot + 5 min) | checks and repairs the install |
| `sim` | Linux, tests only | the same core logic with a fake platform, for Docker e2e |

One exe means one hash covers everything (vigil checks only the watchdog binary).

## What we take from vigil

- Service + UI split: the service launches the wall into the child's session with
  `WTSQueryUserToken → DuplicateTokenEx → CreateProcessAsUserW` (fixed environment
  block, not `CreateEnvironmentBlock`), restrictive process/thread DACLs, named-pipe IPC
  with client PID check.
- Kill loop: 3 unexpected UI exits in 60 s (judged after 10 s, logoff-excused) →
  `WTSLogoffSession` + tamper alert.
- HMAC-SHA256 signed requests and responses, nonce + timestamp window, device found by
  key; server time header for clock offset.
- Pairing with a one-time 8-digit code (10 min, 5 attempts, stored hashed).
- TOTP (RFC 6238, SHA1, 6 digits, 30 s, ±1 step, each step once, lockout 60/300/900 s
  after every 3rd failure); secret pushed in signed responses, stored with DPAPI.
- Secrets: DPAPI LocalMachine + entropy, file created with its restricted DACL.
- Install: service with restart recovery + `failureflag`, hardened service DACL,
  SafeBoot keys, folder ACLs, per-user policies loaded into the child's hive
  (`DisableTaskMgr`, `DisableChangePassword`, accessibility shortcut flags), Default
  profile too; guardian scheduled task with the same checks and event IDs.
- Monotonic clock for all durations; wall clock never decides.
- Child-session filter by SID; parent's session is never touched.
- Lock wall details: one window per monitor at pixel bounds, no sysmenu, topmost
  enforcer every 500 ms, keyboard hook list, taskbar hide/restore, shutdown button.
- Panel ideas: status card, +15/30/60/120 min, manual lock switch, weekly grid,
  journal with alerts to confirm, pairing modal with big code.
- Test approach: signed-request test harness on the server; real-Windows e2e on a CI
  runner.

## Where we do it differently (better or simpler)

1. **Offline does not mean locked by default.** The agent keeps the full policy
   (schedule, daily limit, manual lock, grants) and the usage count locally and keeps
   enforcing it without the server. A panel checkbox enables vigil-style fail-closed
   ("lock completely when the server is unreachable for N minutes").
2. **Offline time still counts.** The agent counts active seconds on a monotonic
   clock, sends deltas with each heartbeat; the server caps and sums them. vigil does
   not count time while the server is down.
3. **Two offline unlocks:** the TOTP code from the parent's phone *and* a static
   emergency code the parent can dictate to someone (owner's explicit wish). Both
   checked by the service, rate-limited the same way.
4. **Persisted offline state** (last TOTP step, failures, lockout, pending grants),
   DPAPI-protected — vigil keeps it in memory and loses it on restart.
5. **Pipe hardening:** pipe created once with `FILE_FLAG_FIRST_PIPE_INSTANCE`; the UI
   checks the pipe server process runs as SYSTEM. vigil is open to pipe squatting.
6. **Process liveness by handle**, not by PID (PID reuse).
7. **Config/key missing → still lock** (fail closed with "not paired"), not "service
   does not start".
8. **Server time offset only from signed responses**, capped jumps.
9. **Mutual watch:** the service also checks the guardian task exists; the guardian
   checks the whole exe, not only one binary.
10. **GUI wizard instead of a console wizard**, three screens.
11. **Extra controls vigil lacks:** site blocking (hosts + turning off browser
    DNS-over-HTTPS by policy), internet off for the child only (per-user firewall
    rule), app blocking in the child's session (DisallowRun policy + terminate),
    MCP control.
12. **Allowed-time windows per weekday** (ours) instead of a single "night" per day;
    the night is just the gap between windows. Daily limit added from vigil.

## Decision order (agent and server share one implementation in spirit)

```
if grant active (timed unlock from panel/MCP, or offline code)   -> unlocked
if manual_lock                                                    -> locked "manual"
if outside today's allowed windows                                -> locked "hours"
if daily_limit > 0 and used >= limit + extra_minutes_today        -> locked "limit"
if fail_closed_enabled and server silent > N min                  -> locked "offline"
otherwise                                                         -> unlocked
```
Only the child's session is ever locked or counted.

## Testing (nothing runs on the owner's PC)

1. Rust core unit tests on Linux in Docker (`tools/docker/builder.Dockerfile`).
2. Server tests with `node --test` in `node:24-alpine`.
3. End-to-end in Docker Compose: server + the `sim` agent (same core, fake platform),
   driven through the admin API and MCP.
4. Windows exe cross-compiled in Docker with MinGW (`x86_64-pc-windows-gnu`).
5. Smoke-run of Windows-only code under Wine in Docker (wall rendering screenshot,
   DPAPI/pipe self-test) — best effort.
6. Real Windows e2e on a GitHub Actions `windows-latest` runner (install, service,
   guardian repairs, uninstall), once the owner creates the repository.

## Phases

| Phase | Content | Tag |
|---|---|---|
| A | builder image, crate split core/platform, server rewrite (sqlite, HMAC, pairing, heartbeat, decisions), sim agent, e2e in Docker | `v2-a-core` |
| B | Windows service, UI launch into session, pipe, kill loop, DPAPI, lock wall with code field | `v2-b-service` |
| C | offline unlock (TOTP + static code), persisted state, grant reporting | `v2-c-offline` |
| D | setup wizard, install/uninstall/verify/repair, guardian, child policies, account creation | `v2-d-setup` |
| E | admin panel (first-run setup, status, schedule grid, journal, settings, TOTP QR), MCP tools | `v2-e-panel` |
| F | sites/internet/apps enforcement, tamper events end to end | `v2-f-enforce` |
| G | Wine smoke, GitHub Actions Windows e2e, release build, DEPLOY guide | `v2-g-release` |
