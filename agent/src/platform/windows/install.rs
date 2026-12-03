//! Install, uninstall, verify, repair and the guardian task.
//! Based on docs/vigil-port/install.md, simplified on purpose:
//! * no hardened service DACL and no "run as SYSTEM" task dance — a standard-user
//!   child cannot stop services anyway, and an admin child defeats any user-mode
//!   protection (vigil says so too); the guardian repairs what an admin changes;
//! * policies only in the child's own hive (not the Default profile);
//! * one exe for everything, so the guardian's hash covers the whole program.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::Duration;

use sha2::{Digest, Sha256};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceErrorControl, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
use windows_sys::Win32::NetworkManagement::NetManagement::{
    NetLocalGroupAddMembers, NetUserAdd, LOCALGROUP_MEMBERS_INFO_0, UF_DONT_EXPIRE_PASSWD, UF_PASSWD_NOTREQD, UF_SCRIPT,
    USER_INFO_1, USER_PRIV_USER,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSidToSidW, SetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetSecurityDescriptorDacl, LookupAccountNameW, LookupAccountSidW, ACL, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, SID_NAME_USE,
};

use super::dpapi::SecretStore;
use super::reg::{self, UserHive};
use super::session;
use super::util::{from_wide_buf, sid_to_string, wide, SecDesc};
use super::{data_dir, install_dir, LocalConfig, Logger};
use crate::brand;
use crate::core::agent::{pair, PairError, STORE_KEY};
use crate::platform::http::UreqTransport;

/// Data folder: SYSTEM and Administrators full, authenticated users read/execute.
const DATA_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;AU)";
const STORE_GUARDIAN: &str = "guardian";
const SAFEBOOT: [&str; 2] = [
    r"SYSTEM\CurrentControlSet\Control\SafeBoot\Minimal",
    r"SYSTEM\CurrentControlSet\Control\SafeBoot\Network",
];
const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";
const POL_SYSTEM: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\System";
/// (key, value when installed, Windows default) for accessibility shortcut tricks.
const ACCESSIBILITY: [(&str, &str, &str); 4] = [
    (r"Control Panel\Accessibility\StickyKeys", "506", "510"),
    (r"Control Panel\Accessibility\Keyboard Response", "122", "126"),
    (r"Control Panel\Accessibility\ToggleKeys", "58", "62"),
    (r"Control Panel\Accessibility\MouseKeys", "58", "62"),
];

// ---------------------------------------------------------------------------
// Options and accounts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Protections {
    /// DisableTaskMgr + DisableChangePassword in the child's hive.
    #[serde(default = "yes")]
    pub task_manager: bool,
    /// Accessibility shortcut tricks (sticky keys etc.) off in the child's hive.
    #[serde(default = "yes")]
    pub shortcuts: bool,
    /// The service also runs in Safe Mode.
    #[serde(default = "yes")]
    pub safe_mode: bool,
}

fn yes() -> bool {
    true
}

impl Default for Protections {
    fn default() -> Self {
        Protections { task_manager: true, shortcuts: true, safe_mode: true }
    }
}

#[derive(Debug, Clone)]
pub enum Child {
    /// Existing account by SID.
    Existing(String),
    /// Create a standard account.
    Create { name: String, password: String },
    /// Every signed-in user is treated as the child (single shared account).
    Everyone,
}

#[derive(Debug, Clone)]
pub struct Account {
    pub sid: String,
    pub name: String,
    pub admin: bool,
    pub is_me: bool,
}

unsafe fn sid_name(sid: &str) -> Option<String> {
    let mut psid = null_mut();
    if ConvertStringSidToSidW(wide(sid).as_ptr(), &mut psid) == 0 {
        return None;
    }
    let (mut name, mut dom) = ([0u16; 256], [0u16; 256]);
    let (mut nl, mut dl) = (name.len() as u32, dom.len() as u32);
    let mut use_: SID_NAME_USE = 0;
    let ok = LookupAccountSidW(null(), psid, name.as_mut_ptr(), &mut nl, dom.as_mut_ptr(), &mut dl, &mut use_);
    LocalFree(psid as _);
    (ok != 0).then(|| from_wide_buf(&name))
}

