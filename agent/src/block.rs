//! Targeted blocking (optional mode, independent of the full-screen wall):
//!   * sites  — redirect domains to 127.0.0.1 via the Windows hosts file
//!   * apps   — terminate processes whose exe name is on the list, each poll
//!
//! SAFETY: in safe/test mode this NEVER edits the hosts file and NEVER kills a
//! process — it only logs "WOULD BLOCK" / "WOULD KILL". Real enforcement needs
//! the agent to run elevated (hosts is writable only by admin/SYSTEM).

use serde::{Deserialize, Serialize};

use crate::lock::logln;

pub const HOSTS_PATH: &str = r"C:\Windows\System32\drivers\etc\hosts";
const BEGIN: &str = "# >>> parental-control blocklist (managed) >>>";
const END: &str = "# <<< parental-control blocklist (managed) <<<";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Blocklist {
    #[serde(default)]
    pub sites: Vec<String>,
    #[serde(default)]
    pub apps: Vec<String>,
}

/// Build the managed hosts block for the given domains (apex + www.).
fn managed_block(sites: &[String]) -> String {
    let mut out = String::new();
    out.push_str(BEGIN);
    out.push_str("\r\n");
    for raw in sites {
        let d = raw.trim().trim_start_matches("https://").trim_start_matches("http://");
        let d = d.split('/').next().unwrap_or(d).trim();
        if d.is_empty() {
            continue;
        }
        out.push_str(&format!("127.0.0.1 {d}\r\n"));
        if !d.starts_with("www.") {
            out.push_str(&format!("127.0.0.1 www.{d}\r\n"));
        }
    }
    out.push_str(END);
    out.push_str("\r\n");
    out
}

/// Strip any existing managed block from hosts content.
fn strip_managed(content: &str) -> String {
    let mut result = String::new();
    let mut skipping = false;
    for line in content.lines() {
        let t = line.trim();
        if t == BEGIN {
            skipping = true;
            continue;
        }
        if t == END {
            skipping = false;
            continue;
        }
        if !skipping {
            result.push_str(line);
            result.push_str("\r\n");
        }
    }
    result
}

/// Apply the site blocklist to the hosts file (or log it in safe mode).
pub fn apply_sites(sites: &[String], safe: bool) {
    let block = managed_block(sites);
    if safe {
        if sites.is_empty() {
            logln("[SAFE MODE] WOULD CLEAR blocked sites from hosts");
        } else {
            logln(&format!(
                "[SAFE MODE] WOULD BLOCK sites ({}) via hosts:\n{}",
                sites.len(),
                block.trim_end()
            ));
        }
        return;
    }
    let existing = std::fs::read_to_string(HOSTS_PATH).unwrap_or_default();
    let mut base = strip_managed(&existing);
    if !sites.is_empty() {
        if !base.ends_with("\r\n") {
            base.push_str("\r\n");
        }
        base.push_str(&block);
    }
    match std::fs::write(HOSTS_PATH, base) {
        Ok(_) => {
            logln(&format!("applied {} blocked site(s) to hosts", sites.len()));
            flush_dns();
        }
        Err(e) => logln(&format!(
            "could not write hosts ({e}). Agent must run elevated/as service to block sites."
        )),
    }
}

fn flush_dns() {
    let _ = std::process::Command::new("ipconfig").arg("/flushdns").output();
}

/// Terminate any running process whose exe name matches the app blocklist
/// (or log it in safe mode). Matching is case-insensitive on the file name.
pub fn enforce_apps(apps: &[String], safe: bool) {
    if apps.is_empty() {
        return;
    }
    let wanted: Vec<String> = apps.iter().map(|a| a.to_lowercase()).collect();
    for (pid, name) in list_processes() {
        let lname = name.to_lowercase();
        if wanted.iter().any(|w| &lname == w) {
            if safe {
                logln(&format!("[SAFE MODE] WOULD KILL {name} (pid {pid})"));
            } else {
                kill(pid);
                logln(&format!("terminated blocked app {name} (pid {pid})"));
            }
        }
    }
}

// --- process enumeration / termination -------------------------------------

#[cfg(windows)]
fn list_processes() -> Vec<(u32, String)> {
    use winapi::um::handleapi::CloseHandle;
    use winapi::um::tlhelp32::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                out.push((entry.th32ProcessID, name));
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

#[cfg(windows)]
fn kill(pid: u32) {
    use winapi::um::handleapi::CloseHandle;
    use winapi::um::processthreadsapi::{OpenProcess, TerminateProcess};
    use winapi::um::winnt::PROCESS_TERMINATE;
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !h.is_null() {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
fn list_processes() -> Vec<(u32, String)> {
    Vec::new()
}

#[cfg(not(windows))]
fn kill(_pid: u32) {}
