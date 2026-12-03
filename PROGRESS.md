# PROGRESS — read first after a context reset

## Where we are (2026-12-03, end of the session)

**PC Parent Control 0.2.0 is complete, released and green on real Windows.**
- Public repo https://github.com/realmag777/pc-parent-control (MIT, Rostislav Sofronov).
  Last tag `v2-name-pcpc`. CI (`.github/workflows/ci.yml`) green: Rust, server, sim e2e,
  real Windows 19/19.
- Release folder: `out/deploy-pc-parent-control/deploy-0.2.0/` (+ .zip), built by
  `bash tools/release.sh` (git-ignored).
- Nothing deployed yet on Ross's VPS or a child's PC — that is Ross's next step
  (DEPLOY.md). When he does it: ask him to try the kill loop (close the wall 3 times)
  and the keyboard filter once, the only parts CI cannot exercise.

History: v1 (Oct 2026, tags `pipeline-v1`, `site-block-v1`) was a proof of concept. On
2026-12-03 Ross asked to port everything useful from **deresterr/vigil** (MIT) "our
way", keep installation dead simple (install, pair, tick boxes, set a code) and test
only in Docker. Plan and decisions: `docs/design.md` (phases A–G). Same day he named it
**PC Parent Control** and made the repo public.

### How to work on it (checklist)
1. Read CLAUDE.md (rules + commands). Never run the program on Ross's PC.
2. Before Docker stands: `docker ps`, ask about other projects' containers; do not
   restart them afterwards (SBE containers must stay stopped).
3. Change -> `cargo test` + Windows build in `pcpc-builder:dev`, `node --test`, sim e2e
   (`e2e/docker-compose.yml`), Wine stands for Windows code, browser pane for the panel.
4. Commit (English messages, Co-Authored-By line), tag milestones, **push to origin
   from PowerShell** (`GCM_INTERACTIVE=never`, `GIT_TERMINAL_PROMPT=0`; remote URL
   contains `realmag777@`).
5. After a push read CI: `api.github.com/repos/realmag777/pc-parent-control/actions/runs`
   (anonymous) and `raw.githubusercontent.com/realmag777/pc-parent-control/ci-results/results.txt`
   (Windows job results + log tails + `wall-real-windows.png`). Raw job logs need a login.
6. Docs in English; talk to Ross in Russian.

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
- Verified: cross-compiles cleanly; `pc-parent-control selftest` passes under Wine 10 in Docker
  (`tools/wine/`: SDDL, DPAPI, secret store, pipe roundtrip with PID check, hosts,
  clock, language); wall screenshots in `docs/screens/` (rendered under Wine).
