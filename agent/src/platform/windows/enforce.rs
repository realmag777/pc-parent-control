//! Site, program and internet controls, applied only while the child's session is
//! active and removed when it is not (the parent's own session stays untouched).
//!
//! * Sites: managed block in the hosts file, plus browser policies that turn off
//!   their built-in DNS-over-HTTPS (otherwise Chrome/Edge/Firefox/Brave bypass hosts).
//! * Programs: DisallowRun policy in the child's hive (Explorer refuses to start
//!   them) and a sweep that closes them in the child's session every 2 s.
//! * Internet off: an outbound Windows Firewall block rule scoped to the child's
//!   account SID (the service and other accounts keep their network).

use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use super::{reg, session};
use crate::brand;
use crate::core::blocklist;
use crate::core::protocol::Enforcement;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const FIREWALL_RULE: &str = "Blocker: internet off for the child";
const POL_EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";

/// (key under HKLM, value, type-and-data) of each browser's DoH switch.
enum PolVal {
    Sz(&'static str),
    Dword(u32),
}
const DOH_POLICIES: [(&str, &str, PolVal); 5] = [
    (r"SOFTWARE\Policies\Google\Chrome", "DnsOverHttpsMode", PolVal::Sz("off")),
    (r"SOFTWARE\Policies\Microsoft\Edge", "DnsOverHttpsMode", PolVal::Sz("off")),
    (r"SOFTWARE\Policies\BraveSoftware\Brave", "DnsOverHttpsMode", PolVal::Sz("off")),
    (r"SOFTWARE\Policies\Mozilla\Firefox\DNSOverHTTPS", "Enabled", PolVal::Dword(0)),
    (r"SOFTWARE\Policies\Mozilla\Firefox\DNSOverHTTPS", "Locked", PolVal::Dword(1)),
];

pub fn hosts_path() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    PathBuf::from(root).join(r"System32\drivers\etc\hosts")
}

fn powershell(script: &str) -> Result<(), String> {
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("powershell: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("failed").to_string())
    }
}

pub fn browser_doh(off: bool) {
    for (key, name, val) in DOH_POLICIES {
        if off {
            match val {
                PolVal::Sz(s) => reg::set_sz(reg::hklm(), key, name, s),
                PolVal::Dword(d) => reg::set_dword(reg::hklm(), key, name, d),
            };
        } else {
            reg::delete_value(reg::hklm(), key, name);
        }
    }
}

/// Program block list in the child's live hive (HKU\<sid>); empty list removes it.
pub fn disallow_run(child_sid: &str, apps: &[String]) {
    let base = format!(r"{child_sid}\{POL_EXPLORER}");
    let list = format!(r"{base}\DisallowRun");
    reg::delete_tree(reg::hku(), &list);
    if apps.is_empty() {
        reg::delete_value(reg::hku(), &base, "DisallowRun");
        return;
    }
    reg::set_dword(reg::hku(), &base, "DisallowRun", 1);
    for (i, app) in apps.iter().enumerate() {
        reg::set_sz(reg::hku(), &list, &(i + 1).to_string(), app);
    }
}

pub fn firewall_block(child_sid: &str, on: bool) -> Result<(), String> {
    let remove = format!("Remove-NetFirewallRule -DisplayName '{FIREWALL_RULE}' -ErrorAction SilentlyContinue");
    if !on {
        // A missing rule is not an error (PowerShell would still exit 1 for it).
        return powershell(&format!("{remove}; exit 0"));
    }
    // SID strings only contain [S0-9-]; anything else is refused.
    if !child_sid.chars().all(|c| c == 'S' || c == '-' || c.is_ascii_digit()) {
        return Err("bad SID".into());
    }
    powershell(&format!(
        "{remove}; New-NetFirewallRule -DisplayName '{FIREWALL_RULE}' -Direction Outbound -Action Block \
         -Profile Any -LocalUser 'O:LSD:(A;;CC;;;{child_sid})' -Enabled True | Out-Null"
    ))
}

