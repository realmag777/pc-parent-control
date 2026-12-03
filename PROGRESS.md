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

### Next: Phase B — Windows service + lock wall
`agent/src/platform/windows/`: service (windows-service crate), session detection with
child SID, UI launch into the session (`WTSQueryUserToken` → `DuplicateTokenEx` →
`CreateProcessAsUserW`, fixed env block, process/thread DACLs from
`docs/vigil-port/service.md`), named pipe (FIRST_PIPE_INSTANCE, PID check both ways),
kill loop → `WTSLogoffSession`, DPAPI store, lock wall per monitor (code field, retry
button, warnings), keyboard hook list, topmost enforcer, taskbar hide/restore.
Test: cross-compile + Wine smoke in Docker; real Windows later on CI.

### Known gaps / notes
- `server/src/mcp.js` still targets the v1 API — rewrite in phase E.
- `DEPLOY.md` is the v1 guide — replaced in phase G.
- Old v1 container `pc-blocker-server` (exited) is still on Ross's Docker.
- SBE containers `sbe-mariadb`, `sbe-redis` were stopped for our tests
  (`quarantine/stopped-containers.txt`); start them again when done:
  `docker start sbe-mariadb sbe-redis`.
