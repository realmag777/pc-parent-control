# PROGRESS — read first after a context reset

## Where we are (2026-12-03)

v1 (Oct 2026, tags `pipeline-v1`, `site-block-v1`) was a proof of concept. On 2026-12-03
Ross asked to port everything useful from **deresterr/vigil** (MIT) "our way", keep
installation dead simple (install, pair, tick boxes, set a code) and test only in
Docker. Plan and decisions: `docs/design.md` (phases A–G).

### Phase A — core rewrite: DONE (tag `v2-a-core`)
- Rust core `agent/src/core/`: policy/decision, time zones (server-pushed offset), HMAC
  signing, TOTP, offline unlock (TOTP + static code, persisted lockouts), usage book,
  protocol, IPC messages, the `Agent` loop behind `Platform`/`Transport` traits.
- `sim` platform with a control API (session, codes, clock speed, restart, pairing).
- Node server rewritten: SQLite, signed device API (`/v1/pair`, `/v1/heartbeat`,
  `/v1/goodbye`), admin API (`/admin/api/*`, cookie or bearer token), first-run setup,
  login lockout, journal + alerts, tamper telemetry.
- Tests: 25 Rust unit tests, 12 server tests, 13 e2e scenarios — all green.
- Windows exe cross-compiles (release, 1.8 MB) — no Windows code yet.

### Phase B — Windows service + lock wall: DONE (tag `v2-b-service`)
`agent/src/platform/windows/`: service (windows-service), `WinPlatform` (UI supervision with
kill loop -> logoff + alert, fail-closed logoff if no wall for 60 s while locked,
child-session filter by SID, admin check), UI launch into the session (vigil sequence,
fixed env block, process/thread DACLs, CREATE_NO_WINDOW), named pipe (random name,
FIRST_PIPE_INSTANCE, PID check, UI checks SYSTEM owner, overlapped I/O), DPAPI store
(files born with their DACL), hosts + app enforcement in the child session only, lock
wall (per monitor, code field + duration, retry, shutdown with confirm, warning
toast, key filter, topmost enforcer, taskbar hide/restore; ru/es/en).
Debug builds only: Ctrl+Alt+Shift+End drops the wall (no backdoor in release).
- Verified: cross-compiles cleanly; `blocker selftest` passes under Wine 10 in Docker
  (`tools/wine/`: SDDL, DPAPI, secret store, pipe roundtrip with PID check, hosts,
  clock, language); wall screenshots in `docs/screens/` (rendered under Wine).
- NOT yet verified on real Windows: SCM start/stop, WTSQueryUserToken/CreateProcessAsUser
  into a real session, kill loop/logoff, keyboard hook, taskbar. -> phase G (CI runner).
- Wine found two real bugs: Rust std needs `bcryptprimitives.dll` (Wine >= 9, Windows
  10+ fine); secret files gave Administrators read only, so the installer could not
  replace a key on re-pairing (now SY+BA full, users none).

### Phase C — offline unlock: DONE inside A and B
TOTP + static emergency code checked by the agent, persisted lockouts/replay guard,
grants reported to the server, code field on the wall, "Try again" button.

### Next: Phase D — setup wizard, install/uninstall, guardian
See docs/vigil-port/install.md. GUI wizard (server+code, child account, a few boxes),
`install|uninstall|verify|repair` CLI, service with recovery + hardened DACL,
SafeBoot keys, folder ACLs, child hive policies, guardian task.

### Known gaps / notes
- `server/src/mcp.js` still targets the v1 API — rewrite in phase E.
- `DEPLOY.md` is the v1 guide — replaced in phase G.
- Old v1 container `pc-blocker-server` (exited) is still on Ross's Docker.
- SBE containers `sbe-mariadb`, `sbe-redis` were stopped for our tests
  (`quarantine/stopped-containers.txt`); start them again when done:
  `docker start sbe-mariadb sbe-redis`.
