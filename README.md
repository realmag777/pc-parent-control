# Blocker — parental screen-time control for Windows

A parent installs one program on the child's Windows PC, pairs it with their own
server, ticks a few boxes — done. Then:

- **Weekly schedule** (allowed hours per day) and a **daily limit**.
- **Remote control** from a web panel (phone-friendly) or an **AI agent over MCP**:
  lock now, open for an hour, add time, block sites and programs, turn the internet
  off for the child.
- **A lock screen** with the parent's message and a code field: the code from an
  authenticator app or a permanent emergency code unlocks the PC **even without
  internet**.
- **Keeps working offline**: the PC enforces the last known rules and counts time
  locally; the server catches up when it is back.
- **Tamper resistance and alerts**: a SYSTEM service, a guardian task that repairs the
  install, restart-on-failure, Safe Mode, the lock screen relaunched if closed (and the
  session logged off if it keeps being killed), alerts to the parent.

Screenshots (rendered under Wine in CI): `docs/screens/`.

## Parts

| Part | Tech |
|---|---|
| `agent/` — `blocker.exe` (service, lock screen, setup wizard, guardian) | Rust, Win32; core logic platform-independent |
| `server/` — API, panel, journal | Node 24, no npm dependencies (`node:sqlite`) |
| `server/src/mcp.js` — tools for an AI agent | MCP SDK |

How to deploy: [DEPLOY.md](DEPLOY.md). Design and decisions: [docs/design.md](docs/design.md).
Development commands and rules: [CLAUDE.md](CLAUDE.md). Progress: [PROGRESS.md](PROGRESS.md).

## Testing

Everything is tested without touching a real PC in use: Rust unit tests and the
`sim` agent end to end in Docker, the Windows exe under Wine (self-test, screenshots,
install as a real Windows service against the real server), and a real Windows run on
a disposable GitHub Actions runner (`.github/workflows/ci.yml`).

## Credits

Many ideas — the service/lock-screen split, signed protocol, offline TOTP unlock,
guardian task, installer details — come from [vigil](https://github.com/deresterr/vigil)
by deresterr (MIT, see `docs/vigil-port/LICENSE-vigil.txt`). This is an independent
implementation in Rust and Node; `docs/design.md` lists what we do differently.
