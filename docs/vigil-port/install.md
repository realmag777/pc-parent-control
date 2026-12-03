# Vigil port spec: install, pairing, guardian (from deresterr/vigil, MIT, read 2026-12-03)

Everything below was read from the quarantined code. Nothing was run, built or modified. Paths are relative to `D:/projects/_claude/claude-windows-blocker/quarantine/vigil-main/`. Sections 1–7 describe what the code does. Notes marked "(port note)" are my own observations.

## 1. Wizard UX
Entry is `client/setup/Program.cs`:
- The exe is `requireAdministrator` (`app.manifest`), so UAC prompts before anything runs.
- `vigil_setup.exe guardian` → `Guardian.Run()`: no console, no log.
- With `-Mode` → parameter mode.
- With no args and stdin/stdout redirected → prints usage, exit 2.
- Otherwise `Screens/App.Run`: if `Installer.IsInstalled()` (the service exists or the folder exists) → `MainMenu`, else → `Wizard`.
- Every run writes a log to `%TEMP%\vigil_setup_<time>.log`.

**Auto-detected before any question** (`Wizard.Run`):
- The package payload is present (`Package.OfThisProgram`). If not, a fail screen.
- Interactive accounts (`Accounts.Interactive`):
  - HKLM `...\ProfileList` entries `S-1-5-21-*`;
  - minus RIDs 500/501/503/504 and disabled local accounts (e.g. `defaultuser0`);
  - must have an NTUSER.DAT;
  - always matched by SID, never by name.
- Admin status (`LocalAdmins.Contains`: `NetLocalGroupGetMembers` on the S-1-5-32-544 group, name translated from the SID).
- The current user (`LocalAccounts.Current`).
- Whether the parent has a blank password (`LocalAccounts.HasBlankPassword`):
  - `LogonUserW(user, ".", "", INTERACTIVE)`: success or error 1327 means blank.
  - Asked at most once, because each try counts toward the lockout threshold.
- Auto-logon user (HKLM `SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon` `AutoAdminLogon=="1"` → `DefaultUserName`).

**Steps in order** (the step count N adapts):
1. **Server address** (`App.AskServer`):
   - Help text plus "e.g. 192.168.1.5 or http://192.168.1.5:8088".
   - `Pairing.NormalizeUrl` adds `http://` and port `:8088` if missing, and trims a trailing `/`.
   - `GET <url>/health` with a 6 s timeout, behind a spinner. It loops until 200; a 3xx shows "use <Location> instead".
2. **Pairing code** (`App.AskCode`): 8 digits typed as `1234 5678`, normalized to digits only. Only the format is checked here: the code is not sent yet. Hint: "8 digits, valid 10 minutes".
3. **Account** (`Wizard`):
   - **One admin account, no `-ChildUsername`**: menu `[1] Create an account for the child (recommended)` / `[2] Keep one account` / `[0] Cancel`.
     - Choosing 2 shows a limits screen (`[1] I understand` / `[2] Back` / `[0] Cancel`).
     - Choosing 1 → step 4: child name (`LocalAccounts.NameProblem`: 1–20 chars, none of `"/\[]:;|=,+*?<>@`, no control chars, not only dots/spaces, not an existing name), then an optional password (asked twice if non-empty). An empty name goes back.
     - Step 5, only if the parent's password is blank: a required new password, typed twice, with a warning that auto-logon will be turned off.
   - **Several accounts**: pick the child's account from a list (`App.AskAccount`). If it is a standard account and the parent's password is blank, the parent-password step follows.
   - **One account / `-ChildUsername` given**: no question.
4. **Summary**: server, account, version and a bullet list of what will be done. "Nothing has been changed so far." Menu `[1] Install` / `[2] Edit` (restart with the URL prefilled) / `[0] Cancel`.
5. **Install** (`App.PairAndApply`):
   - Pair first. A wrong or expired code (404/401) asks for the code again, with the system untouched.
   - Server unreachable → `[1] Retry` / `[2] Other server` / `[0] Cancel`.
   - Then the install steps view, then a short verify table, then "Switch user to <child>". Enter goes to the menu.