pub fn current_user_sid() -> Option<String> {
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return None;
        }
        let tok = super::util::Handle(tok);
        super::util::token_user_sid(tok.0)
    }
}

/// Local interactive accounts that have a profile (ProfileList), by SID.
pub fn accounts() -> Vec<Account> {
    let me = current_user_sid().unwrap_or_default();
    let mut out = Vec::new();
    for sid in reg::subkeys(reg::hklm(), r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList") {
        if !sid.starts_with("S-1-5-21-") {
            continue;
        }
        let rid = sid.rsplit('-').next().unwrap_or("");
        if ["500", "501", "503", "504"].contains(&rid) {
            continue;
        }
        if let Some(name) = unsafe { sid_name(&sid) } {
            let admin = session::is_local_admin(&sid).unwrap_or(false);
            out.push(Account { is_me: sid.eq_ignore_ascii_case(&me), sid, name, admin });
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Account name rules (vigil's LocalAccounts.NameProblem).
pub fn name_problem(name: &str) -> Option<&'static str> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 20 {
        return Some("1–20 characters");
    }
    if n.chars().any(|c| "\"/\\[]:;|=,+*?<>@".contains(c) || c.is_control()) {
        return Some("no special characters");
    }
    if n.chars().all(|c| c == '.' || c == ' ') {
        return Some("not only dots or spaces");
    }
    None
}

unsafe fn account_sid(name: &str) -> Option<String> {
    let mut sid = vec![0u8; 256];
    let mut sl = sid.len() as u32;
    let mut dom = [0u16; 256];
    let mut dl = dom.len() as u32;
    let mut use_: SID_NAME_USE = 0;
    if LookupAccountNameW(null(), wide(name).as_ptr(), sid.as_mut_ptr() as _, &mut sl, dom.as_mut_ptr(), &mut dl, &mut use_) == 0 {
        return None;
    }
    sid_to_string(sid.as_mut_ptr() as _)
}

/// Create a standard local account with a profile; returns its SID.
pub fn create_child(name: &str, password: &str) -> Result<String, String> {
    if let Some(p) = name_problem(name) {
        return Err(format!("account name: {p}"));
    }
    unsafe {
        let mut wname = wide(name.trim());
        let mut wpw = wide(password);
        let mut info: USER_INFO_1 = std::mem::zeroed();
        info.usri1_name = wname.as_mut_ptr();
        info.usri1_password = wpw.as_mut_ptr();
        info.usri1_priv = USER_PRIV_USER;
        info.usri1_flags = UF_SCRIPT | UF_DONT_EXPIRE_PASSWD | if password.is_empty() { UF_PASSWD_NOTREQD } else { 0 };
        let mut perr = 0u32;
        let rc = NetUserAdd(null(), 1, &info as *const _ as *const u8, &mut perr);
        if rc != 0 && rc != 2224 {
            return Err(match rc {
                2245 => "Windows here requires a password for new accounts (password policy); enter one".into(),
                2202 => "the account name is not valid".into(),
                5 => "access denied (run setup as administrator)".into(),
                _ => format!("Windows refused to create the account (error {rc})"),
            });
        }
        let sid = account_sid(name.trim()).ok_or("cannot resolve the new account")?;
        // Members of "Users" (name localized; looked up from S-1-5-32-545).
        if let Some(group) = sid_name("S-1-5-32-545") {
            let mut psid = null_mut();
            if ConvertStringSidToSidW(wide(&sid).as_ptr(), &mut psid) != 0 {
                let m = LOCALGROUP_MEMBERS_INFO_0 { lgrmi0_sid: psid };
                NetLocalGroupAddMembers(null(), wide(&group).as_ptr(), 0, &m as *const _ as *const u8, 1);
                LocalFree(psid as _);
            }
        }
        let mut path = [0u16; 260];
        let _ = windows_sys::Win32::UI::Shell::CreateProfile(wide(&sid).as_ptr(), wide(name.trim()).as_ptr(), path.as_mut_ptr(), path.len() as u32);
        Ok(sid)
    }
}

// ---------------------------------------------------------------------------
// Pieces
// ---------------------------------------------------------------------------

pub fn exe_path() -> PathBuf {
    install_dir().join(brand::EXE_NAME)
}

fn backup_path() -> PathBuf {
    data_dir().join("backup").join(brand::EXE_NAME)
}

pub fn sha256_file(p: &Path) -> Option<String> {
    let b = std::fs::read(p).ok()?;
    Some(Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect())
}

fn set_dacl(path: &Path, sddl: &str) -> Result<(), String> {
    let sd = SecDesc::from_sddl(sddl).map_err(|e| format!("sddl {e}"))?;
    unsafe {
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl: *mut ACL = null_mut();
        GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted);
        let rc = SetNamedSecurityInfoW(
            wide(&path.to_string_lossy()).as_ptr() as *mut u16,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            null(),
        );
        if rc != ERROR_SUCCESS {
            return Err(format!("SetNamedSecurityInfo {}: {rc}", path.display()));
        }
    }
    Ok(())
}

fn service_manager() -> Result<ServiceManager, String> {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)
        .map_err(|e| format!("service manager: {e}"))
}

