# Vigil port spec: service mechanics (from deresterr/vigil, MIT, read 2026-12-03)

Read-only review. Nothing was run or modified. All paths below are relative to `D:/projects/_claude/claude-windows-blocker/quarantine/vigil-main/client/`.

## 1. Main loop (`watchdog/Worker.cs`)

**Tick order (`TickAsync`):**
1. `_ui.EnsureRunningAsync`: the UI is brought up first, whether or not the server answers.
2. `SessionDetector.DetectActiveSession()`.
3. Build the request (`BuildRequest`). `user_active = session_active`; there is no idle detection (D16).
4. `SendHeartbeatAsync`.
   - **On success:** `_lastSuccessMs = MonotonicMs`, `_failedAttempts = 0`, `_keyRejected = _networkDown = false`, `_offline.OnServerReachable(req.OfflineGrants)`. If `response.totp_secret` is non-empty, save it.
   - **On failure:** the filter is `when (!ct.IsCancellationRequested)`, never on exception type, because an HttpClient timeout is a `TaskCanceledException` (bug #31). Then `_failedAttempts++`, `_keyRejected = ex is KeyRejectedException`, `_networkDown = OutageLog.IsNoNetwork(ex)`.
5. If OK: when not locked and `next_check_seconds > 0`, set `adaptive = clamp(next_check_seconds, 5, 60)`, then `ApplyResponseAsync`. Otherwise `FailClosedIfOverdueAsync`.

**Outer loop (`ExecuteAsync`):**
- A tick that throws is logged, and `FailClosedIfOverdueAsync` still runs, so no exception path skips fail-closed.
- Wait: `_retrySignal.WaitAsync(interval)`. The signal is a `SemaphoreSlim(0,1)`; `WakeUp()` releases it and swallows `SemaphoreFullException`.
- Interval is 1 s when `_ui.IsLocked` (`_locked && _uiSession != null`). Otherwise it is adaptive: default 5 s, 5–60 s from the server (the server sends 30 s while nobody is logged on).

**Things that wake the loop early:**
- SCM `SessionLogon` (`VigilServiceLifetime.SessionLoggedOn`).
- `NetworkChange.NetworkAddressChanged`, only while `_failedAttempts > 0`.
- Pipe messages `retry_now`, and `pause_toggle` after it completes.
- An offline TOTP success.

**Fail-closed (`FailClosedIfOverdueAsync`):**
- `overdue = _lastSuccessMs == null || (MonotonicMs - _lastSuccessMs)/1000 > 30`.
- `GraceSeconds = 30`. There is no grace after service start or logon (D27).
- If overdue and an offline grant is active: dismiss (only if `_offlineLocked`) and set `_offlineLocked = false`.
- Else if overdue:
  - Set `_offlineLocked = true`.
  - Lock with reason `"device_unpaired"` if `_keyRejected`, else `"network_down"` if `_networkDown`, else `"server_unreachable"`.
  - `ShowTotpField = _offline.HasSecret`, `ShowRetryButton = true`, `MinutesRemaining = 0`, `CurrentTimeDisplay = ServerClock.LocalNow "HH:mm"`.
  - The reason only changes the message, never the decision.

**`ApplyResponseAsync`:**
- Sets `_offlineLocked = false`.
- If `lock_required`, calls `EnsureLockedAsync` with `lock_reason ?? "unknown"`, the `ui_state` fields, and `ShowRetryButton = false`.
- Otherwise calls `DismissAsync` and then `SendTrayStateAsync(minutes_remaining)`.

**`StopAsync`:** POSTs `/v1/goodbye {instance_id, reason}` with a 3 s timeout. `reason = "shutdown"` if the SCM sent SHUTDOWN, else `"service_stop"`. A `KeyRejectedException` here is logged as Information only.

**Telemetry:**
- `instance_id = Guid.NewGuid().ToString("N")` per process.
- `awake_ms` and `awake_ms_at_start` come from `QueryUnbiasedInterruptTime`.
- `failed_attempts` is the current failure streak.

**Other timeouts:** HTTP 10 s; `pause_toggle` from the tray 8 s; tamper event 5 s; guardian report 10 s each; UI connect 10 s; process kill wait 2000 ms.

**Service host (`VigilServiceLifetime.cs`):**
- `CanShutdown = true` and `CanHandleSessionChangeEvent = true` (STOP is accepted implicitly).
- Rust equivalent: `ServiceControlAccept::STOP | SHUTDOWN | SESSION_CHANGE`.
- `OnShutdown` sets a static `_systemShutdown` flag.
- `OnSessionChange`: a `SessionLogoff` records `Logoffs[sessionId] = MonotonicMs` (dictionary, never pruned); a `SessionLogon` fires `SessionLoggedOn`.
- `SessionEndedSince(sid, sinceMs) = _systemShutdown || Logoffs[sid] >= sinceMs`.

**Startup (`Program.cs`):**
- A missing or invalid `vigil.toml` or `signing.dat` makes the service throw and never run. This is effectively fail-open; see §8.
- Service name `vigil_watchdog`.
- Service DACL (`shared/VigilLayout.cs` `ServiceSddl`, verbatim): `D:(A;;CCLCSWRPLOCRRC;;;BA)(A;;CCLCSWRPLOCRRC;;;IU)(A;;CCLCSWRPLOCRRC;;;SU)(A;;GA;;;SY)`. Admins cannot stop or delete the service; that goes through a one-off SYSTEM task.
- Recovery: restart ×3 after 60 000 ms, failure count reset after 86 400 s.
- SafeBoot keys `HKLM\SYSTEM\CurrentControlSet\Control\SafeBoot\{Minimal,Network}\vigil_watchdog`.

## 2. Launching the lock UI (`watchdog/Ui/UiProcessLauncher.cs:Launch`, `Native/Win32.cs`)

**Call sequence:**
1. `Kill()` the tracked process, then `KillOrphans(sessionId)`: every process named `vigil_ui` whose `SessionId == target` is terminated (wait 2000 ms each).
2. `WTSQueryUserToken(sessionId, &tok)`. For a UAC admin this gives the filtered (non-elevated) token.
3. `DuplicateTokenEx(tok, TOKEN_ASSIGN_PRIMARY|TOKEN_DUPLICATE|TOKEN_QUERY|TOKEN_ADJUST_DEFAULT (0x008B), NULL, SecurityImpersonation=2, TokenPrimary=1, &primary)`.
4. Environment: **`CreateEnvironmentBlock` is deliberately NOT used** (D24), because it reads `HKCU\Environment`, which the child can write (`DOTNET_STARTUP_HOOKS`, profilers). Instead `EnvironmentBlock(profile)` builds the block:
   - System variables are copied from the service's own environment: `SystemRoot, windir, SystemDrive, ComSpec, PATH, PATHEXT, ProgramData, ALLUSERSPROFILE, PUBLIC, ProgramFiles, ProgramFiles(x86), ProgramW6432, CommonProgramFiles, CommonProgramFiles(x86), CommonProgramW6432, NUMBER_OF_PROCESSORS, OS, PROCESSOR_ARCHITECTURE, PROCESSOR_IDENTIFIER, PROCESSOR_LEVEL, PROCESSOR_REVISION`.
   - Profile variables come from `GetUserProfileDirectoryW(primary)` (ProfileList): `USERPROFILE=<p>`, `APPDATA=<p>\AppData\Roaming`, `LOCALAPPDATA=<p>\AppData\Local`, `TEMP=TMP=<p>\AppData\Local\Temp`.
   - Plus `DOTNET_EnableDiagnostics=0`.
   - Sorted case-insensitively, each entry `NAME=value\0`, with a final `\0`, in UTF-16.
5. Security attributes from SDDL via `ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, SDDL_REVISION_1)`, `bInheritHandle = 0`:
   - Process (verbatim): `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x121410;;;AU)(A;;0x121410;;;OW)`. `0x121410` = READ_CONTROL | SYNCHRONIZE | PROCESS_QUERY_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ.
   - Thread (verbatim): `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x120800;;;AU)(A;;0x120800;;;OW)`. `0x120800` = READ_CONTROL | SYNCHRONIZE | THREAD_QUERY_LIMITED_INFORMATION.
   - OW (OWNER RIGHTS) caps the owner's implicit WRITE_DAC and READ_CONTROL, so the user cannot rewrite the DACL. The user gets no TERMINATE, SUSPEND or WRITE_DAC. BA and SeDebug can still kill it.
6. `STARTUPINFOW { cb, lpDesktop = L"WinSta0\\Default" }`; nothing else is set (no `dwFlags`/`wShowWindow`).
7. `CreateProcessAsUserW(primary, lpApplicationName = fullExePath, lpCommandLine = NULL, processSA, threadSA, bInheritHandles = FALSE, NORMAL_PRIORITY_CLASS|CREATE_UNICODE_ENVIRONMENT (0x20|0x400), envBlock, cwd = exe dir, &si, &pi)`.
8. Close `hThread`; keep `hProcess` and the PID. Free the security descriptors with `LocalFree`. Close both tokens.

**UI side constraint:** because of this DACL, the UI must never open its own process by PID; use pseudo-handles.

**Respawn and kill loop (`watchdog/Ui/UiManager.cs`):**

Constants: `KillsBeforeLogoff = 3`, `KillWindow = 60 s`, `ConnectTimeout = 10 s`, `ExitSettle = 10 s`, `LogoffBeforeExit = 30 s`. All are measured on `MonotonicMs`.

`EnsureRunningAsync`:
- No child session: `ForgetProcess()` (clears `_expectedRunning`, both exit lists and `_uiSession`) and return false.
- New session id: `ForgetProcess()`.
- Else, if `_expectedRunning && !IsRunning`: append `now` to `_pendingExits` (respawn right away, judge later).
- `JudgeExitsAsync`:
  - If `SessionEndedSince(sid, pendingExits[0] - 30000)`, clear the pending exits: the session was ending, not a kill.
  - Otherwise, exits older than 10 s move into `_unexpectedExits`. Entries more than 60 s before the newest settled exit are dropped.
  - If the count is ≥ 3: `ForgetProcess()`, `WTSLogoffSession(WTS_CURRENT_SERVER_HANDLE=0, sid, bWait=FALSE)`, then POST `/v1/tamper_event {type:"lockscreen_killed", kills, window_seconds:60, logged_off}` (5 s timeout, best effort).
- If already running and the pipe is connected, return true.
- Otherwise `SpawnAndConnectAsync`, then re-send the cached `set_state` (if locked) and `tray_state`. A new UI starts unlocked.

`SpawnAndConnectAsync`:
- Creates the pipe and starts waiting before the launch; the PID is delivered through a `TaskCompletionSource`.
- `_expectedRunning = true` immediately after spawn, so a kill before the connect still counts.
- Waits on `WhenAny(connect, processExit, Delay(10 s))`.
  - Exit before connect: counted on the next tick.
  - Timeout or failed peer check: our own kill with `_expectedRunning = false`, which is not counted as tamper.
- Spawn errors are logged once per distinct message.

`Dispose` (service stop): send `exit`, poll `IsRunning` for up to 1 s every 100 ms, then `Kill`.

`IsRunning` uses `Process.GetProcessById(pid)`. That is PID-reuse prone; use `WaitForSingleObject(hProcess, 0)` instead.

## 3. Named pipe (`watchdog/Ui/NamedPipeIpcServer.cs`, `shared/IpcMessages.cs`)

**Pipe parameters:**
- Name `\\.\pipe\VigilUI`; InOut; `maxInstances = 1`; byte mode; overlapped; in/out buffers 4096.
- It is recreated for every spawn: `DisconnectAsync` disposes it, then it is created again.

**DACL:** built with `PipeSecurity`, not an SDDL string. Derived equivalent: `D:(A;;0x1F019F;;;SY)(A;;0x1F019F;;;BA)(A;;0x12019B;;;AU)`, i.e. FullControl for SY and BA, ReadWrite|Synchronize for AU. The PID check, not the DACL, is what keeps other programs out.

**Client verification:**
- After `ConnectNamedPipe`, wait for the spawned PID, then `GetNamedPipeClientProcessId(hPipe, &pid)`.
- A mismatch means disconnect, dispose and throw `UnauthorizedAccessException`; the UI is then killed and respawned on the next tick.

**Framing:**
- UTF-8 JSON (`DefaultIgnoreCondition = WhenWritingNull`, no indentation) followed by `\n`.
- Writes are serialized by a semaphore; one reader task reads 4096-byte chunks and splits on `\n`.
- If a line exceeds 65 536 bytes, the buffer is dropped.
- Unknown or malformed lines are logged and ignored. EOF or an `IOException` ends the reader.

**Messages, verbatim. Watchdog to UI:**
- `set_state`: `lock_reason` (string, default `"limit"`), `show_totp_field` (bool), `show_resume_button` (bool), `show_retry_button` (bool), `minutes_remaining` (int), `current_time_display` (string?), `night_end_local` (string? `"HH:mm"`)
- `unlock`: no fields
- `tray_state`: `minutes_remaining` (int; 0 = no limit)
- `exit`: no fields
- `totp_response`: `ok` (bool), `mode` (string?), `minutes` (int?), `until_local` (string? `"yyyy-MM-dd HH:mm"`), `reason` (string?), `lockout_seconds_remaining` (int?)

**Messages, verbatim. UI to watchdog:**
- `totp_attempt`: `code` (string), `minutes` (int)
- `retry_now`: no fields
- `resume_from_pause`: no fields
- `pause_toggle`: no fields

Only codes cross the pipe, never sentences (D21). Lock reasons are `limit|night|manual|pause` from the server, plus the local `server_unreachable|network_down|device_unpaired`.

**UI behaviour (for reference):**
- Quits if its connect fails.
- Quits 30 s after losing the pipe while unlocked.
- While locked, keeps the overlay until a new watchdog replaces it.
- Waits 30 s for a TOTP answer.

## 4. Sessions, child SID, clocks, admin check

**`Detection/SessionDetector.cs`:**
- `ActiveSession()`: `WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1)`; skip session 0; return the **first** session with state `WTSActive` (0).
- `WTSConnected` (the logon screen with nobody signed in) is deliberately excluded; counting it was bug #87.
- `DetectActiveSession()`:
  - If `child_sid` is null, every active session is the child's.
  - Otherwise `UserSidOf(session)`: `WTSQueryUserToken`, then the token user SID string.
  - A null SID (the token could not be read) is treated as the child's (fail-closed).
  - A SID match is the child's session (compared case-insensitively).
  - Any other SID returns `(false, null)`: no time, no lock, no UI, even when the server is offline. This is logged once per SID.

**Clocks:**
- `Server/ServerClock.cs`:
  - `MonotonicMs = Environment.TickCount64` (GetTickCount64, which counts sleep). It is used for every duration: grace, kill window, offline grant and lockout, the admin-check cache, the outage log.
  - `UtcNow = DateTime.UtcNow + _offsetMs`.
  - `Observe(serverUnixMs)`: `offset = serverMs - pcNowMs`. It is overwritten on every response that carries the header, signed or not, with no RTT correction. It is logged when it moves by more than 30 000 ms. The offset is 0 at each service start.
- `Detection/AwakeClock.cs`: `QueryUnbiasedInterruptTime / 10_000` (excludes sleep). Telemetry only; the server compares awake gaps with wall-clock gaps to tell sleep from suspension or kill.

**Clock tamper handling:**
- The wall clock is never used for decisions (bug #92: a clock set back gave a negative "time since success", which meant no lock).
- `current_time_utc` in the heartbeat is the raw PC clock (`yyyy-MM-ddTHH:mm:ss.fffZ`), so the server can journal drift (> 180 s).
- The request `X-Timestamp`, the offline TOTP check and the lock-screen clock all use `ServerClock.UtcNow`.

**`Detection/ChildAdminCheck.cs` + `shared/LocalAdmins.cs`:**
- SID = `child_sid`, or else the active session's SID.
- At most once per 60 000 ms (monotonic). If there is no SID, return the last value.
- Group name from `S-1-5-32-544` → `LookupAccountSid` (localized), domain prefix stripped.
- `NetLocalGroupGetMembers(NULL, group, level 0, MAX_PREFERRED_LENGTH)`; compare each `PSID` string, direct members only.
- Read failure returns null and the last value is kept. Sent as `child_admin` (bool?).

## 5. Secrets at rest

All files live in `C:\ProgramData\Vigil\` (`shared/VigilLayout.cs`):

| File | Contents | Protection |
|---|---|---|
| `vigil.toml` | `server_url`, optional `child_sid` | plain text, see parser note |
| `signing.dat` | device HMAC key | `CryptProtectData`, LocalMachine scope (`CRYPTPROTECT_LOCAL_MACHINE`), entropy = UTF-8 `"Vigil-SigningKey-v1"`; written by setup, read once at start (`Configuration/DpapiKeyStore.cs`) |
| `totp.dat` | Base32 TOTP secret | LocalMachine, entropy `"Vigil-Totp-v1"`; written by the watchdog when the server sends `totp_secret` (`Configuration/TotpSecretStore.cs`) |
| `guardian.dat` | SHA-256 of the watchdog exe | LocalMachine, no entropy |

- `vigil.toml` parsing: each line must match `^\s*([A-Za-z_][A-Za-z0-9_-]*)\s*=\s*"((?:[^"\\]|\\["\\])*)"\s*(?:#.*)?$`; any other non-comment line refuses the file. `server_url` must be an absolute URI and is right-trimmed of `/`.
- `totp.dat`: an unreadable file is treated as "no secret". The write is not atomic.
- Fingerprint `totp_fp` = `lowercase(hex(SHA256(utf8(secret))))[0..16]`, or `""` when there is no secret.

**ACLs (`shared/FileAcls.cs`):**
- Secrets: protected DACL with SY FullControl and BA Read. SDDL equivalent: `D:P(A;;FA;;;SY)(A;;FR;;;BA)`.
- `WriteSecret` creates the file with that DACL already in place (`FileMode.Create` + `FileSecurity`) and then re-applies it. Bug #120: writing first under the inherited ACL left the blob readable by Authenticated Users, and LocalMachine DPAPI with public entropy decrypts in any local process.
- Folder: protected, inheritable (CI|OI), SY FullControl, BA Modify, AU ReadAndExecute. SDDL equivalent: `D:P(A;OICI;FA;;;SY)(A;OICI;0x1301BF;;;BA)(A;OICI;0x1200A9;;;AU)`.

## 6. Request signing (`Server/HeartbeatClient.cs`)

**Request:**
- `nonce = base64url_nopad(random 16 bytes)`.
- `ts = ServerClock.UtcNow` as Unix milliseconds, decimal string.
- `body` = the exact wire bytes: snake_case JSON, nulls omitted.
- `canonical = "POST\n" + "/v1/<route>" + "\n" + ts + "\n" + nonce + "\n" + lowerhex(SHA256(body))`, UTF-8.
- Headers:
  - `X-Signature: base64(HMAC_SHA256(key, canonical))`
  - `X-Nonce: <nonce>`
  - `X-Timestamp: <ts>`
  - `Content-Type: application/json; charset=utf-8`
- The signed path has a leading slash and no proxy prefix.

**HTTP settings:** no redirects, no proxy, 10 s timeout, 64 KB response cap, pooled idle timeout 30 s (bug: a stale keep-alive connection gave a 10054 reset).

**Response handling:**
1. Read `X-Server-Time` first (digits only) and call `Observe`.
2. A non-2xx status other than 401/429 is an error.
3. Missing `X-Signature`:
   - A 401 body `{"detail":"invalid_signature"}` → `KeyRejectedException` (lock message `device_unpaired`).
   - `timestamp_too_old` or `timestamp_in_future` → `TimestampRejectedException`, and the request is **sent again once** with a fresh nonce and the corrected clock.
   - Anything else is an error.
4. Verify `HMAC_SHA256(key, ascii(nonce) + responseBody)` against the base64 header with a constant-time compare. A mismatch is treated like "unreachable".
5. Signed 401/429 bodies are valid answers (TOTP `invalid_code` / `lockout`).

**Server window:** age ≤ 60 s, at most 5 s in the future, nonces single-use. Endpoints: `/v1/heartbeat`, `goodbye`, `totp_attempt`, `pause_toggle` (`{"paused":bool}` or `{}`), `tamper_event`.

**Heartbeat request fields:** `session_active, user_active, current_time_utc, client_version?, child_admin?, instance_id, awake_ms, awake_ms_at_start, failed_attempts, totp_fp, offline_grants?[{at_utc, minutes, step}]`.

**Heartbeat response fields:** `lock_required, lock_reason?, minutes_remaining, next_check_seconds (default 5), ui_state?{show_totp_field, show_resume_button, current_time_display, night_end_local}, totp_secret?` (only when the fingerprint differs).

## 7. Offline unlock (`Offline/OfflineUnlock.cs`)

**Parameters:**
- RFC 6238 with pyotp defaults: HMAC-SHA1, 6 digits, 30 s period, Base32 secret (trimmed, `=` stripped, upper-cased, spaces removed).
- Window ±1 step.
- Used only while `_offlineLocked` (our own fail-closed lock); otherwise the code is forwarded to `/v1/totp_attempt`.

**Pseudo-code:**
```
TryUnlock(code, minutesReq):
  if no secret: return {ok:false, reason:"offline_not_configured"}
  lock:
    nowMs = Monotonic
    if nowMs < lockedUntilMs:
      return {false, "lockout", lockout_seconds_remaining = ceil((lockedUntilMs - nowMs)/1000)}
    cur = floor(ServerClock.UtcNow.unix / 30)
    step = first s in [cur-1, cur, cur+1] with ConstEq(HOTP(key, s), code)   # code must be exactly 6 ASCII digits
    if step == null or step <= lastStep:          # replay counts as a failure; lastStep starts at 0
      failures++
      if failures % 3 == 0:
        lockout = [60, 300, 900][min(failures/3, 3) - 1]
        lockedUntilMs = nowMs + lockout*1000
      return {false, "invalid_code", lockout_seconds_remaining = lockout or null}
    minutes = clamp(minutesReq, 1, 120); lastStep = step; failures = 0
    grantUntilMs = nowMs + minutes*60000
    pending.add({at_utc: ServerClock.UtcNow "yyyy-MM-ddTHH:mm:ssZ", minutes, step})
    return {ok:true, mode:"offline_unlock", minutes}
```

**HOTP:** `HMAC-SHA1(key, BE64(counter))`, `o = h[19] & 0xF`, `bin = (h[o]&0x7F)<<24 | h[o+1]<<16 | h[o+2]<<8 | h[o+3]`, result `bin % 10^6` zero-padded to 6.

**Grant lifecycle and reporting:**
- `IsGrantActive` = `Monotonic < grantUntil`. A success calls `WakeUp()`, and the next tick dismisses the lock.
- Grants are reported as `offline_grants` in every heartbeat until one succeeds. On success, the reported entries are removed (record equality) and `grantUntil = null`: the grant ends and the server's state decides from then on.
- The server journals `offline_unlock` and burns the step, but at most to its current step + 1, so a forged far-future step cannot DoS later codes.
- State (`lastStep`, `failures`, lockout, pending grants) is **in memory only**.

## 8. Fixed bugs and pitfalls not to repeat

- **#31:** do not filter on cancellation exception types. HTTP timeouts must reach fail-closed; filter on our own stop token.
- **#92:** never use the wall clock for durations. Monotonic clock (counting sleep) for durations; server-corrected time for timestamps and TOTP.
- **#132:** a PC clock a few seconds ahead got requests rejected at start. Fix: retry once with `X-Server-Time`. Also no redirects (a 301 turned POST into GET), no system proxy, and cap the response size before checking the signature.
- **#87:** `WTSConnected` is the logon screen, not a user session; use `WTSActive` only. Wake the loop on logon (it used to wait up to 60 s).
- **Logoff/shutdown looks like a kill:** Windows closes the UI before the service hears about it. Respawn at once, judge after 10 s, and accept an SCM logoff up to 30 s before the exit. Without this, 1 s ticks produced 3 exits and a false `lockscreen_killed`.
- **#120:** secrets must get their restricted ACL at creation. Separately, `#120` also covers lock windows: size and place them in pixels via `SetWindowPos`, not DIPs, and strip `WS_SYSMENU`.
- **D24:** no `CreateEnvironmentBlock`, a fixed environment list, no runtime-extracted DLLs in the child's `%TEMP%`.
- **#128:** one Event Log warning after 30 s of continuous failure and one entry on recovery (`OutageLog`), not one per tick. "No network" (`NetworkUnreachable`/`NetworkDown`, or `HostNotFound`/`TryAgain`/`NoData` with no interface up) changes only the message.
- **Tray `pause_toggle` vs "I'm back":** "I'm back" must send the target state `paused:false`, not a toggle (a double click restarted the pause).
- **Server:** the `/v1` nonce insert on its own connection deadlocked against the panel's lock (#123).

**Weaknesses in their code to avoid in our port:**
- **(a) Pipe squatting.** The pipe is recreated per spawn with no `FILE_FLAG_FIRST_PIPE_INSTANCE`, and the UI never checks the server end (`NamedPipeIpcClient.cs` has no `GetNamedPipeServerProcessId` or SID check). A standard user who pre-creates `\\.\pipe\VigilUI` could make every spawn fail and keep the overlay off. Our port should create the pipe once at service start with `FILE_FLAG_FIRST_PIPE_INSTANCE`, and the UI should verify the server is SYSTEM or the service PID.
- **(b) `IsRunning` by PID.** PID reuse; wait on the process handle instead.
- **(c) Volatile offline state.** `lastStep`, failures, lockout and pending grants are lost on a service restart (replay or lockout reset, lost journal entries). Persist them DPAPI-protected.
- **(d) Unsigned `X-Server-Time` feeds the offline TOTP check.** A spoofed server could shift time so that a previously observed code validates. Accept the offset only from signed responses, or cap how far it can move.
- **(e) Missing config or key means the service never runs (fail-open).** Our port should still lock if config or key cannot load.
- **(f)** `WTSEnumerateSessions` returns the first active session only (multi-session/RDP is ignored).
- **(g)** The Logoffs dictionary is never pruned (harmless).

## 9. Suspicious content

No hidden or encoded injections and no attempts to redirect an agent were found in the code. A grep for typical injection phrases across the tree hit only ordinary references. The following AI-directed content was treated as data and **not followed**:

- **`CLAUDE.md`** ("notes for Claude") is a full instruction file for an AI agent:
  - Style directives: "Be direct, skip basics, fix root causes…".
  - Workflow orders: push branches and read CI, force-push with `--force-with-lease`, delete CI artifacts, fix GHCR package settings.
  - An instruction to commit under a specific third-party identity: `-c user.name=Derester -c user.email=351725681+deresterr@users.noreply.github.com`.
  - Rules to "ask first" before changing invariants.
  - It looks benign (the upstream project's own dev notes) but is addressed to an AI.
- **`CONTRIBUTING.md:56`** describes `CLAUDE.md` as working notes for AI-assisted development.
- **`.github/pull_request_template.md:19`** asks that `CLAUDE.md` be updated.
