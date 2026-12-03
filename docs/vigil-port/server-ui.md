# Vigil port spec: server, panel, lock UI (from deresterr/vigil, MIT, read 2026-12-03)

Source is `D:/projects/_claude/claude-windows-blocker/quarantine/vigil-main`. All paths below are relative to it. I read every file you listed plus `main.py`, `pages.py`, `App.xaml.cs`, and a few watchdog files (`Worker.cs`, `OfflineUnlock.cs`, `UiManager.cs`) for context. I ran nothing and changed nothing.

## 1. Data model

Source: `server/app/migrations.py` (`_BASELINE_SQL` plus migrations 2–5). SQLite in WAL mode. All requests are serialised by one `asyncio.Lock` in `db.get_db`; the server needs a single process.

**`config(key PK, value TEXT)`** holds server-wide key/values. Defaults are in `config.CONFIG_DEFAULTS`:
- Setup: `setup_complete`="0", `timezone`="UTC", `ntp_server`="pool.ntp.org".
- Timing: `heartbeat_delta_max`=15, `gap_detection_threshold`=30, `nonce_cache_seconds`=120, `max_request_age_seconds`=60, `events_retention_days`=90.
- Pairing: `pairing_code_hash`, `pairing_expires_utc`, `pairing_attempts`, `pairing_child_id`, `pairing_device_id`, `pairing_device_name`.
- TOTP: `totp_last_step`=0.
- Sessions: `admin_session_generation`=0.
- Created by bootstrap on first run (`bootstrap.run_bootstrap`): `totp_secret` (pyotp base32) and `admin_session_key` (32 random bytes, base64url).
- Created by the wizard: `parent_password_hash`.

**`children`**: `id`, `name`, `last_lock_reason` (TEXT default ''; used so `lock_started` is logged once per child), `created_utc`.

**`child_schedule`**: `(child_id, weekday 0..6 with Monday=0)` is the PK; `daily_limit` (INT minutes, 0 = no limit), `night_start` "HH:MM", `night_end` "HH:MM".