- Real Windows (CI, phase G): SCM start/stop, launch into a real session, pipe, wall
  rendering, taskbar hiding — verified. Still not exercised: the kill loop -> logoff and
  the keyboard filter (logging the CI runner's session off would kill the job).
- Wine found two real bugs: Rust std needs `bcryptprimitives.dll` (Wine >= 9, Windows
  10+ fine); secret files gave Administrators read only, so the installer could not
  replace a key on re-pairing (now SY+BA full, users none).

### Phase C — offline unlock: DONE inside A and B
TOTP + static emergency code checked by the agent, persisted lockouts/replay guard,
grants reported to the server, code field on the wall, "Try again" button.

### Phase D — setup wizard, install/uninstall, guardian: DONE (tag `v2-d-setup`)
- `install.rs`: pair first (wrong code = PC untouched), child account (existing by SID,
  create a standard one with profile, or everyone), files to %ProgramFiles%\PC Parent Control +
  backup, data folder DACL (SY/BA full, users read), config + DPAPI key + guardian hash,
  service (auto start, restart 10/30/60 s, failure flag), SafeBoot keys, guardian task
  (schtasks XML, boot + 5 min, SYSTEM), child-hive policies (DisableTaskMgr,
  DisableChangePassword, accessibility flags), start; `uninstall` (planned-stop marker
  so no tamper alert, restores the child's settings), `verify`, `repair`, `guardian`.
- Deliberately simpler than vigil: no hardened service DACL / SYSTEM-task dance (a
  standard child cannot stop services; an admin child can defeat any user-mode tool).
- `setup.rs`: GUI wizard, 3 steps (connect, account, protections) + menu when installed
  (check, update/repair, pair again, uninstall); ru/es/en; asks UAC by itself.
- Service also forwards guardian repairs as alerts and recreates a deleted guardian
  task (mutual watch). Panics are logged. `service --console` for diagnostics.
- Verified under Wine 10 against the real server (`e2e/docker-compose.wine.yml`):
  install, the real exe running as a Windows service and heartbeating (device online),
  guardian repair -> parent alert, clean uninstall without a false alarm.
  Wine limits: no service recovery query; schtasks /Query always succeeds; not elevated
  by default (`PCPC_ASSUME_ADMIN=1` skips only our pre-check on test stands).
- Bugs found by Wine: the stale-UI cleanup could kill the service itself (fixed: never
  our own PID); installer stops raised tamper alerts (fixed: planned-stop marker).

### Phase E — admin panel + MCP: DONE (tag `v2-e-panel`)
- `server/panel/`: first-run setup and login pages; one-page panel (Now, Schedule,
  Controls, Journal, Settings), ru/en by browser language, light/dark, phone-first.
  Now: state, used/limit, lock/unlock, open for 30/60/120, +15/30/60, back to schedule,
  computers (online, version, child-is-admin warning, rename, pair again, unpair) and
  the pairing-code modal. Schedule: 7-day grid with "HH:MM-HH:MM" text and templates.
  Controls: message, sites, programs, internet off, fail-closed minutes. Journal with
  alerts to confirm. Settings: time zone, TOTP QR + live code, emergency code, MCP key,
  password, sign out. Redraws only when data changed; tabs reload data on switch.
- `panel/qr.js`: own QR encoder (byte mode, v1-40, L/M/Q/H), verified by zbarimg.
- `server/src/mcp.js`: 12 tools (get_status, lock_computer, unlock_for, add_time,
  back_to_schedule, set_schedule with friendly windows, set_controls, get_unlock_code,
  set_emergency_code, get_journal, confirm_alerts, add_computer); children by name.
- Verified in the browser pane against server + sim agent (setup -> pair -> lock ->
  TOTP from Settings typed on the PC -> open; schedule save + validation; phone view)
  and `e2e/mcp-test.mjs` through the official MCP client: 16/16, effects checked on
  the PC. Bugs fixed on the way: stale data on tab switch; redraws eating clicks.

### Phase F — enforcement: DONE (tag `v2-f-enforce`)
`enforce.rs`: sites = hosts block + DoH off by HKLM policies (Chrome, Edge, Brave,
Firefox), removed when the list is empty; programs = DisallowRun in the child's live
hive + 2 s sweep in the child's session; internet off = outbound firewall rule scoped
to the child's SID (`New-NetFirewallRule -LocalUser`, via powershell.exe), only with a
known child account. All removed on service stop and uninstall (uninstall loads the
child's hive to clear DisallowRun). Verified under Wine (hosts, DoH policies,
DisallowRun on/off). NOT verifiable under Wine: the firewall rule (Wine's
powershell.exe is a stub that reports success) -> phase G on real Windows.

### Phase G — real Windows CI, release, docs: DONE (tags `v2-g-release`, `v2-g-windows-green`)
- `.github/workflows/ci.yml`: Rust tests + cross-build, server tests, sim e2e in
  Docker, and `e2e/windows-e2e.ps1` on `windows-latest`: install with a new child
  account (verify, hive policies via reg load, firewall rule for the child's SID,
  guardian repair + alert, clean uninstall), then install for everyone, lock from the
  API, screenshot of the real wall, unlock, uninstall. Script parses (pwsh parser).
- **Green on real Windows since run 47107058352 (2026-12-03): 19/19 checks.** Raw logs
  need a GitHub login, so the job publishes results.txt (all checks + log tails) and
  the wall screenshot to the public `ci-results` branch — read them at
  `raw.githubusercontent.com/realmag777/pc-parent-control/ci-results/results.txt`.
- Bugs only real Windows showed: (1) the wall refused the pipe — a LocalSystem
  process's objects are owned by BUILTIN\Administrators, not SYSTEM (fixed: accept
  both); (2) Windows Server forbids blank passwords for new accounts (installer now
  explains refusals; CI passes a password); (3) removing a missing firewall rule was
  logged as a failure (fixed).
- Release: `bash tools/release.sh` -> `out/deploy-pc-parent-control/deploy-<version>/` (+ .zip):
  pc-parent-control.exe (+ sha256), server/ (compose, .env.example, Caddyfile.example), DEPLOY.md,
  README.md. Built 0.2.0 on 2026-12-03.
- DEPLOY.md (English): VPS + Caddy HTTPS, first run, child's PC, MCP, limits, logs.

### Repository
Public: https://github.com/realmag777/pc-parent-control (since 2026-12-03). Push every
commit and tag there (Ross's rule: keep it current). License MIT (Rostislav Sofronov).

### Open questions for Ross
- None open. Product name decided 2026-12-03: **PC Parent Control** (all names in
  `agent/src/brand.rs`; service `PCParentControl`, exe `pc-parent-control.exe`).

### Rename to PC Parent Control (tag `v2-name-pcpc`)
Service `PCParentControl`, exe `pc-parent-control.exe`, folders "PC Parent Control",
guardian task "PC Parent Control Guardian", firewall rule, hosts markers, wizard/panel
titles, TOTP issuer, MCP server `pc-parent-control`. Internal prefix `pcpc`: Rust lib
`pcpc`, Docker images `pcpc-builder:dev` / `pcpc-wine:dev`, volumes `pcpc-cargo` /
`pcpc-target`, env `PCPC_CHILD_PASSWORD` / `PCPC_ASSUME_ADMIN`. The local folder stays
`claude-windows-blocker`. All suites re-run green after the rename.

### Known gaps / notes
- Not exercised anywhere yet: kill loop -> logoff, keyboard filter (see top).
- Wine limits (not our bugs): no service recovery query (verify shows FAIL there),
  schtasks /Query always succeeds, powershell.exe is a stub.
- Old v1 container `pc-blocker-server` (exited) is still on Ross's Docker.
- Possible next steps (none requested): warnings via tray icon, per-app time limits,
  several time zones per child, a "request more time" button for the child.
