//! Site and app controls, applied only while the child's session is active.
//! Sites: managed block in the hosts file. Apps: terminate matching processes in
//! the child's session (never in the parent's, never our own exe).
//! Internet-off and browser DNS-over-HTTPS policies arrive in phase F.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use super::session;
use crate::brand;
use crate::core::blocklist;
use crate::core::protocol::Enforcement;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn hosts_path() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    PathBuf::from(root).join(r"System32\drivers\etc\hosts")
}

#[derive(Default)]
pub struct Enforcer {
    applied_sites: Option<Vec<String>>,
    last_app_sweep_ms: u64,
}

impl Enforcer {
    /// Returns log lines describing what changed.
    pub fn apply(&mut self, e: &Enforcement, child_session: Option<u32>, mono_ms: u64) -> Vec<String> {
        let mut log = Vec::new();
        let want: Vec<String> = if child_session.is_some() { e.sites.clone() } else { Vec::new() };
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
                    self.applied_sites = Some(want);
                }
                Err(err) => log.push(format!("hosts read failed: {err}")),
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
        log
    }

    /// Remove our hosts block (service stop / uninstall).
    pub fn clear(&mut self) {
        if let Ok(cur) = std::fs::read_to_string(hosts_path()) {
            let next = blocklist::strip_managed(&cur);
            if next != cur {
                let _ = std::fs::write(hosts_path(), next);
            }
        }
        self.applied_sites = None;
    }
}
