# PC Parent Control — screen-time control for a child's Windows PC

[![ci](https://github.com/realmag777/pc-parent-control/actions/workflows/ci.yml/badge.svg)](https://github.com/realmag777/pc-parent-control/actions/workflows/ci.yml)

A parent installs one program on the child's Windows PC, pairs it with **their own
server**, ticks a few boxes — done. From then on the parent controls the PC from a
phone-friendly web panel or through an **AI agent over MCP**.

> Parental control on the parent's own PC, in the open: the child sees the lock screen
> and knows the program is there. Same category as Microsoft Family Safety or Qustodio,
> but self-hosted and agent-friendly.

## What it does

- **Weekly schedule** (allowed hours per day, several windows a day) and a **daily limit**.
- **Remote control**: lock now, open for 30/60/120 min, add time, back to the schedule.
- **Blocks**: sites (hosts file + browser DNS-over-HTTPS turned off by policy), programs
  (DisallowRun + closing them in the child's session), the internet for the child only
  (Windows Firewall rule scoped to the child's account).
- **Lock screen** on every monitor with the parent's message and a code field: the code
  from an authenticator app (TOTP) or a permanent emergency code unlocks the PC **even
  without internet**. Warnings 5 and 1 minutes before a lock.
- **Works offline**: the PC keeps enforcing the last known rules and counts time
  locally; the server catches up when it is reachable again. Optional "lock completely
  when the server is unreachable for N minutes".
- **Tamper resistance**: LocalSystem service with restart-on-failure, runs in Safe Mode,
  a guardian task that repairs the install, the lock screen relaunched when closed and
  the session logged off if it keeps being killed, Task Manager disabled for the child,
  alerts to the parent (journal).
- **Simple install**: a three-step wizard on the child's PC; the parent's own Windows
  account is never locked.

## Screenshots

The lock screen on real Windows (taken by the CI on a GitHub `windows-latest` machine,
locked from the panel API):

![](docs/screens/wall-real-windows.png)

More states (rendered under Wine in Docker):

| Outside allowed hours, parent's message | Daily limit used up | No server, retry button |
|---|---|---|
| ![](docs/screens/wall-ru-hours.png) | ![](docs/screens/wall-ru-limit.png) | ![](docs/screens/wall-ru-offline.png) |
| **Locked by the parent (Spanish)** | **Not paired** | **Warning before a lock** |
| ![](docs/screens/wall-es-manual.png) | ![](docs/screens/wall-en-unpaired.png) | ![](docs/screens/wall-ru-warn.png) |

Setup wizard on the child's PC:

| 1. Server + code | 2. Child's account | 3. Protections | Menu when installed |
|---|---|---|---|
| ![](docs/screens/setup-connect-ru.png) | ![](docs/screens/setup-account-ru.png) | ![](docs/screens/setup-options-ru.png) | ![](docs/screens/setup-menu-ru.png) |

Parent's panel:

| Now (phone) | Locked from the panel | Weekly schedule | Adding a computer |
|---|---|---|---|
| ![](docs/screens/panel-now-phone.jpg) | ![](docs/screens/panel-locked.jpg) | ![](docs/screens/panel-schedule.jpg) | ![](docs/screens/panel-add-computer.jpg) |

## How it fits together

```
 parent's phone ──HTTPS──► server (VPS, Docker)  ◄──HTTPS, HMAC-signed── pc-parent-control.exe (service, SYSTEM)
 AI agent ── MCP (stdio) ──► admin API             panel, journal, SQLite        │ named pipe (SYSTEM-owned)
                                                                                 ▼
                                                                lock screen in the child's session
```

| Part | Tech | Where |
|---|---|---|
| `agent/` — `pc-parent-control.exe`: service, lock screen, setup wizard, guardian | Rust; all logic in a platform-independent core | child's PC |
| `server/` — device API, admin API, panel, journal | Node 24, **no npm dependencies** (`node:sqlite`, `node:http`) | parent's VPS |
| `server/src/mcp.js` — 12 tools for an AI agent | MCP SDK | wherever the agent runs |

## Deploy

[DEPLOY.md](DEPLOY.md): server with Docker + Caddy (HTTPS), first run of the panel,
installing on the child's PC, MCP setup, known limits. Releases are built with
`bash tools/release.sh` into `out/deploy-pc-parent-control/deploy-<version>/`.

## For developers and AI coding agents

Read in this order:

1. [CLAUDE.md](CLAUDE.md) — rules (never run the program on a PC someone uses; all builds
   and tests in Docker), repository layout, every build/test command.
2. [PROGRESS.md](PROGRESS.md) — what is done, what is verified and how, open questions.
3. [docs/design.md](docs/design.md) — architecture, decision order, what differs from vigil.
4. `docs/vigil-port/` — detailed notes on how vigil implements each part (service,
   installer/guardian, server/panel/lock UI) that this project ported.

Tests, all without touching a real PC in use:

| Layer | How |
|---|---|
| Rust core (decisions, TOTP, signing, offline unlock, usage) | `cargo test` in the builder image |
| Server API | `node --test` |
| Shared rules | `shared/decision-vectors.json` must pass in Rust **and** Node |
| End to end | `e2e/docker-compose.yml`: server + the real core as a Linux "sim" PC + scenario runner |
| Windows exe | Wine 10 in Docker: self-test, screenshots, install as a real Windows service against the real server |
| MCP | the official MCP client against a stand (`e2e/mcp-test.mjs`) |
| Real Windows | GitHub Actions `windows-latest` (`e2e/windows-e2e.ps1`): install, wall screenshot, guardian, firewall rule, uninstall |

## Credits

Many ideas — the service/lock-screen split, the signed protocol, offline TOTP unlock,
the guardian task and installer details — come from
[vigil](https://github.com/deresterr/vigil) by deresterr (MIT; notice in
`docs/vigil-port/LICENSE-vigil.txt`). This is an independent implementation in Rust and
Node; `docs/design.md` lists what is done differently.

## License

MIT © 2026 Rostislav Sofronov (realmag777). See [LICENSE](LICENSE).
