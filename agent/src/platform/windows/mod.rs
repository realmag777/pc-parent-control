//! Windows platform: service, lock UI, protected storage, enforcement.

pub mod dpapi;
pub mod enforce;
pub mod install;
pub mod pipe;
pub mod reg;
pub mod selftest;
pub mod service;
pub mod session;
pub mod setup;
pub mod strings;
pub mod ui;
pub mod util;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::brand;

pub fn data_dir() -> PathBuf {
    let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into());
    PathBuf::from(base).join(brand::DATA_SUBDIR)
}

pub fn install_dir() -> PathBuf {
    let base = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    PathBuf::from(base).join(brand::INSTALL_SUBDIR)
}

/// Non-secret settings written by the installer (`config.json` in the data dir).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalConfig {
    pub server_url: String,
    /// The child's account SID; None = every interactive session is the child's.
    #[serde(default)]
    pub child_sid: Option<String>,
    /// What the installer applied (the guardian and uninstall need to know).
    #[serde(default)]
    pub protections: install::Protections,
}

impl LocalConfig {
    pub fn path() -> PathBuf {
        data_dir().join("config.json")
    }

    pub fn load() -> Option<LocalConfig> {
        serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()
    }
}

/// Append-only log with one rotation at 1 MB.
pub struct Logger {
    path: PathBuf,
}

impl Logger {
    pub fn new(name: &str) -> Logger {
        Logger { path: data_dir().join(name) }
    }

    pub fn line(&self, msg: &str) {
        use std::io::Write;
        if std::fs::metadata(&self.path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
            let _ = std::fs::rename(&self.path, self.path.with_extension("log.1"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let now = crate::core::time::iso_utc(service::pc_utc_ms());
            let _ = writeln!(f, "{now} {msg}");
        }
    }
}

/// Is this process elevated?
pub fn is_elevated() -> bool {
    session::is_elevated(std::process::id()).unwrap_or(false)
}

/// Re-run this exe elevated (UAC prompt) with the same arguments; returns its exit code.
pub fn relaunch_elevated(args: &[String]) -> Option<i32> {
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().ok()?;
    let params: String = args.iter().map(|a| format!("\"{}\"", a.replace('"', ""))).collect::<Vec<_>>().join(" ");
    let (wexe, wparams, verb) = (util::wide(&exe.to_string_lossy()), util::wide(&params), util::wide("runas"));
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = wexe.as_ptr();
        sei.lpParameters = wparams.as_ptr();
        sei.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut sei) == 0 || sei.hProcess.is_null() {
            return None;
        }
        let h = util::Handle(sei.hProcess);
        WaitForSingleObject(h.0, INFINITE);
        let mut code = 1u32;
        GetExitCodeProcess(h.0, &mut code);
        Some(code as i32)
    }
}

/// Drop the console window when started by double-click (we own the console).
pub fn hide_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut list = [0u32; 4];
    if unsafe { GetConsoleProcessList(list.as_mut_ptr(), list.len() as u32) } <= 1 {
        unsafe { FreeConsole() };
    }
}