#[derive(Default)]
pub struct Enforcer {
    applied_sites: Option<Vec<String>>,
    applied_apps: Option<Vec<String>>,
    applied_internet_off: Option<bool>,
    last_app_sweep_ms: u64,
}

impl Enforcer {
    /// Returns log lines describing what changed.
    pub fn apply(&mut self, e: &Enforcement, child_session: Option<u32>, child_sid: Option<&str>, mono_ms: u64) -> Vec<String> {
        let mut log = Vec::new();
        let active = child_session.is_some();

        // Sites: hosts + browser DoH policies.
        let want: Vec<String> = if active { e.sites.clone() } else { Vec::new() };
        if self.applied_sites.as_ref() != Some(&want) {
            let path = hosts_path();
            match std::fs::read_to_string(&path) {
                Ok(cur) => {
                    let next = blocklist::apply(&cur, &want);
                    if next != cur {
                        match std::fs::write(&path, next) {
                            Ok(()) => {
                                let _ = std::process::Command::new("ipconfig").arg("/flushdns").creation_flags(CREATE_NO_WINDOW).output();
                                log.push(format!("hosts: {} blocked site(s)", want.len()));
                            }
                            Err(err) => log.push(format!("hosts write failed: {err}")),
                        }
                    }
                    browser_doh(!want.is_empty());
                    self.applied_sites = Some(want);
                }
                Err(err) => log.push(format!("hosts read failed: {err}")),
            }
        }

        // Programs: DisallowRun in the child's hive (needs a known child account).
        let want_apps: Vec<String> = if active { e.apps.clone() } else { Vec::new() };
        if let Some(sid) = child_sid {
            if self.applied_apps.as_ref() != Some(&want_apps) {
                disallow_run(sid, &want_apps);
                log.push(format!("DisallowRun: {} program(s)", want_apps.len()));
                self.applied_apps = Some(want_apps);
            }
        }
        if let Some(sid) = child_session {
            if !e.apps.is_empty() && mono_ms.saturating_sub(self.last_app_sweep_ms) >= 2000 {
                self.last_app_sweep_ms = mono_ms;
                for (pid, name) in session::processes_in_session(sid) {
                    let lname = name.to_ascii_lowercase();
                    if lname == brand::EXE_NAME {
                        continue;
                    }
                    if e.apps.iter().any(|a| a.eq_ignore_ascii_case(&lname)) && session::terminate(pid) {
                        log.push(format!("closed blocked app {name} (pid {pid})"));
                    }
                }
            }
        }

        // Internet off: only with a known child account (never block everyone).
        let want_off = active && e.internet_off;
        if self.applied_internet_off != Some(want_off) {
            match child_sid {
                Some(sid) => match firewall_block(sid, want_off) {
                    Ok(()) => {
                        log.push(format!("internet for the child: {}", if want_off { "off" } else { "on" }));
                        self.applied_internet_off = Some(want_off);
                    }
                    Err(err) => {
                        log.push(format!("firewall rule failed: {err}"));
                        self.applied_internet_off = Some(want_off); // do not retry every tick
                    }
                },
                None => {
                    if want_off {
                        log.push("internet off needs a separate child account; skipped".into());
                    }
                    self.applied_internet_off = Some(want_off);
                }
            }
        }
        log
    }

    /// Remove everything we applied (service stop / uninstall).
    pub fn clear(&mut self, child_sid: Option<&str>) {
        if let Ok(cur) = std::fs::read_to_string(hosts_path()) {
            let next = blocklist::strip_managed(&cur);
            if next != cur {
                let _ = std::fs::write(hosts_path(), next);
            }
        }
        browser_doh(false);
        if let Some(sid) = child_sid {
            disallow_run(sid, &[]);
            let _ = firewall_block(sid, false);
        }
        *self = Enforcer::default();
    }
}