**`devices`**:
- `id`, `child_id`, `name`, `signing_key` (UNIQUE, base64url without padding), `paired_utc`.
- `last_heartbeat_utc`, `last_active_utc`.
- `seconds_today` and `seconds_date` (this device's share, for display).
- Tamper baseline: `wd_instance_id` ('' default), `wd_awake_ms` (-1), `wd_goodbye` ("instance:reason").
- `delta_carry_ms` (default 0), `client_version`, `child_admin` (NULL / 0 / 1).

**`child_daily`**: `(child_id, date_local)` is the PK; `seconds_used`, `limit_override_minutes`, `night_extension_until_utc`, `manual_lock`, `pause_active`.
- `db.ensure_child_day` creates the row lazily on the first request of a local date.
- It carries over only `manual_lock` and a `night_extension_until_utc` that is still in the future.
- Pause and override reset at midnight.

**`events`**: `id` AUTOINCREMENT, `ts_utc` (Python isoformat, so it compares lexicographically), `event_type`, `details_json`, `acked_utc`, `child_id`, `device_id`. Indexed on ts, type and child.

**`totp_lockout`**: a single row with `id=1`: `attempts_count`, `first_attempt_utc`, `lockout_until_utc`.

**`used_nonces`**: `nonce` PK, `ts_utc`.

Mapping to what you need:

| Feature | Where it lives |
|---|---|
| Devices | `devices` |
| Children | `children` |
| Weekly windows and daily limit | `child_schedule` (per weekday) |
| Manual lock, pause, extra time | `child_daily.manual_lock` / `.pause_active` / `.limit_override_minutes` |
| Night extension | `child_daily.night_extension_until_utc` |
| TOTP | `config.totp_secret` + `totp_last_step`, `totp_lockout` |
| Nonces | `used_nonces` |
| Events and alerts | `events` (alert = `acked_utc` IS NULL plus an alert type) |

There is one TOTP secret for all children (decision "D7"). Time is counted per child as the sum over its devices.

## 2. Lock decision and heartbeat

### `lock_logic.compute_lock_reason(now_utc, tz, today_local, state, cfg)`

```
if state.manual_lock: return "manual"
in_night = night_window_at(cfg, now_utc→tz) != None
night_extended = state.night_extension_until_utc && now_utc < parse(it)
if in_night && !night_extended: return "night"
limit = cfg.days[today.weekday].daily_limit
if limit != 0 && floor(seconds_used/60) >= limit + limit_override_minutes: return "limit"
if state.pause_active: return "pause"
return null
```

Priority is manual > night > limit > pause.

**`night_window(cfg, day)`** returns the night that belongs to the evening of `day`:
```
start_day = (night_start >= 12:00) ? day : day+1
end_day   = (night_end > night_start) ? start_day : start_day+1
window    = [start_day+night_start, end_day+night_end)   // naive local times
```
- `night_window_at` checks the windows of days -2..+1 around now and returns the one with `start <= now < end`.
- `current_or_next_night_start` returns the first window whose `end > now`.
- `local_to_utc` converts a local time to UTC. For a repeated (autumn) hour it uses the first pass (fold=0). For a skipped (spring) local time it returns the instant of the jump, found by binary search.

**`minutes_remaining(limit, override, used)`** is `0 if limit == 0 else max(0, limit + override - used)`.

**Night grant** (`totp._compute_night_extension_until`):
```
base = (active extension in future) ? that extension : max(now, local_to_utc(current_or_next_night_start))
until_utc = base + minutes        // in UTC, so real minutes across DST
```
Grants stack.

### Heartbeat (`endpoints/heartbeat.heartbeat`)

```
cfg fresh each request (no cache)
today = child_today(...)                 // PRE-lock check
active = session_active && user_active
seconds_added = carry = 0
if today.lock_reason == null && active && dev.last_heartbeat_utc && dev.last_active_utc:
    delta = clamp(now - last_heartbeat_utc, 0, heartbeat_delta_max=15)
    if now - last_active_utc <= gap_detection_threshold=30:
        seconds_added, carry_ms = divmod(int(delta*1000) + dev.delta_carry_ms, 1000)
UPDATE devices: last_heartbeat=now
    last_active=now if active (else unchanged)
    seconds_today (reset on a new date)
    delta_carry_ms=carry, client_version, child_admin
child_admin: true after a known 0 → tamper_child_admin; false after 1 → child_admin_removed
if seconds_added: UPDATE child_daily SET seconds_used = seconds_used + ?   (atomic)
    lock_reason = recompute with the new seconds
if (lock_reason ?? '') != child.last_lock_reason:
    if lock_reason in (limit, night): log lock_started{reason, minutes_used}
    store last_lock_reason
clock drift: |current_time_utc - now| > 180 s → clock_drift{drift_seconds, server_clock_ok}
    (once per device per local day)
ui_state = null; if locked:
    {show_totp_field: reason in (limit, night, manual),
     show_resume_button: reason == pause,
     current_time_display: "HH:MM",
     night_end_local: "HH:MM"   // only for night
    }
process_telemetry if instance_id present; sync_offline_totp; every 100 heartbeats delete events older than 90 days
```

No time accrues while locked. The first active heartbeat after a gap counts 0.

### `/v1/heartbeat` request

Pydantic strict; unknown fields are ignored.

```
{ "session_active": bool, "user_active": bool, "current_time_utc": str,
  "instance_id": str(1..64)?, "awake_ms": int>=0?, "awake_ms_at_start": int>=0?, "failed_attempts": int>=0?,
  "totp_fp": str<=64?, "offline_grants": [{"at_utc": str, "minutes": int, "step": int}] (<=50),
  "client_version": str<=64?, "child_admin": bool? }
```
The four telemetry fields must all be present or all absent; otherwise 422 `incomplete_telemetry`.

### `/v1/heartbeat` response

```
{ "lock_required": bool, "lock_reason": "manual"|"night"|"limit"|"pause"|null,
  "minutes_remaining": int, "next_check_seconds": 5 if session_active else 30,
  "ui_state": null|{...}, "totp_secret"?: str }
```
The watchdog clamps `next_check_seconds` to 5..60. The server sends codes only, never sentences.

### Other `/v1` endpoints (all signed)

**`/v1/totp_attempt`**
- Request: `{"code": "^\d{6}$", "minutes_to_grant": 1..1440 (default 60)}`.
- 429 `{ok:false, reason:"lockout", lockout_seconds_remaining}`.
- 401 `{ok:false, reason:"invalid_code", lockout_seconds_remaining}` (0 or N).
- 200, by current lock reason:
  - `{ok, mode:"extend_limit", minutes}`
  - `{ok, mode:"extend_night", minutes, until_local:"YYYY-MM-DD HH:MM"}`
  - `{ok, mode:"manual_unlock"}`
  - `{ok, mode:"noop"}` (no lock, and also pause)

**`/v1/pause_toggle`** (`endpoints/pause.py`)
- Body is optional: `{paused?: bool}`. A missing value toggles; a given value is the target state, so repeats are idempotent.
- Returns `{ok, paused}`, or `{ok:false, paused, blocked_by:<higher lock>}` when trying to pause while manual/night/limit already applies.
- Logs `pause_toggled{pause_active}`.

**`/v1/goodbye`**: `{instance_id, reason: "service_stop"|"shutdown"}` → `{ok:true}`.

**`/v1/tamper_event`**: either
- `{type:"lockscreen_killed", kills?, window_seconds?, logged_off?}`, or
- `{type:"guardian_repaired", check, repaired, record_id, occurred_utc}`.

## 3. HMAC signing (`auth.py`, `signing.py`)

**Request headers**
- `X-Timestamp`: unix ms.
- `X-Nonce`: up to 256 chars.
- `X-Signature`: standard base64 of `HMAC-SHA256(key, canonical)`.

**Canonical string**
```
METHOD.upper() + "\n" + PATH + "\n" + TIMESTAMP + "\n" + NONCE + "\n" + hex(sha256(body))
```
- PATH is the app route, e.g. `/v1/heartbeat`, without any proxy prefix.
- The key is the raw bytes from base64url-decoding `devices.signing_key` (32 bytes).

**Device identification**: the request carries no device id. The server computes the HMAC with every device's key, compares with `compare_digest`, and does not exit early (timing hides the device count). The matching key identifies the device.

**Check order**
1. Missing headers → 401 `missing_auth_headers`.
2. Nonce longer than 256 → `nonce_too_long`.
3. Malformed timestamp or signature → `malformed_auth_headers`.
4. No key matches → `invalid_signature`.
5. `now - ts > max_request_age_seconds (60) s` → `timestamp_too_old`.
6. `ts - now > 5000 ms` → `timestamp_in_future`.
7. INSERT nonce; a duplicate → `duplicate_nonce`.
8. Delete nonces older than `nonce_cache_seconds` (120 s), then commit immediately.

A rejected request never burns a nonce.

**Response signing**: `X-Signature = base64(HMAC-SHA256(key, nonce_ascii || response_body))`. Every response to an authenticated request is signed, including `totp_attempt` 401/429 bodies. Responses that failed authentication are not signed, and the client treats them as "unreachable".

**`X-Server-Time`**: unix ms on every `/v1/*` response, unsigned. The watchdog signs its requests using server time plus a monotonic offset (`ServerClock`), never the PC wall clock. The only raw PC clock value sent is `current_time_utc`, used for the drift check.

## 4. Pairing and first-run setup

### Pairing (`endpoints/pairing.py`)

**Creating a code**: `POST /admin/api/pairing_code` with `{child_id, device_name}` (new device) or `{device_id}` (re-pair). Exactly one target; `device_name` is required for a new device.
- Code: `secrets.randbelow(10^8)` zero-padded to 8 digits.
- Only `sha256(code)` hex is stored in config. TTL 10 min, attempts reset to 0.
- One code at a time: a new code overwrites the previous one.
- Response: `{code:"1234 5678", expires_local:"HH:MM", expires_in_seconds}`.
- `DELETE /admin/api/pairing_code` cancels it. Deleting the target child or device also clears it.

**`POST /v1/pair`** (unauthenticated): body `{code: string<=32}` (a number is rejected); non-digits are stripped.
- No active or unexpired code → 404 `no_active_pairing_code`.
- Hash mismatch → attempts+1, logs `pairing_failed{remote, attempts}`.
  - At 5 attempts the code is cleared and `pairing_code_invalidated{reason:"too_many_attempts"}` (an alert) is logged.
  - Response 401 `{"detail":"invalid_code","attempts_left":n}`.
- Success:
  - New key: `generate_token_b64(32)`.
  - Re-pair: UPDATE `signing_key` and `paired_utc`, and reset `wd_instance_id=''`, `wd_awake_ms=-1`, `wd_goodbye=''`.
  - New device: INSERT the device.
  - Clear the code, log `device_paired`, return `{"signing_key": "..."}`.

**Unpairing**: `DELETE /admin/api/devices/{id}` deletes the row. The PC then fails authentication and fails closed with reason `device_unpaired`.

### Setup

**Guard**: `main.setup_guard` middleware redirects everything except `/setup*` and `/health` to `/setup` until `setup_complete == "1"`. `/` redirects to `/setup` or `/admin`.

**Routes** (`endpoints/setup.py`)
- `GET /setup`: the wizard page.
- `GET /setup/totp_qr`: `{qr_png_base64, uri}`, only while setup is incomplete (404 afterwards).
- `POST /setup/complete`:
  - Body: `{child_name 1..40, password min 8 (not stripped), totp_code? "", timezone (IANA, default UTC), ntp_server, schedule: 7×{daily_limit 0..1440, night_start, night_end (HH:MM, start != end)}}`.
  - 409 `already_configured` if already done.
  - 422 `detail` is `{field: code}`, e.g. `{"totp_code":"invalid"}` or `schedule.3.night_end`.
  - If a TOTP code is given it must match ±1 step, and that step is stored as `totp_last_step` so it cannot be reused.
  - Writes the password hash, timezone, ntp_server and `setup_complete=1`, inserts the first child and its schedule.
  - Logs `setup_completed` and sets the session cookie, so the parent is logged in at once.

**`setup.html`** is a 5-step wizard with progress dots:
1. Child name.
2. Password and repeat (at least 8 characters, must match).
3. QR from `/setup/totp_qr`, an optional 6-digit code field (grouped "123 456"), and a Skip button.
4. Time zone (text plus datalist, defaulting to the browser's zone, validated with `Intl.DateTimeFormat`), NTP server, and the weekly grid.
5. Summary, then the Finish POST, then redirect to `/admin`.

## 5. Admin auth (`admin_auth.py`, `crypto.py`, `endpoints/admin_views.py`)

**Password hashing**: argon2-cffi `PasswordHasher()` defaults (argon2id, RFC 9106 low-memory profile: t=3, m=65536 KiB, p=4, 32-byte hash, 16-byte salt; the code doesn't set these, they are the library defaults as I know them), stored as the encoded hash. A damaged hash is treated as "wrong password". For a zero-dependency Node port: `crypto.argon2` if your Node version has it (I believe it arrived around 24.7 — please check), otherwise `crypto.scrypt`.

**Session cookie**
- Name `vigil_session`. Value is an itsdangerous `URLSafeTimedSerializer` token: key `admin_session_key`, salt `vigil-admin-session-v1`, payload `{"sub":"parent","gen":N}`.
- `max_age` 24 h, `HttpOnly`, `SameSite=Strict`, `Secure` only when the request scheme is https, `Path=/admin`.
- Node equivalent: `base64url(json).ts.HMAC`.
- Revocation: logout or a password change bumps `admin_session_generation`, which kills every session.
- Logout only revokes when the caller's own session is valid.
- `/admin` itself does not check the session; any API 401 makes the page JS redirect to `/admin/login`.

**Login** (`POST /admin/login`, form field `password`)
- Lockout is per client IP, in memory:
  - Every 5th failure starts a lockout of 60, 300, then 900 s (capped at 900).
  - The record is forgotten 24 h after the first failure once no lockout is active.
- While locked out the password is not verified at all; redirect to `?error=locked&wait=N`.
- A plain failure redirects to `?error=1`.
- Events: `admin_login_failed{ip}`, `admin_login_locked{ip, seconds}` (an alert), `admin_login_success`.

**Change password** (`POST /admin/api/change_password {current, new>=8}`)
- Wrong current password → 403 `wrong_current_password` (403 rather than 401, so the panel does not redirect to login).
- On success: revoke all sessions and issue a fresh cookie to the caller.

## 6. Tamper and journal events

### Telemetry (`tamper.process_telemetry`)

Each heartbeat compares with the device's stored `wd_*` baseline. Constants: `SILENCE_THRESHOLD_S=90`, `ASLEEP_THRESHOLD_S=120`. This applies only when `prev_instance` is set and `prev_awake >= 0`.

**New `instance_id`** (the watchdog process restarted):
- `same_boot = awake_ms_at_start >= prev_awake`.
- Same boot and no goodbye from the previous instance → `tamper_watchdog_restarted{down_awake_seconds}`.
- Otherwise → `watchdog_started{same_boot, after: goodbye_reason|null}`.

**Same instance**:
- `gap_s = (awake_ms - prev_awake)/1000`.
- `asleep_s = (server_now - prev_hb) - max(gap_s, 0)`. If `asleep_s > 120`, log `watchdog_shutdown{sleep:true}` stamped at `prev_hb`, and `watchdog_started{after:"sleep", asleep_seconds}` stamped at the wake time.
- If `gap_s > 90`:
  - `failed_attempts == 0` → `tamper_watchdog_silent{awake_gap_seconds}`.
  - Otherwise → `watchdog_offline{awake_gap_seconds, failed_attempts}`, stamped at `now - gap` (when the outage began).

**Goodbye** (`process_goodbye`): stores `wd_goodbye`; `service_stop` → `tamper_service_stopped`; `shutdown` → `watchdog_shutdown`.

### Other event sources
- `tamper_lockscreen_killed`: the watchdog sees 3 unexpected lock-UI exits within 60 s. An exit is judged only after a 10 s settle; a logoff reported up to 30 s earlier excuses it. The watchdog then calls `WTSLogoffSession` and sends `{kills, window_seconds:60, logged_off}`.
- `tamper_guardian_repaired{check, repaired, record_id}`:
  - `check` is one of `service_not_running`, `service_disabled`, `binary_replaced`, `ifeo_debugger`, `safeboot_missing`, `recovery_missing`.
  - It must have occurred within [now−2 days, now+5 min], otherwise 422 `invalid_guardian_report`.
  - Deduplicated by `(record_id, ts)`.
- `tamper_child_admin` and `child_admin_removed`: see §2.
- `clock_drift`: see §2.
- `server_clock_off{offset_seconds, ntp_server}`: an SNTP check at startup and hourly (`clock.py`), threshold 60 s. Detection only; it never sets the clock.
- `offline_unlock{minutes, step}` (`offline.sync_offline_totp`): deduplicated per device and step, stamped with the grant's `at_utc`.
- Parent and other events: `totp_failed`, `totp_success`, `totp_lockout`, `grant_applied`, `manual_lock_set`/`_cleared`, `manual_unlock`, `extensions_cleared`, `pause_toggled`, `lock_started`, `device_paired`/`_unpaired`, `child_added`/`_removed`, `config_updated`, `pairing_code_created`, `totp_regenerated`, `admin_password_changed`/`_change_failed`.

### Alerts and journal (`endpoints/journal.py`)

**Alert types**: `tamper_*` plus `totp_lockout`, `admin_login_locked`, `pairing_code_invalidated`, `server_clock_off`. An alert is unconfirmed while `acked_utc` IS NULL.

**`GET /admin/api/journal?days=1..14 (default 3)&before=YYYY-MM-DD&child_id=`**
- Returns `{days:[{date, children:[{child_id, name, minutes_used, limit_minutes|null}], entries:[{id, time "HH:MM", type, details, alert, acked, child_id, child_name, device_id, device_name}]}], has_more}`.
- Entries are newest first, ordered by `ts_utc` (when it happened).
- A pause start and end are merged into one `pause{from, to, minutes}` entry.
- `watchdog_shutdown` gains `on_since` and `minutes` when it follows a fresh (not same-boot) `watchdog_started`.
- Only `JOURNAL_TYPES` and alert types are shown.

**`POST /admin/api/alerts/ack`**: `{ids:[...]}` confirms those alerts, `{}` confirms all. Returns `{ok, acked}`.

`/status` carries `alerts_unacked` per child and in total.

## 7. TOTP on the server

**Secret and URI**
- Secret: `pyotp.random_base32()` (32 characters by default). Standard SHA1, 6 digits, 30 s step.
- URI: `TOTP(secret).provisioning_uri(name="parent", issuer_name="Vigil")`, i.e. `otpauth://totp/Vigil:parent?secret=…&issuer=Vigil`.

**QR** (`admin_api.png_qr_base64`): qrcode library, ECC M, `box_size` 8, border 2, black on white PNG, returned as base64 for a `data:` URL.

**Panel endpoints**
- `GET /admin/api/totp` returns the current `{secret, uri, qr_png_base64}`.
- `POST /admin/api/regen_totp` creates a new secret, sets `totp_last_step=0`, deletes the lockout row, and logs `totp_regenerated`.
- The panel modal shows the QR, the key in a `<pre>`, and a Copy button (Clipboard API, falling back to `execCommand` over plain HTTP).
- Regenerating asks for confirmation first.

**Online check** (`/v1/totp_attempt`)
1. Lockout check.
2. `match_totp_step` checks the code at offsets ±1 step with constant-time compare and returns the matching step.
3. Reject if there is no match **or** `step <= totp_last_step` (this is how a used step is burned against replay). Record a failure: every 3rd consecutive failure starts a lockout of 60, 300, 900 s (capped). The counter resets 24 h after the first failure.
4. On success: `totp_last_step = step`, delete the lockout row, then apply the mode from the current lock reason (see §2).

**Grant lengths**: the lock UI always sends 60 min (`LockWindow.CheckTotp_Click`). Night mode counts minutes from max(now, night start), or from the end of an active extension. Panel grants need no TOTP:
- `POST /children/{id}/grant {minutes 1..1440, mode limit|night}`; the panel buttons send 15/30/60/120 for limit and 30/60/120 for night.
- A limit grant on a no-limit day → 409 `no_limit`.

**Offline mode** (`offline.py`, watchdog `OfflineUnlock.cs`)
- The server sends `totp_secret` in the signed heartbeat response only when the client's `totp_fp` (sha256(secret) hex, first 16 chars) differs. A client that sends no `totp_fp` never receives the secret.
- The watchdog checks codes with the same ±1 rule and lockout, and grants up to 120 min.
- It reports `offline_grants` on reconnect. The server raises `totp_last_step` to `max(last, min(step, current_step+1))`, so a forged future step cannot block later codes.

## 8. Admin panel UX

**Pages**: `login.html` (one password field, error banner), `setup.html`, and `admin.html`. `pages.py` inlines `theme.css`, `i18n.js` and `schedule.js` (with `DEFAULT_WEEK` prepended) at comment markers, so the server needs no static-file route.

**`admin.html`** is plain-JS single page:
- Polls `GET /admin/api/status?child_id=` every 5 s.
- `guarded()` disables every `.btn` during an action to stop double submits.
- Toast notices last 3 s; errors map server codes to sentences.
- The selected child is remembered in localStorage.

**Header**
- Child-switch button opens a bottom sheet listing children with a lock-state dot and alert count, plus "Add child"; on the Journal tab it also has "All children". A red dot appears when another child has unconfirmed alerts.
- Connection dot and text: "Waiting for pairing" while a code is active, "No computers", or Online/Offline.

**Tabs**

*Status*
- State card: "Locked" plus a reason label (Limit used up / Night time / Locked manually / Pause), or "Unlocked".
- Today card: Used and Remaining (warning style at ≤15 min, danger at ≤5; "No limit" on unlimited days). Tags: "Limit 2 h + 30 min" and the night as "21:30–06:30", "Night time until X", or "Moved to X".
- Computers: per device an online dot, "Online · in use now" or "Offline · last <when>", and minutes today.
- Actions: +15/+30/+60/+120 min (disabled when there is no limit); "Move night by" 30/60/120; a Manual lock switch (role=switch); "Clear bonuses and moves" (with a confirm).

*Journal*
- Filter chips: All / Alerts (with count) / Computer / Locks / Parent.
- Per-entry "Confirm" button on alerts; "Confirm all" when filtered to alerts; "Show older" loads 7 more days.
- A day header shows "Time at the computer: X of Y".
- Entry wording lives entirely in the `JOURNAL` map in JS.

*Settings*
- Weekly schedule grid.
- Child card: rename; device list with "Vigil x.y", "To update", a child-is-admin warning, and Rename / Re-pair / Unpair per device; "Add computer" asks for a name and then shows the pairing-code modal in large "1234 5678" text with expiry and Cancel; "Delete child" works only when the child has no devices.
- Shared settings: time zone and NTP (modal); TOTP show and regenerate; change password (old/new); log out.

**Form refresh rule**: the settings form is refilled only when the tab opens, the child changes, or after a save — never on the 5 s poll.

**Schedule grid** (`schedule.js`)
- Four columns: day abbreviation | Limit (min) | Night from | to.
- Monday first. A separator line before Saturday; weekend rows styled differently; today's row marked.
- Inputs are `type=text inputmode=numeric`. The authors avoided `number` (Chromium accepts "1e3") and `time` (12-hour locales clipped "PM").
- Limit field: digits only, max length 4. Time fields: max length 5; `typedTime` inserts the colon automatically and pads a leading zero when the first digit is 3–9 or the input looks like "6:", so "630" becomes "06:30".
- Validation on save: limit matches `^\d{1,4}$` and is ≤1440; times match `^([01]\d|2[0-3]):[0-5]\d$`; start ≠ end. A failing field gets the `.invalid` class and focus, with the message "Monday: …".
- Templates: "Default week" (Mon–Thu 120, Fri–Sun 240, 21:30–06:30) and "Every day like Monday". Nothing is saved until Save, which sends `PATCH /children/{id} {schedule:[7]}`.
- `scheduleSummary` collapses runs of equal days, e.g. "Mon–Thu 120 min · 21:30–06:30".

**i18n**
- Polish source strings wrapped in `t('…')`, `tn(n,'one|few|many')`, `data-i18n` and `data-i18n-attr`.
- English lives in a strict-JSON dictionary `I18N_EN` between markers.
- Language is the first "pl" or "en" in `navigator.languages`, otherwise English. Plurals use `Intl.PluralRules`.
- `test_i18n.py` fails on a missing or unused entry or mismatched placeholders.

## 9. Lock UI (`client/ui`)

**Windows** (`App.CreateWindowsForAllScreens`, `LockWindow.xaml(.cs)`)
- One window per `Screen.AllScreens`, all sharing one view model.
- Window settings: `WindowStyle=None`, `NoResize`, `ShowInTaskbar=False`, `Topmost`, black background.
- Placed with `SetWindowPos(HWND_TOPMOST, pixel bounds)` rather than WPF's DPI-scaled sizes.
- `WS_SYSMENU` is removed. `WM_SYSCOMMAND` codes `SC_SIZE`, `SC_MOVE`, `SC_MINIMIZE`, `SC_MAXIMIZE`, `SC_CLOSE`, `SC_RESTORE`, `SC_KEYMENU`, `SC_MOUSEMENU` are swallowed.
- `Closing` is cancelled unless the app itself closes the window or the session is ending.
- Windows are rebuilt on `DisplaySettingsChanged`.

**Layout**: large clock (server time "HH:MM", 64pt) → state badge icon in the state colour → Title (44) → Detail (24) → code field → buttons → status line (20) → "Shut down" at the bottom.

**Titles and details by state** (`Strings.LockTitle` / `LockDetail`)

| State | Title | Detail |
|---|---|---|
| limit | "Your time for today is up" | "See you tomorrow! Your parent can add time with a code." (or "See you tomorrow!" without the code field) |
| night | "Time to sleep" | "The computer unlocks at {night_end}." (or "…in the morning.") |
| manual | "Your parent locked the computer" | none |
| pause | "Paused — time is not counted" | "Left today: {dur}" |
| server_unreachable | "No connection to your parent's server" | "Your parent can unlock the computer with the code from their phone." / "The computer unlocks when the connection is back." |
| network_down | "This computer is not connected to a network" | "It unlocks once it reaches your parent's server." |
| device_unpaired | "This computer is not linked to your parent's panel" | "…unlock it with the code … and pair it again." / "Your parent needs to pair it again." |

The last three are the watchdog's own fail-closed locks: no server answer since start or for more than 30 s, measured on a monotonic clock.

**Controls by state**
- Code field: "Enter the code from your parent" plus a "Check" button, shown when `show_totp_field`. When offline it is shown only if the watchdog holds the TOTP secret.
- "Try again": offline locks only.
- "Back to the computer": pause only; sends `pause_toggle {paused:false}`.

**Phases** (`LockViewModel`)
- Locked.
- GrantPending: "Checking the code…".
- GrantApplied: e.g. "1 h added." / "You can use the computer until HH:MM." / "Your parent removed the lock." / "Unlocked for X (without a server connection).", plus "The computer will unlock in a moment." This stays on screen at least 4 s before the unlock.
- ConfirmShutdown: "Shut down the computer?" with Shut down / Cancel, drawn on the overlay (a system MessageBox fought the topmost windows for focus).

**Error and status messages**: "The code has 6 digits.", "Wrong code. Try again.", "Too many attempts. Wait N s/min." (minutes shown from 120 s up), "…has not received the parent's code", "No connection to the server…", "Could not check the code…", "Reconnecting…", "No connection to the Vigil service.", "Lost the connection…", "Could not shut down the computer."

**Code field behaviour**
- ASCII digits only, at most 6, displayed as "123 456".
- Paste keeps only the digits. Space is swallowed. Enter triggers Check.
- Esc clears the code in Locked, or cancels the shutdown question.
- The field refocuses when it becomes visible again. Logical focus is set in every window; keyboard focus only in the active one, so monitors don't fight.
- The IPC reply has a 30 s timeout.

**Keyboard hook** (`KeyboardBlocker.cs`, `WH_KEYBOARD_LL`, key-down only — `WM_KEYDOWN`/`WM_SYSKEYDOWN`). Blocked keys, exactly:
- LWin and RWin (so every Win+ combination).
- Alt+Tab, Alt+F4, Alt+Esc, Alt+Space. Alt is read from `LLKHF_ALTDOWN`.
- Ctrl+Esc, which also covers Ctrl+Shift+Esc. Ctrl is read from `GetKeyState(VK_CONTROL)`.
- F1, F11, F12.

PrintScreen is allowed. Ctrl+Alt+Del cannot be blocked; the installer sets the per-user policies `DisableTaskMgr` and `DisableChangePassword` instead. Alt+F4 and Alt+Space are also swallowed in the window's `PreviewKeyDown`.

**Topmost enforcement** (`TopmostEnforcer.cs`) runs every **500 ms**:
1. `WindowFrame.Restore`: restore if minimised, then `SetWindowPos(HWND_TOPMOST, …, SWP_NOACTIVATE|SWP_SHOWWINDOW)`, adding `NOMOVE|NOSIZE` when the window is already in place.
2. If another window has the foreground: `AttachThreadInput` to the foreground thread, then `SetForegroundWindow` and `BringWindowToTop`, then detach.
3. `TaskbarHider.Hide()`.

**Taskbar hiding** (`TaskbarHider.cs`)
- Hide: `ShowWindow(SW_HIDE)` on `FindWindow("Shell_TrayWnd")`, `FindWindow("Start")`, and every `Shell_SecondaryTrayWnd` found with `FindWindowEx`.
- Restore: for each of those, `SW_SHOW` plus `SetWindowPos(…SWP_FRAMECHANGED|SWP_SHOWWINDOW)`, then `PostMessage(WM_SETTINGCHANGE)` to the tray (needed on Windows 11).
- `RestoreAll` also runs at UI startup, in case a killed instance left the taskbar hidden.

**Shutdown, logoff and pipe loss**
- The "Shut down" button calls `SystemShutdown.PowerOff`: enable `SeShutdownPrivilege`, then `ExitWindowsEx(EWX_SHUTDOWN|EWX_POWEROFF, SHTDN_REASON_MAJOR_OTHER|SHTDN_REASON_FLAG_PLANNED)`. The authors moved away from `shutdown.exe` because it failed silently.
- `SessionEnding` sets `Quitting`, so the windows are allowed to close.
- The watchdog sends `/v1/goodbye` with reason `shutdown` or `service_stop`. UI exits during a session end are not counted as kills.
- Pipe to the watchdog lost while locked: the UI stays locked. While unlocked: the UI quits after 30 s.

**Tray** (`TrayIcon.cs`): a left click toggles pause. Tooltip: "Remaining: X · click to pause", "No limit · click to pause" (when `minutes_remaining` is 0 while unlocked), or a disconnected message.

## 10. Their tests, to mirror in `node --test`

- **`test_lock_logic`**: priority manual > night > limit > pause; limit override adds minutes; a night extension suppresses night; night crosses midnight; Fri–Sun use the weekend limit; per-day limits; night belongs to its evening (Fri 23:00–09:00); `night_start` before noon means after midnight; a night inside one evening; night start for grants, including after midnight; night grant counted from that evening's start; `local_to_utc` across DST (repeated and skipped hour); night shift lasts real minutes across autumn and spring changes; a night starting in the skipped hour; a night spanning the autumn change ends by the wall clock; limit 0 means no limit (night, manual and pause still apply).
- **`test_heartbeat`**: 12×5 s = 60 s; fractional carry (10×5.3 s = 53 s); inactive sessions don't count; a 1 h gap counts 0; the limit locks and freezes the counter; a TOTP grant extends the limit; a night extension survives midnight; forged heartbeats cannot stall the counter; an expired extension is not carried over; the admin sees and clears an extension after midnight; TOTP replay is rejected; the lockout sequence is [60, 300, 900, 900]; a lockout blocks even a valid code until it expires; settings apply on the next heartbeat (no cache); the server sends codes, not sentences; `night_end_local` is correct after midnight; real seconds are counted across DST changes.
- **`test_auth`**: a signed request is accepted; missing signature, wrong key, tampered body, and a signature for a different path are rejected; a replayed nonce is rejected; an old timestamp is rejected; a rejected request doesn't burn its nonce; every `/v1` response carries `X-Server-Time`; a watchdog ahead of the server recovers using that time.
- **`test_pairing`**: no code → 404; pairing adds a device and the code is single-use; re-pairing rotates only that device's key; exactly one target is required; an unpaired device is rejected while the child's other devices keep working; 5 wrong codes invalidate the code; expiry; a new code replaces the old; the code must be a string; a new device needs a name.
- **`test_offline`**: the secret is sent only when the fingerprint differs; never without a fingerprint; a regenerated secret reaches the watchdog; an offline grant is logged once and burns its step; bad grants are rejected; a future step burns at most current+1; the same code on two PCs counts as two unlocks.
- **`test_tamper`**: steady heartbeats raise nothing; a same-boot restart without goodbye is tamper; a reboot is not; clean shutdown; `service_stop` alerts once; a silent watchdog is tamper; offline with retries is informational; sleep doesn't count; incomplete telemetry → 422; heartbeats without telemetry still work; a bad goodbye reason is rejected; the lockscreen kill loop is an alert; an unknown event type is rejected; offline is stamped when the outage began; guardian events are stamped, deduplicated and validated; sleep or Fast Startup becomes a shutdown plus a start; a short sleep with a slow server leaves no entry.
- **`test_clock`**: offset maths from the four timestamps; untrustworthy NTP replies ignored; real UDP; one alert per episode; within 60 s counts as in sync; an empty server disables the check; drift is blamed on the PC only when NTP confirms the server clock; status and settings validation; the wizard saves, defaults and rejects NTP servers.

Their test harness (`conftest.Watchdog`) signs each request and verifies the response signature on every call. It is worth copying.

## 11. Suspicious content

I found no prompt injection: no hidden or encoded instructions, nothing addressed to an agent in HTML/JS, comments or docs. I grepped for typical injection phrases and read every file listed above.

`CLAUDE.md` is AI-directed by design ("Vigil — notes for Claude"). It contains instructions for an agent working on *their* repository, which I did not follow. Examples:
- "Commit with `-c user.name=Derester -c user.email=351725681+deresterr@users.noreply.github.com`"
- Push branches and read CI; delete CI artifacts.
- `force-with-lease` procedures.
- Run `pip install -r requirements-dev.txt && pytest`.
- Run `vigil_ui.exe --standalone-test …`; "never kill it".

`CONTRIBUTING.md:56` confirms this file is meant for AI-assisted development. I'd call it benign, but it is agent-addressed and should not be followed in our project.

No other `.github` files or docs contained agent-directed text.