pub fn service_exists() -> bool {
    service_manager().and_then(|m| m.open_service(brand::SERVICE_NAME, ServiceAccess::QUERY_STATUS).map_err(|e| e.to_string())).is_ok()
}

/// Restart-on-failure actions as the service manager reports them.
pub fn recovery_configured() -> bool {
    service_manager()
        .ok()
        .and_then(|m| m.open_service(brand::SERVICE_NAME, ServiceAccess::QUERY_CONFIG).ok())
        .and_then(|s| s.get_failure_actions().ok())
        .and_then(|fa| fa.actions)
        .is_some_and(|a| a.iter().any(|x| x.action_type == ServiceActionType::Restart))
}

pub fn service_running() -> bool {
    service_manager()
        .ok()
        .and_then(|m| m.open_service(brand::SERVICE_NAME, ServiceAccess::QUERY_STATUS).ok())
        .and_then(|s| s.query_status().ok())
        .is_some_and(|s| s.current_state == ServiceState::Running)
}

/// Planned stop by the installer: the service reads this marker and reports the
/// reason (update/uninstall) instead of raising a tamper alert.
pub const PLANNED_STOP_FILE: &str = "planned-stop";

fn stop_service_planned(reason: &str) {
    let _ = std::fs::write(data_dir().join(PLANNED_STOP_FILE), format!("{reason} {}", super::service::pc_utc_ms()));
    stop_service();
}

fn stop_service() {
    let Ok(m) = service_manager() else { return };
    let Ok(s) = m.open_service(brand::SERVICE_NAME, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS) else { return };
    let _ = s.stop();
    for _ in 0..60 {
        if s.query_status().map(|st| st.current_state == ServiceState::Stopped).unwrap_or(true) {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn start_service() -> Result<(), String> {
    let m = service_manager()?;
    let s = m.open_service(brand::SERVICE_NAME, ServiceAccess::START | ServiceAccess::QUERY_STATUS).map_err(|e| e.to_string())?;
    let _ = s.start::<&str>(&[]);
    for _ in 0..60 {
        if s.query_status().map(|st| st.current_state == ServiceState::Running).unwrap_or(false) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("service did not reach Running".into())
}

fn failure_actions() -> ServiceFailureActions {
    let restart = |s| ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(s) };
    ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart(10), restart(30), restart(60)]),
    }
}

