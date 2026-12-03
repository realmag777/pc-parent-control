# Deploy PC Parent Control

Three parts: the **server** on your VPS (panel + API, behind HTTPS), **pc-parent-control.exe**
on the child's Windows PC, and optionally the **MCP server** for your AI agent.

## 1. Server (VPS)

Requirements: a Linux VPS with Docker and Docker Compose, a subdomain pointing to it
(e.g. `kids.example.com`), ports 80/443 open.

```bash
# copy the server/ folder from the release to the VPS, then:
cd server
cp .env.example .env        # set TIMEZONE; TRUST_PROXY=1 when behind the proxy
docker compose up -d --build
curl -s http://127.0.0.1:8300/health    # {"ok":true,"setup":false}
```

The container listens on `127.0.0.1:8300` only. Put an HTTPS reverse proxy in front.
With Caddy (gets Let's Encrypt certificates by itself), `/etc/caddy/Caddyfile`:

```
kids.example.com {
    reverse_proxy 127.0.0.1:8300
}
```

`systemctl reload caddy`. nginx + certbot works the same way (proxy to 127.0.0.1:8300,
pass `X-Forwarded-For` and `X-Forwarded-Proto`).

Data lives in the Docker volume `pcdata` (one SQLite file). Backup:

```bash
docker run --rm -v server_pcdata:/d -v "$PWD":/b alpine cp /d/pc-parent-control.sqlite /b/pc-parent-control-$(date +%F).sqlite
```

## 2. First run of the panel

Open `https://kids.example.com`. The first-run page asks for:
- the panel password (8+ characters),
- the time zone (the schedule uses it, not the PC's own setting),
- the child's name,
- an **emergency code** (4–12 digits): typed on the lock screen, works even when the
  PC has no internet. You can dictate it by phone. Change it any time in Settings.

Then in **Settings**: scan the QR code with Google Authenticator (or any TOTP app).
Its 6-digit code also unlocks the PC offline, and each code works once.

## 3. The child's PC (Windows 10/11, 64-bit)

1. Panel → **Now** → **+ Add computer** → give it a name → you get an 8-digit code
   (valid 10 minutes).
2. Copy `pc-parent-control.exe` to the child's PC (USB stick, download, anything) and
   double-click it. Windows asks for administrator rights (UAC): enter yours.
3. Wizard:
   - **Step 1**: server address (`kids.example.com`) and the code.
   - **Step 2**: whose account gets the limits. Best: a separate standard account for
     the child (the wizard can create one). If the child's account is an
     administrator, the child can remove the program; the wizard warns about it.
   - **Step 3**: protections (Task Manager off for the child, sticky-keys tricks off,
     keep working in Safe Mode). All on by default.
   - **Install**. The PC shows up as online in the panel within seconds.

Your own Windows account is never locked (only the child's account is).

### Updating, re-pairing, removing
Run the new `pc-parent-control.exe` as administrator → menu: **Update / repair**, **Pair again**,
**Uninstall**. Or from an administrator command prompt:

```bat
pc-parent-control.exe repair
pc-parent-control.exe repair --code 12345678
pc-parent-control.exe uninstall
pc-parent-control.exe verify
```

## 4. Everyday control

**Panel** (works on a phone): lock now, open for 30/60/120 min, add time to today's
limit, back to the schedule; weekly schedule ("16:00-20:00, 21:00-22:00" per day +
daily limit); blocked sites, blocked programs, internet off, the message on the lock
screen, "lock completely when the server is unreachable for N minutes"; journal with
alerts (tampering, code unlocks, logins).

**On the locked PC**: the parent types the authenticator code or the emergency code and
picks 30 min / 1 h / 2 h / 4 h.

## 5. MCP (your AI agent)

Panel → **Settings** → **Access for an MCP agent** → **Create a new key** (shown once).
On the machine where your agent runs:

```bash
cd server && npm install
# Claude Code:
claude mcp add parental-control \
  -e CONTROL_URL=https://kids.example.com -e API_TOKEN=<key> \
  -- node /full/path/to/server/src/mcp.js
```

Tools: `get_status`, `lock_computer`, `unlock_for`, `add_time`, `back_to_schedule`,
`set_schedule`, `set_controls`, `get_unlock_code`, `set_emergency_code`, `get_journal`,
`confirm_alerts`, `add_computer`. Children are addressed by name.

## 6. What it cannot do (be aware)

- A child with **administrator rights** can get around any program like this one; it
  only makes it harder and alerts you. Give the child a standard account.
- Ctrl+Alt+Del cannot be blocked; Task Manager is disabled by policy instead.
- Booting another OS from USB, Windows Recovery with an admin password, or a factory
  reset bypass everything: set a BIOS/UEFI password and disable USB boot if needed.
- Site blocking uses the hosts file and turns off DNS-over-HTTPS in Chrome, Edge,
  Firefox and Brave by policy. Other browsers with their own DNS, VPN apps or proxies
  can bypass it — block those programs too.
- "Internet off" is a Windows Firewall rule for the child's account; it does nothing
  if Windows Firewall is replaced by another firewall.
- The lock screen is a top-most window, not a separate secure desktop.

## 7. Troubleshooting

On the PC (readable by administrators): `C:\ProgramData\PC Parent Control\agent.log`,
`install.log`, `guardian.log`. `pc-parent-control.exe verify` lists every check.
On the server: `docker compose logs -f`.