**Minimum-input happy path**, typical PC (one admin account that already has a password): address ⏎, code ⏎, `1` (new child account), name ⏎, empty password ⏎, `1` Install. About 6 inputs. A blank parent password adds two password entries.

**Parameter mode** (`Cli.cs`, `Program.cs:RunMode`):
- Usage: `-Mode install|reinstall|update|update-config|uninstall|verify -ServerUrl -PairingCode [-ChildUsername | -CreateChildAccount] [-DisableWinRE] [-NoUserPolicies]`.
- Passwords come only from environment variables: `VIGIL_CHILD_PASSWORD`, `VIGIL_PARENT_PASSWORD`.
- Order: health check → resolve the account, validate the name and get the parent password from env (before pairing, so a mistake does not burn the code) → `Pair` → `Install`.
- `reinstall` = Pair → Uninstall → Install.
- Exit codes: 0 ok, 1 fail, 2 bad args, 3 key script ran out.

**Menu** (`MainMenu.cs`):
- Header: installed vs package version, server address and whether it answers, service state, key present, child account.
- Items: Verify · Update / Repair / Downgrade (keeps the key; without a key it asks for a code) · Change server (`UpdateConfig(url, null)`) · Re-pair (code → `UpdateConfig(url, key)`, or a full Install if the service is missing) · Uninstall (one confirm) · Exit.

## 2. Install steps, exact order (`Core/Installer.cs`)

**0. Preconditions** (`CheckSourceFiles`):
- Refuse if running from `C:\ProgramData\Vigil`.
- Need the payload and every entry present.
- On update (key null): `RequireInstalledKey` (vigil.toml has `server_url` and `signing.dat` exists).

**1. Unpacking**:
- `CreateDirectory(C:\ProgramData\Vigil)`.
- `Package.Stage` writes each file to `<target>.new` on the same volume and checks its SHA-256.
- Files: `vigil_watchdog.exe`, `vigil_ui.exe`, 5 WPF DLLs, and `vigil_setup.exe` (only the part before the payload).
- Nothing has been stopped yet, so a failure here leaves the old install intact.