/// Create (or update) the service definition.
pub fn ensure_service() -> Result<(), String> {
    let m = service_manager()?;
    let info = ServiceInfo {
        name: OsString::from(brand::SERVICE_NAME),
        display_name: OsString::from(brand::SERVICE_DISPLAY),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe_path(),
        launch_arguments: vec![OsString::from("service")],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_CONFIG | ServiceAccess::START | ServiceAccess::QUERY_STATUS;
    let svc = match m.open_service(brand::SERVICE_NAME, access) {
        Ok(s) => {
            s.change_config(&info).map_err(|e| format!("change service: {e}"))?;
            s
        }
        Err(_) => m.create_service(&info, access).map_err(|e| format!("create service: {e}"))?,
    };
    let _ = svc.set_description(brand::SERVICE_DESCRIPTION);
    svc.update_failure_actions(failure_actions()).map_err(|e| format!("recovery: {e}"))?;
    let _ = svc.set_failure_actions_on_non_crash_failures(true);
    let _ = svc.set_delayed_auto_start(false);
    Ok(())
}

fn delete_service() -> Result<(), String> {
    stop_service_planned("uninstall");
    let m = service_manager()?;
    if let Ok(s) = m.open_service(brand::SERVICE_NAME, ServiceAccess::DELETE) {
        s.delete().map_err(|e| format!("delete service: {e}"))?;
    }
    Ok(())
}

fn safeboot(on: bool) {
    for k in SAFEBOOT {
        let path = format!("{k}\\{}", brand::SERVICE_NAME);
        if on {
            reg::set_sz(reg::hklm(), &path, "", "Service");
        } else {
            reg::delete_tree(reg::hklm(), &path);
        }
    }
}

fn guardian_task_xml() -> String {
    let start = crate::core::time::iso_utc(super::service::pc_utc_ms());
    let start = &start[..19]; // yyyy-MM-ddTHH:mm:ss (UTC is fine for a repetition anchor)
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <BootTrigger><Enabled>true</Enabled></BootTrigger>
    <TimeTrigger><Repetition><Interval>PT5M</Interval><StopAtDurationEnd>false</StopAtDurationEnd></Repetition><StartBoundary>{start}</StartBoundary><Enabled>true</Enabled></TimeTrigger>
  </Triggers>
  <Principals><Principal id="Author"><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><Enabled>true</Enabled><ExecutionTimeLimit>PT5M</ExecutionTimeLimit></Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>guardian</Arguments></Exec></Actions>
</Task>"#,
        exe = exe_path().display()
    )
}

fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("schtasks.exe").args(args).creation_flags(0x0800_0000).output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn guardian_task_exists() -> bool {
    schtasks(&["/Query", "/TN", brand::GUARDIAN_TASK])
}

