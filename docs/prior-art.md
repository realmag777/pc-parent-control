# Prior art: open-source Windows parental control (researched 2026-12-03)

What existing projects do, and what is worth porting into this one. Findings come
from READMEs/docs and a few source files read on GitHub; most code was not audited.

## Projects

| Project | License | Stack | Relevance |
|---|---|---|---|
| [deresterr/vigil](https://github.com/deresterr/vigil) | MIT | Python FastAPI server in Docker + .NET 10 Windows service + WPF lock UI | Almost the same architecture as ours. Strongest source of ideas. Very new (1.0.1 on 2026-11-15, 0 stars). |
| [robertpin/WindowsParentalControl](https://github.com/robertpin/WindowsParentalControl) | MIT | .NET 8 worker service + WPF admin | Local only. Hard logoff via `WTSLogoffSession`, service recovery, clock-tamper detection. |
| [Molot-code/agent-windows](https://github.com/Molot-code/agent-windows) | Proprietary | Rust service (axum, windows crate) | Ideas only, no code reuse. Per-user firewall rule for internet blocking. |
| [rozensoftware/whip4brats](https://github.com/rozensoftware/whip4brats) | Apache-2.0 / MIT | Rust service + C++ locker + C# GUI | Unfinished; little to take. |
| [realspaceinvader/spaceprotect](https://github.com/realspaceinvader/spaceprotect) | ? | single EXE, offline | Not read in detail. |
| chuck-uz/kid-control | — | — | Repo returned 404 (private or removed). |

## Patterns to adopt

1. **Service + UI helper split (session 0 isolation).** A SYSTEM service cannot draw on the
   user's desktop. Vigil and Molot launch a UI process into the console session with
   `WTSGetActiveConsoleSessionId` → `WTSQueryUserToken` → `CreateEnvironmentBlock` →
   `CreateProcessAsUserW` on `WinSta0\Default`, and talk over a named pipe whose DACL
   restricts access; the service accepts only the PID it spawned. Our agent currently
   draws the wall itself, which only works when run as the user.
2. **Signed protocol (HMAC).** Vigil signs every request
   (`HMAC-SHA256(key, METHOD\nPATH\nTIMESTAMP\nNONCE\nsha256(body))`, ±60 s, nonce
   replay check) and every response. Gives integrity and auth even before TLS; a TLS
   reverse proxy still goes in front. Fits our HTTP-only agent build.
3. **TOTP offline unlock.** Secret pushed in the signed response, stored with DPAPI
   (LocalMachine), code checked by the agent itself when offline: ±1 step, each step
   usable once, lockout after every 3rd failure (60/300/900 s), grant capped (e.g.
   120 min) and reported to the server on reconnect. Keep our static emergency code as
   a second option (Ross wants a code he can dictate to someone).
4. **Guardian.** A SYSTEM scheduled task (boot + every 5 min) that repairs: binary hash
   (restore from backup), IFEO `Debugger` on our exe, service start type, recovery
   actions, SafeBoot keys, service not running. Repairs become tamper events for the parent.
5. **Tamper events to the parent.** Service restarted, UI killed (3 exits in 60 s →
   logoff + alert), agent silent, child became admin, failed code attempts. Expose via
   MCP `get_status` / a new `get_alerts` tool.
6. **Persistence basics.** Service recovery: restart after 10/30/60 s. Install folder ACL:
   SYSTEM full, Administrators modify, Users read+execute (Molot's "full permissions for
   users" is the anti-example). Per-user policies `DisableTaskMgr`,
   `DisableChangePassword` for the child account.
7. **Time integrity.** Durations from a monotonic clock (`GetTickCount64`), wall time
   cross-checked against the server's time header; detect clock set backwards.
8. **Child-session filter.** Only enforce in the child's session (SID from
   `WTSQueryUserToken`), not on the parent's account or the logon screen.
9. **Hard fallback.** If the wall cannot be shown or is killed repeatedly:
   `WTSLogoffSession` (robertpin) or `LockWorkStation`.
10. **Internet blocking alternative.** Molot blocks all outbound traffic for one user
    with a Windows Firewall rule (`INetFwPolicy2`, `SetLocalUserAuthorizedList` with
    SDDL `O:LSD:(A;;CC;;;<childSID>)`). Our hosts-file site blocking is bypassed by
    browsers using DNS-over-HTTPS, so it needs the browsers' DoH turned off by policy, or
    a firewall/DNS-level approach.

## Design choices to make

- **Offline behaviour.** Vigil fails closed (locks when the server is unreachable for
  > 30 s). Ours falls back to the local schedule. Keep ours unless Ross wants fail-closed.
- **Admin child.** Every project agrees: a child with admin rights can defeat user-mode
  protection; it only adds friction and detection. The child account must be standard.
- **Fork vs port.** Vigil already has the service/UI split, guardian, HMAC, TOTP and an
  installer with e2e tests, but it is three weeks old, single-maintainer, .NET + Python,
  and has no MCP and no site/app blocking. Plan: keep our Rust agent and MCP server,
  port the patterns above (MIT allows reuse with attribution).