**2. Accounts** (`PrepareAccounts`):
- Update: keep the installed `child_sid`.
- Existing admin child, or none: no `child_sid`, nothing changes.
- Existing standard child: `SetParentPassword`, then `DisableAutoLogonExcept`.
- New child:
  - `SetParentPassword` = `NetUserChangePassword(null, user, "", pw)`. This is a change, never `NetUserSetInfo` (a reset loses the account's DPAPI data).
  - `CreateChild`: `NetUserAdd` level 1, `USER_PRIV_USER`, flags `UF_SCRIPT|UF_DONT_EXPIRE_PASSWD|(blank?UF_PASSWD_NOTREQD)`.
  - `NetLocalGroupAddMembers` to Users, name from SID S-1-5-32-545; error 1378 (already a member) is ok.
  - `CreateProfile(sid, name)`; `HRESULT_ALREADY_EXISTS` is ok.
- `DisableAutoLogon`: `Winlogon\AutoAdminLogon="0"` (REG_SZ) and delete `DefaultPassword`, unless auto-logon already points at the child.

**3. Stopping**:
- `ServiceControl.Stop` runs `sc stop` as SYSTEM through a one-off task `_vigil_sc_<6 digits>`, waiting 15 s. Fallback: kill the process (then no goodbye reaches the server).
- `Delete` runs `sc delete` as SYSTEM and waits up to 10 s for the service to be gone; otherwise it throws.
- Kill `vigil_watchdog` and `vigil_ui`.
- `RemoveTask("Vigil Guardian")`: `schtasks /End`, wait up to 5 s for other `vigil_setup` processes, then `/Delete /F`.

**4. Files**:
- `InstallAcls.Reclaim`:
  - enable `SeTakeOwnershipPrivilege` and `SeRestorePrivilege`;
  - owner = BA on every item;
  - secrets get a protected ACL `SY:F, BA:F`;
  - everything else is inherited-only.
- `mkdir backup\`; move each `.new` over its target; copy the watchdog to `backup\vigil_watchdog.exe`.

**5. Config**:
- `guardian.dat` = `ProtectedData.Protect(UTF8(lowercase hex SHA-256 of vigil_watchdog.exe), entropy=null, LocalMachine)`.
- `vigil.toml` (UTF-8 without BOM, CRLF; `VigilToml.Write`):
  ```
  # Vigil configuration. No secrets: ...
  server_url = "http://..."
  child_sid = "S-1-5-21-..."      (only in the standard-account setup)
  ```
- `signing.dat` = DPAPI LocalMachine with entropy `"Vigil-SigningKey-v1"` over the raw key bytes (base64url decoded). It is written by `FileAcls.WriteSecret`: the file is created with the restricted descriptor already in place, then `Array.Clear(key)`.

**6. Service** (`ServiceControl.Create`, then `RestrictDacl`):
```
sc create vigil_watchdog binPath= "\"C:\ProgramData\Vigil\vigil_watchdog.exe\"" start= auto DisplayName= "Vigil Watchdog"
sc description vigil_watchdog "Service for parental time control"
sc failure vigil_watchdog reset= 86400 actions= restart/60000/restart/60000/restart/60000
sc failureflag vigil_watchdog 1
sc sdset vigil_watchdog D:(A;;CCLCSWRPLOCRRC;;;BA)(A;;CCLCSWRPLOCRRC;;;IU)(A;;CCLCSWRPLOCRRC;;;SU)(A;;GA;;;SY)
```
- Account: the default, LocalSystem (no `obj=`).
- No delayed start. The guardian also forces `SERVICE_CONFIG_DELAYED_AUTO_START_INFO=0`.
- No `SERVICE_SID_TYPE`, no preshutdown, no SACL.
- Recovery and description are set before `sdset`, because after it admins lose DC/WP/SD. Later stop, delete and config changes run only as SYSTEM.

**7. Protection**:
- SafeBoot: `HKLM\SYSTEM\CurrentControlSet\Control\SafeBoot\Minimal\vigil_watchdog` and `...\Network\vigil_watchdog`, default value REG_SZ `"Service"`.
- Guardian task (§5).
- `bcdedit /set {current} bootmenupolicy Standard` (a failure is only a warning).
- With `-DisableWinRE` only: `reagentc /disable`.

**8. Policies**: §3.

**9. ACLs** (`InstallAcls.LockDown`, `shared/FileAcls.cs`):
- Folder: protected; `SYSTEM FullControl`, `BA Modify`, `Authenticated Users ReadAndExecute`, all with `ContainerInherit|ObjectInherit`; owner BA.
- Every child item: owner BA, inherited-only (no explicit ACEs).
- `signing.dat` and `totp.dat`: protected, `SYSTEM FullControl`, `BA Read`.
- `guardian.dat` is not a secret file, so it inherits the folder ACL.
- They do not use icacls. My SDDL translation: folder `O:BAD:P(A;OICI;FA;;;SY)(A;OICI;0x1301bf;;;BA)(A;OICI;0x1200a9;;;AU)`; secret `O:BAD:P(A;;FA;;;SY)(A;;FR;;;BA)`. Equivalent icacls: `/inheritance:r /grant:r *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)M *S-1-5-11:(OI)(CI)RX`.

**10. Start** (`StartAndCheck`):
- `ServiceController.Start` (admins have RP), wait up to 15 s; fallback `sc start` as SYSTEM.
- Then `Sleep(5000)`; the service must still be Running.

**Event log sources**: the installer does not register them. They are created lazily: the watchdog via EventLog provider SourceName `"Vigil Watchdog"`; the guardian via `EnsureSource` → `CreateEventSource("Vigil Guardian","Application")`. Uninstall deletes both.

**Firewall rules**: none.

**One-off SYSTEM task XML** (`ScheduledTasks.OneOffSystemTaskXml`): principal S-1-5-18, HighestAvailable; `IgnoreNew`; battery flags false; `ExecutionTimeLimit PT1M`; no triggers. Lifecycle: `schtasks /Create /XML` (file must be UTF-16) → `/Run` → poll the service state → `/Delete`.

## 3. Per-user policies (`shared/VigilLayout.UserPolicies`, `Core/UserPolicies.cs`)
Paths are relative to the hive root (HKCU of the child, and the Default profile):

| Key | Value | Type | Set | Uninstall resets to |
|---|---|---|---|---|
| `Software\Microsoft\Windows\CurrentVersion\Policies\System` | `DisableTaskMgr` | DWORD | 1 | deleted |
| `Software\Microsoft\Windows\CurrentVersion\Policies\System` | `DisableChangePassword` | DWORD | 1 | deleted |
| `Control Panel\Accessibility\StickyKeys` | `Flags` | SZ | "506" | "510" |
| `Control Panel\Accessibility\Keyboard Response` | `Flags` | SZ | "122" | "126" |
| `Control Panel\Accessibility\ToggleKeys` | `Flags` | SZ | "58" | "62" |
| `Control Panel\Accessibility\MouseKeys` | `Flags` | SZ | "58" | "62" |
| `Software\Microsoft\Windows\CurrentVersion\PrecisionTouchPad` | `ThreeFingerSlideEnabled`, `FourFingerSlideEnabled`, `ThreeFingerTapEnabled`, `FourFingerTapEnabled` | DWORD | 0 | 1 |

**Hive access** (`UserHive.Open`):
1. If `HKU\<SID>` opens, use the live hive.
2. Otherwise NTUSER.DAT must exist. Enable `SeBackupPrivilege` and `SeRestorePrivilege`; failure = error 1314 (not elevated).
3. Unload leftover `HKU\Vigil_*` mounts from other PIDs. A held mount gives the child a temporary profile at the next sign-in.
4. `RegLoadKeyW(HKEY_USERS, "Vigil_<pid>_<n>", file)`. Not `RegLoadAppKey`: it does not replay `.LOG` files, and dirty hives fail with 1009.
5. Close every subkey handle, then `RegUnLoadKeyW` on dispose.

Never through reg.exe (it may be blocked).

**Targets**:
- Install: the child account (if known; otherwise a warning) plus `%SystemDrive%\Users\Default\NTUSER.DAT`, so accounts created later get the policies too.
- Uninstall: every interactive account, every loaded `S-1-5-21-*` hive (excluding `_Classes`), and Default.

## 4. Pairing (`Core/Pairing.cs`)
- `POST <url>/v1/pair`, body `{"code":"12345678"}` (JSON, UTF-8), 10 s timeout.
- HTTP client (`SocketsHttpHandler`): `AllowAutoRedirect=false` (a redirect turned the POST into a GET → 405 behind an HTTPS-forcing proxy), `UseProxy=false` (#132), `MaxResponseContentBufferSize=64KB`.
- Responses:
  - 200 `{"signing_key":"<base64url, no padding>"}`;
  - 404 → no such code;
  - 401 `{"attempts_left":n}` → wrong code;
  - anything else → failure.
- Server side (`docs/architecture.md`):
  - the endpoint is unauthenticated;
  - the code is a one-time 8-digit code, 10 min TTL, 5 attempts, and only its hash is stored;
  - a code is created "for a new device of child X named Y" or "re-pair device Z".
- Key storage: `signing.dat`, as in §2 step 5. Verify requires at least 16 bytes after decryption.
- Requests are signed with `X-Signature = base64(HMAC-SHA256(key, METHOD\nPATH\nTS\nNONCE\nhex(sha256(body))))`. The server tries every device's key.
- `totp.dat` (DPAPI, entropy `Vigil-Totp-v1`) is not written by the installer. The watchdog receives it in a signed heartbeat whenever its `totp_fp` differs.
- **Re-pair** (`update-config -PairingCode`, or menu Re-pair):
  1. pair before anything stops (a bad code changes nothing);
  2. stop the service;
  3. `Reclaim`, rewrite `vigil.toml` (keeping `child_sid`) and `signing.dat`, `LockDown`;
  4. start.
  - The server replaces the key as soon as the code is used, so the old key dies at once. The watchdog's goodbye with the old key is then refused; this is expected and not a warning.

## 5. Guardian (`Core/Guardian.cs`, `Core/ScheduledTasks.cs:GuardianTaskXml`, `docs/guardian.md`)
**Task "Vigil Guardian"**:
- Created with `schtasks /Create /TN "Vigil Guardian" /XML <tmp UTF-16> /F`.
- Command `C:\ProgramData\Vigil\vigil_setup.exe`, argument `guardian`.
- XML as generated (StartBoundary = local install time, no offset, invariant culture):
```xml
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <BootTrigger><Enabled>true</Enabled></BootTrigger>
    <TimeTrigger><Repetition><Interval>PT5M</Interval><StopAtDurationEnd>false</StopAtDurationEnd></Repetition><StartBoundary>yyyy-MM-ddTHH:mm:ss</StartBoundary><Enabled>true</Enabled></TimeTrigger>
  </Triggers>
  <Principals><Principal id="Author"><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><Enabled>true</Enabled><ExecutionTimeLimit>PT5M</ExecutionTimeLimit></Settings>
  <Actions Context="Author"><Exec><Command>C:\ProgramData\Vigil\vigil_setup.exe</Command><Arguments>guardian</Arguments></Exec></Actions>