pub fn create_guardian_task() -> Result<(), String> {
    let tmp = std::env::temp_dir().join(format!("blocker-task-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE]; // UTF-16 LE BOM; schtasks /XML needs UTF-16
    for u in guardian_task_xml().encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    let ok = schtasks(&["/Create", "/TN", brand::GUARDIAN_TASK, "/XML", &tmp.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&tmp);
    if ok { Ok(()) } else { Err("schtasks /Create failed".into()) }
}

fn delete_guardian_task() {
    schtasks(&["/End", "/TN", brand::GUARDIAN_TASK]);
    schtasks(&["/Delete", "/TN", brand::GUARDIAN_TASK, "/F"]);
}

fn ntuser_of(sid: &str) -> Option<PathBuf> {
    let p = reg::get_sz(reg::hklm(), &format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{sid}"), "ProfileImagePath")?;
    let expanded = p.replace("%SystemDrive%", &std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()));
    Some(PathBuf::from(expanded).join("NTUSER.DAT"))
}

/// Apply (or remove) the per-user protections in the child's hive.
pub fn child_policies(sid: &str, p: &Protections, apply: bool) -> Result<(), String> {
    let ntuser = ntuser_of(sid).unwrap_or_default();
    let hive = UserHive::open(Some(sid), &ntuser)?;
    let hku = reg::hku();
    if apply && p.task_manager {
        reg::set_dword(hku, &hive.path(POL_SYSTEM), "DisableTaskMgr", 1);
        reg::set_dword(hku, &hive.path(POL_SYSTEM), "DisableChangePassword", 1);
    } else {
        reg::delete_value(hku, &hive.path(POL_SYSTEM), "DisableTaskMgr");
        reg::delete_value(hku, &hive.path(POL_SYSTEM), "DisableChangePassword");
    }
    for (key, on, off) in ACCESSIBILITY {
        let v = if apply && p.shortcuts { on } else { off };
        reg::set_sz(hku, &hive.path(key), "Flags", v);
    }
    if !apply {
        // The service manages DisallowRun while running; remove leftovers on uninstall.
        let explorer = hive.path(r"SoftwareMicrosoftWindowsCurrentVersionPoliciesExplorer");
        reg::delete_tree(hku, &format!(r"{explorer}DisallowRun"));
        reg::delete_value(hku, &explorer, "DisallowRun");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Install / uninstall / verify
// ---------------------------------------------------------------------------

pub struct InstallRequest {
    pub server_url: String,
    /// None = keep the existing pairing (update / repair).
    pub pairing_code: Option<String>,
    pub child: Child,
    pub protections: Protections,
    pub start: bool,
}

pub fn normalize_url(input: &str) -> String {
    let s = input.trim().trim_end_matches('/');
    if s.starts_with("http://") || s.starts_with("https://") { s.to_string() } else { format!("https://{s}") }
}

pub fn check_server(url: &str) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(8)).try_proxy_from_env(false).build();
    match agent.get(&format!("{url}/health")).call() {
        Ok(r) if r.status() == 200 => Ok(()),
        Ok(r) => Err(format!("server answered HTTP {}", r.status())),
        Err(ureq::Error::Status(c, r)) if (300..400).contains(&c) => {
            Err(format!("server redirects; use {} instead", r.header("location").unwrap_or("?")))
        }
        Err(e) => Err(format!("server not reachable: {e}")),
    }
}

/// Run the install. `step(text, ok)` reports progress lines.
pub fn install(req: &InstallRequest, step: &mut dyn FnMut(&str, bool)) -> Result<(), String> {
    let log = Logger::new("install.log");
    let mut run = |name: &str, r: Result<(), String>| -> Result<(), String> {
        log.line(&format!("{name}: {}", r.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| e.clone())));
        match &r {
            Ok(()) => step(name, true),
            Err(e) => step(&format!("{name}: {e}"), false),
        }
        r.map_err(|e| format!("{name}: {e}"))
    };

    // 1. Pair before changing anything: a wrong code leaves the PC untouched.
    let key = match &req.pairing_code {
        Some(code) => {
            let mut t = UreqTransport::default();
            let k = pair(&mut t, &req.server_url, code).map_err(|e| match e {
                PairError::NoActiveCode => "no active pairing code on the server (create one in the panel)".to_string(),
                PairError::WrongCode { attempts_left } => format!("wrong pairing code ({} attempts left)", attempts_left.unwrap_or(0)),
                PairError::Network(n) => format!("server not reachable: {n}"),
                PairError::Server(s) => format!("server error {s}"),
            });
            run("Pair with the server", k.as_ref().map(|_| ()).map_err(|e| e.clone()))?;
            Some(k.unwrap())
        }
        None => None,
    };

    // 2. Child account.
    let child_sid = match &req.child {
        Child::Existing(sid) => Some(sid.clone()),
        Child::Create { name, password } => {
            let r = create_child(name, password);
            run("Create the child's account", r.as_ref().map(|_| ()).map_err(|e| e.clone()))?;
            Some(r.unwrap())
        }
        Child::Everyone => None,
    };

    // 3. Stop an older copy, then files.
    if service_exists() {
        stop_service_planned("update");
    }
    run("Copy program files", (|| {
        let src = std::env::current_exe().map_err(|e| e.to_string())?;
        let dst = exe_path();
        std::fs::create_dir_all(install_dir()).map_err(|e| e.to_string())?;
        if src != dst {
            let staged = dst.with_extension("exe.new");
            std::fs::copy(&src, &staged).map_err(|e| format!("copy: {e}"))?;
            std::fs::rename(&staged, &dst).map_err(|e| format!("replace: {e}"))?;
        }
        std::fs::create_dir_all(backup_path().parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::copy(&dst, backup_path()).map_err(|e| format!("backup: {e}"))?;
        Ok(())
    })())?;

    // 4. Data folder, config, key, guardian baseline.
    run("Protect the data folder", std::fs::create_dir_all(data_dir()).map_err(|e| e.to_string()).and_then(|_| set_dacl(&data_dir(), DATA_SDDL)))?;
    let store = SecretStore { dir: data_dir() };
    let cfg = LocalConfig { server_url: req.server_url.clone(), child_sid: child_sid.clone(), protections: req.protections.clone() };
    run("Save settings", (|| {
        std::fs::write(LocalConfig::path(), serde_json::to_vec_pretty(&cfg).unwrap()).map_err(|e| e.to_string())?;
        if let Some(k) = &key {
            store.save(STORE_KEY, k.as_bytes())?;
        } else if store.load(STORE_KEY).is_none() {
            return Err("no pairing key; run setup with a pairing code".into());
        }
        let hash = sha256_file(&exe_path()).ok_or("cannot hash the program")?;
        store.save(STORE_GUARDIAN, hash.as_bytes())
    })())?;

    // 5. Service, Safe Mode, guardian task, child policies.
    run("Register the service", ensure_service())?;
    safeboot(req.protections.safe_mode);
    run("Schedule the guardian", create_guardian_task())?;
    if let Some(sid) = &child_sid {
        // Not fatal: the result is reported and logged, the install goes on.
        let _ = run("Apply protections to the child's account", child_policies(sid, &req.protections, true));
    }

    // 6. Start.
    if req.start {
        run("Start the service", start_service())?;
    }
    Ok(())
}

pub fn uninstall(step: &mut dyn FnMut(&str, bool)) {
    let cfg = LocalConfig::load();
    // Tell the server this is a planned removal (not tampering). Best effort.
    if let Some(c) = &cfg {
        let store = SecretStore { dir: data_dir() };
        if let Some(k) = store.load(STORE_KEY) {
            let r = goodbye_uninstall(&c.server_url, &String::from_utf8_lossy(&k));
            step("Tell the server", r);
        }
    }
    step("Remove the guardian task", {
        delete_guardian_task();
        true
    });
    step("Remove the service", delete_service().is_ok());
    safeboot(false);
    if let Some(sid) = cfg.as_ref().and_then(|c| c.child_sid.clone()) {
        let p = cfg.as_ref().map(|c| c.protections.clone()).unwrap_or_default();
        step("Restore the child's account settings", child_policies(&sid, &p, false).is_ok());
    }
    step("Remove site, program and internet blocks", {
        let sid = cfg.as_ref().and_then(|c| c.child_sid.clone());
        super::enforce::Enforcer::default().clear(sid.as_deref());
        true
    });
    step("Remove files", {
        let _ = std::fs::remove_dir_all(install_dir());
        let _ = std::fs::remove_dir_all(data_dir());
        !install_dir().exists()
    });
}

fn goodbye_uninstall(server: &str, key_b64: &str) -> bool {
    use crate::core::signing;
    let Some(key) = signing::decode_key(key_b64) else { return false };
    let body = br#"{"instance_id":"uninstaller","reason":"uninstall"}"#;
    let ts = super::service::pc_utc_ms();
    let nonce = signing::new_nonce();
    let sig = signing::sign(&key, signing::canonical("POST", "/v1/goodbye", ts, &nonce, body).as_bytes());
    let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(8)).try_proxy_from_env(false).build();
    agent
        .post(&format!("{server}/v1/goodbye"))
        .set("Content-Type", "application/json")
        .set("X-Timestamp", &ts.to_string())
        .set("X-Nonce", &nonce)
        .set("X-Signature", &sig)
        .send_bytes(body)
        .is_ok()
}

/// (check, ok) pairs; everything ok = healthy install.
pub fn verify() -> Vec<(String, bool)> {
    let mut v = Vec::new();
    let cfg = LocalConfig::load();
    let store = SecretStore { dir: data_dir() };
    v.push(("settings file".into(), cfg.is_some()));
    v.push(("pairing key".into(), store.load(STORE_KEY).is_some()));
    let hash_ok = store.load(STORE_GUARDIAN).zip(sha256_file(&exe_path())).is_some_and(|(b, h)| b == h.as_bytes());
    v.push(("program file intact".into(), hash_ok));
    v.push(("backup copy".into(), backup_path().exists()));
    v.push(("service registered".into(), service_exists()));
    v.push(("service running".into(), service_running()));
    let svc_key = format!(r"SYSTEM\CurrentControlSet\Services\{}", brand::SERVICE_NAME);
    v.push(("service starts automatically".into(), reg::get_dword(reg::hklm(), &svc_key, "Start") == Some(2)));
    v.push(("service restarts on failure".into(), recovery_configured()));
    v.push(("no debugger hijack".into(), reg::get_sz(reg::hklm(), &format!(r"{IFEO}\{}", brand::EXE_NAME), "Debugger").is_none_or(|d| d.is_empty())));
    if cfg.as_ref().is_some_and(|c| c.protections.safe_mode) {
        let sb = SAFEBOOT.iter().all(|k| reg::get_sz(reg::hklm(), &format!("{k}\\{}", brand::SERVICE_NAME), "").as_deref() == Some("Service"));
        v.push(("runs in Safe Mode".into(), sb));
    }
    v.push(("guardian task".into(), guardian_task_exists()));
    v
}

// ---------------------------------------------------------------------------
// Guardian (scheduled task, SYSTEM, at boot and every 5 minutes)
// ---------------------------------------------------------------------------

/// Checks and repairs; each repair is appended to guardian.jsonl, which the
/// service forwards to the parent as an alert.
pub fn guardian() -> i32 {
    let log = Logger::new("guardian.log");
    let report = |check: &str, repaired: bool| {
        log.line(&format!("{check}: repaired={repaired}"));
        let line = serde_json::json!({ "check": check, "repaired": repaired, "at_ms": super::service::pc_utc_ms() });
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(data_dir().join("guardian.jsonl")) {
            let _ = writeln!(f, "{line}");
        }
    };
    if !service_exists() {
        log.line("service missing; the guardian never reinstalls (run setup)");
        return 1;
    }
    let cfg = LocalConfig::load().unwrap_or_default();
    let store = SecretStore { dir: data_dir() };
    let mut restart = false;

    // 1. Program file hash.
    if let Some(base) = store.load(STORE_GUARDIAN) {
        let ok = sha256_file(&exe_path()).is_some_and(|h| h.as_bytes() == base.as_slice());
        if !ok {
            stop_service();
            let fixed = std::fs::copy(backup_path(), exe_path()).is_ok();
            report("binary_replaced", fixed);
            restart = true;
        }
    }
    // 2. Service definition (path, start type, recovery) — ensure_service rewrites all.
    let svc_key = format!(r"SYSTEM\CurrentControlSet\Services\{}", brand::SERVICE_NAME);
    let want_path = format!("\"{}\" service", exe_path().display());
    let path_ok = reg::get_sz(reg::hklm(), &svc_key, "ImagePath").is_some_and(|p| p.eq_ignore_ascii_case(&want_path));
    let start_ok = reg::get_dword(reg::hklm(), &svc_key, "Start") == Some(2) && reg::get_dword(reg::hklm(), &svc_key, "DelayedAutostart") != Some(1);
    let recovery_ok = recovery_configured();
    if !path_ok || !start_ok || !recovery_ok {
        let fixed = ensure_service().is_ok();
        if !path_ok {
            report("image_path", fixed);
            restart = true;
        }
        if !start_ok {
            report("service_disabled", fixed);
        }
        if !recovery_ok {
            report("recovery_missing", fixed);
        }
    }
    // 3. Debugger hijack of our exe.
    let ifeo = format!(r"{IFEO}\{}", brand::EXE_NAME);
    if reg::get_sz(reg::hklm(), &ifeo, "Debugger").is_some_and(|d| !d.is_empty()) {
        reg::delete_value(reg::hklm(), &ifeo, "Debugger");
        report("ifeo_debugger", true);
    }
    // 4. Safe Mode keys.
    if cfg.protections.safe_mode {
        let ok = SAFEBOOT.iter().all(|k| reg::get_sz(reg::hklm(), &format!("{k}\\{}", brand::SERVICE_NAME), "").as_deref() == Some("Service"));
        if !ok {
            safeboot(true);
            report("safeboot_missing", true);
        }
    }
    // 5. Running?
    if restart {
        stop_service();
        let _ = start_service();
    } else if !service_running() {
        // Give the service's own recovery (10/30/60 s) a chance first.
        std::thread::sleep(Duration::from_secs(75));
        if !service_running() {
            report("service_not_running", start_service().is_ok());
        }
    }
    0
}