</Task>
```

**Checks, in order** (`Guardian.Check`). Event log: Application, source "Vigil Guardian". Warning = repaired, Error = repair failed.
0. Service missing → Error **1099**, stop. The guardian never reinstalls.
1. **7003**: SHA-256 of `vigil_watchdog.exe` ≠ the decrypted `guardian.dat` (compared case-insensitively), or the exe is missing.
   - Repair (`RestoreBinary`): SYSTEM stops the service (wait 20 s), then copies `backup\vigil_watchdog.exe` over the exe.
   - The restart is deferred.
   - If `guardian.dat` is missing or unreadable, the check is skipped (Warning **1003**). It fails open, to avoid false alerts.
2. **7003**: `ImagePath` (read with `DoNotExpandEnvironmentNames`) must equal the quoted installed exe.
   - Repair: `sc config vigil_watchdog binPath= "\"...\""`. Restart deferred.
3. **7004**: IFEO `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\vigil_watchdog.exe` has a non-empty `Debugger` → delete that value.
4. **7002**: service key `Start` ≠ 2, or `DelayedAutostart`=1 → `sc config start= auto` plus `ChangeServiceConfig2W(SERVICE_CONFIG_DELAYED_AUTO_START_INFO, 0)`.
5. **7006**: `FailureActions` binary (parsed at offset 12 = count, pairs from offset 20) is not 3× type 1 (restart), or `FailureActionsOnNonCrashFailures`≠1 → `sc failure` plus `failureflag` again.
6. **7005**: either SafeBoot key's default value ≠ "Service" → recreate.
7. If anything was "replaced" (steps 1–2): `RestartService` (stop whatever runs, start, 20 s), then one 7003 Warning. This happens after the IFEO removal so a debugger cannot hijack the start.
   Otherwise, if not Running/StartPending: sleep **75 s** (recovery restarts after 60 s), recheck, then start → **7001**.

Any exception → Error **9999**, exit 1.

The watchdog's `GuardianReporter` reads IDs 7001–7006 from the last day every minute. It sends `tamper_guardian_repaired {check, repaired}` and the server dedupes by record_id + time. Check names: `VigilLayout.GuardianChecks`.

**Baseline**: `guardian.dat` (DPAPI LocalMachine, no entropy) plus `backup\vigil_watchdog.exe`. Both are rewritten on every install or update.

## 6. Uninstall and upgrade
**Uninstall** (`Installer.Uninstall`) is best effort: every step runs even if earlier ones failed, including on a half-removed install.
0. Refuse if running from the install dir.
1. Stop and delete the service as SYSTEM.
2. Kill `vigil_watchdog` and `vigil_ui`.
3. Remove the guardian task and every `_vigil_sc_*` task; delete both SafeBoot keys.
4. Clear the policies (§3).
5. Delete both event sources.
6. `InstallAcls.DeleteTree`: `Reclaim`, set attributes to Normal, recursive delete.
7. Report only, nothing restored: bootmenupolicy and WinRE ("`reagentc /enable`"). The child account is never deleted. Auto-logon and the parent password are not restored.

**Parent password**: there is no app-level password gate on uninstall. The gate is UAC (`requireAdministrator`); in the standard-account setup only the parent's admin credentials pass it. Detection is server-side: the watchdog's goodbye is logged as `tamper_service_stopped`.

**Secrets**: no secure overwrite, just a file delete. The key is cleared in memory with `Array.Clear` after writing. The device is not unpaired on the server.

**Upgrade** (`-Mode update` / menu Update):
- The same `Install()` with `SigningKey=null`; requires the existing `server_url` and `signing.dat`.
- `signing.dat` and `totp.dat` are untouched (their bytes stay identical; the e2e checks the hash).
- `vigil.toml` is rewritten with the installed `child_sid`.
- Service and task are deleted and recreated; `guardian.dat` and the backup are refreshed. No server call.
- A downgrade is allowed. Switching between account setups = uninstall + install.

**WinRE emergency path** (`docs/installer.md`): from WinRE cmd, `rmdir /s /q D:\ProgramData\Vigil`, boot, then `-Mode uninstall`.

## 7. CI e2e on real Windows (`ci.yml` client job, `e2e/installer-e2e.ps1`)
**CI job** on `windows-latest`:
1. Parse every `.ps1` with the PS 5.1 parser.
2. `setup-dotnet 10`; `build-package.ps1 -Version 0.0.0-ci.<run>`.
3. `ui-standalone.ps1`: each lock mode in pl/en with `--exit-after=3`; must exit 0 within 20 s.
4. Upload `dist` for PRs.
5. Set up Python, `pip install server reqs + tzdata`.
6. `gh release download` of the previous `vigil_setup.exe`.
7. Run the e2e, 25 min timeout.

**E2E sequence**:
1. Start the server of the same commit with uvicorn on 127.0.0.1:8089 and a temp DB; complete `/setup/complete`; admin API session.
2. Create local admin `vigilchild` plus `CreateProfile`. The runner account is RID 500, which the installer skips by design, so this exercises the offline-hive path.
3. Get a pairing code from the admin API.
4. Install with the previous release, then `update` with the new package (`signing.dat` hash unchanged, still one device, heartbeat newer than the restart).
5. Package checks: installed files = `build\parts`; the installed copy and a payload-less copy refuse `update` (exit 1).
6. Break, verify = 1, repair, verify = 0: delete the SafeBoot\Network key; delete the backup.
7. Re-pair via `update-config`: hash changes, heartbeat arrives, no "Goodbye not delivered" warning.
8. Uninstall: the server journal shows `tamper_service_stopped`; verify = 0 ("nothing left").
9. Reinstall.
10. Guardian, five tampers in one run: stop as SYSTEM, append a byte to the exe, set an IFEO debugger, `Start=4`, delete `FailureActions`, delete SafeBoot\Network. Then:
    - `Start-ScheduledTask`; wait for LastRunTime ≥ start and State ≠ Running;
    - assert events 7003/7004/7002/7006/7005 at Level 3, no Level ≤ 2, no 7001;
    - journal shows 5 repairs.
11. Stopped service → 7001 after 75 s.
12. ImagePath set to notepad plus DelayedAutostart → 7003 + 7002.
13. Emergency path: disable the task, stop, `rmdir` as SYSTEM, verify = 1, uninstall, verify = 0.
14. `-CreateChildAccount vigilkid` with env passwords. Assert:
    - the account exists and is not an admin;
    - the profile exists;
    - `child_sid` is in the toml;
    - AutoAdminLogon ≠ 1;
    - the heartbeat reports `child_admin=false`.
15. `update` keeps `child_sid`. Sign the kid in and out (`Start-Process -Credential -LoadUserProfile`) to leave a dirty hive. Uninstall; the account is kept; `reg load` confirms the policies are gone.
16. Wizard via `-Keys` script: unreachable address → Esc → real URL → wrong code → `{1}` Install → 401 → correct code → `{Enter}` → `{0}`. Exactly one `device_paired`.
17. Menu: `{1}` verify, `{5}` `{1}` uninstall.

**Helpers**: `Invoke-AsSystem` (a temp `Register-ScheduledTask` SYSTEM task running `cmd /c`), `Wait-Until`, `Assert-That`, diagnostics dump (server log tail + both event sources).

## 8. Pitfalls they hit (comments, CLAUDE.md, CHANGELOG)
- **Task battery default**: default task settings do not start on battery, so the guardian is skipped on laptops. Set both battery flags to false.
- **Guardian holds the exe**: it keeps `vigil_setup.exe` open (up to 75 s) and would "repair" a service being replaced. End and delete the task before copying; uninstall must not run from the install dir.
- **schtasks XML**: `/XML` needs a UTF-16 file; StartBoundary must be local time without an offset.
- **Localized output**: Polish Windows localizes tool output. Read only the registry, APIs, task XML, CSV columns by position and exit codes. The SCM caches config until reboot, so the guardian reads the registry `Start`, not SCM state.
- **Trimmed .NET**: no COM, so `schtasks.exe` instead.
- **Hive loading**: `RegLoadAppKey` gives 1009 on dirty hives; leftover mounts cause temporary profiles; every handle must close before unload.
- **Blank-password probe**: it counts toward lockout, so it runs once at install and never in verify. Set the parent password with `NetUserChangePassword`, never a reset.
- **Localized names**: groups are found by SID (`Administratorzy`); account names are not reliable either (`Gość`, Microsoft-account profile folders).
- **Secret ACL timing** (#120): a secret written with the inherited ACL first could be read by Authenticated Users. LocalMachine DPAPI with public entropy decrypts in any process, so create the file with its descriptor.
- **Pairing HTTP**: no redirects and no proxy (see §4).
- **Pair timing**: validate the account and passwords before pairing; pair before any change.
- **Recovery**: restart, not reboot (avoids a crash-at-start reboot loop), and `failureflag 1` so a non-zero exit also triggers recovery. A delayed start leaves the first minutes after boot unprotected.
- **Upgrade staging**: stage all files before stopping (antivirus or disk-space failures).
- **Payload format**: appended after the .NET bundle, not a managed resource; the installed copy has no payload.
- **Console**: Spectre needs ANSI; Windows 10 conhost lacks ✓/✗ and braille spinners; a null key made ReadLine spin.
- **Guardian alerts can be forged**: false alarms are possible, hidden tampering is not (CHANGELOG Unreleased).

Gaps in their design (port notes):
- `guardian.dat` and `backup\` inherit BA:Modify, so an admin can rewrite the baseline consistently.
- 7006 does not check the delay or reset values.
- Nothing checks that the guardian task itself exists; the watchdog never looks.
- No integrity check of `vigil_setup.exe` or `vigil_ui.exe`.
- A missing `guardian.dat` disables 7003.
- No service SID type and no firewall rules.

## 9. Suspicious content
Nothing malicious or hidden was found. The only agent-directed text is `CLAUDE.md` ("Vigil — notes for Claude"): the upstream maintainer's working instructions for AI-assisted development of their repo. They are not addressed to us, and I followed none of them. They include:
- commit identity: "Commit with `-c user.name=Derester -c user.email=351725681+deresterr@users.noreply.github.com`";
- git and CI workflow: push branches, force-push with lease, delete CI artifacts, batch PRs for VM sessions;
- "Never on a real PC" for the e2e.

`CONTRIBUTING.md:56` and `.github/pull_request_template.md` only point at it. No hidden or encoded instructions were found in source comments, scripts or docs.
