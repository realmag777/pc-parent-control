//! Sessions, the child's SID, launching the lock UI into the child's desktop,
//! logoff, admin-group membership and per-session processes.
//! Follows docs/vigil-port/service.md §2 and §4.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::NetworkManagement::NetManagement::{
    NetApiBufferFree, NetLocalGroupGetMembers, LOCALGROUP_MEMBERS_INFO_0, MAX_PREFERRED_LENGTH,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{
    DuplicateTokenEx, LookupAccountSidW, SecurityImpersonation, TokenPrimary, SID_NAME_USE, TOKEN_ADJUST_DEFAULT,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSActive, WTSEnumerateSessionsW, WTSFreeMemory, WTSLogoffSession, WTSQueryUserToken,
    WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, OpenProcess, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
    NORMAL_PRIORITY_CLASS, PROCESS_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
};
use windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW;

use super::util::{from_wide_buf, last_error, sid_to_string, token_user_sid, wide, Handle, SecDesc};

/// UI process: SYSTEM and Administrators full; the user only query/sync/read —
/// no terminate, suspend or WRITE_DAC. OW caps the owner's implicit rights.
const UI_PROCESS_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x121410;;;AU)(A;;0x121410;;;OW)";
const UI_THREAD_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x120800;;;AU)(A;;0x120800;;;OW)";

/// The first active, non-zero session (the console user).
pub fn active_session() -> Option<u32> {
    unsafe {
        let mut info: *mut WTS_SESSION_INFOW = null_mut();
        let mut count = 0u32;
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut info, &mut count) == 0 {
            return None;
        }
        let list = std::slice::from_raw_parts(info, count as usize);
        let found = list.iter().find(|s| s.SessionId != 0 && s.State == WTSActive).map(|s| s.SessionId);
        WTSFreeMemory(info as *mut c_void);
        found
    }
}

/// User SID of a session, or None if the token cannot be read.
pub fn session_user_sid(session: u32) -> Option<String> {
    unsafe {
        let mut tok: HANDLE = null_mut();
        if WTSQueryUserToken(session, &mut tok) == 0 {
            return None;
        }
        let tok = Handle(tok);
        token_user_sid(tok.0)
    }
}

/// Environment block built from a fixed list (never `CreateEnvironmentBlock`,
/// which reads the user-writable HKCU\Environment).
fn environment_block(profile: &str) -> Vec<u16> {
    const SYSTEM_VARS: [&str; 21] = [
        "SystemRoot", "windir", "SystemDrive", "ComSpec", "PATH", "PATHEXT", "ProgramData", "ALLUSERSPROFILE",
        "PUBLIC", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "CommonProgramFiles",
        "CommonProgramFiles(x86)", "CommonProgramW6432", "NUMBER_OF_PROCESSORS", "OS", "PROCESSOR_ARCHITECTURE",
        "PROCESSOR_IDENTIFIER", "PROCESSOR_LEVEL", "PROCESSOR_REVISION",
    ];
    let mut vars: Vec<(String, String)> = SYSTEM_VARS
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
        .collect();
    if !profile.is_empty() {
        vars.push(("USERPROFILE".into(), profile.into()));
        vars.push(("APPDATA".into(), format!(r"{profile}\AppData\Roaming")));
        vars.push(("LOCALAPPDATA".into(), format!(r"{profile}\AppData\Local")));
        vars.push(("TEMP".into(), format!(r"{profile}\AppData\Local\Temp")));
        vars.push(("TMP".into(), format!(r"{profile}\AppData\Local\Temp")));
    }
    vars.sort_by_key(|a| a.0.to_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in vars {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

pub struct Spawned {
    pub process: Handle,
    pub pid: u32,
}

impl Spawned {
    pub fn running(&self) -> bool {
        unsafe { WaitForSingleObject(self.process.0, 0) != WAIT_OBJECT_0 }
    }

    pub fn exit_code(&self) -> Option<u32> {
        let mut code = 0u32;
        let ok = unsafe { windows_sys::Win32::System::Threading::GetExitCodeProcess(self.process.0, &mut code) };
        (ok != 0).then_some(code)
    }
}

/// Start `exe args…` in `session` as the signed-in user, on WinSta0\Default.
pub fn launch_in_session(session: u32, exe: &str, args: &str) -> Result<Spawned, String> {
    unsafe {
        let mut tok: HANDLE = null_mut();
        if WTSQueryUserToken(session, &mut tok) == 0 {
            return Err(format!("WTSQueryUserToken: {}", last_error()));
        }
        let tok = Handle(tok);
        let mut primary: HANDLE = null_mut();
        if DuplicateTokenEx(
            tok.0,
            TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT,
            null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        ) == 0
        {
            return Err(format!("DuplicateTokenEx: {}", last_error()));
        }
        let primary = Handle(primary);

        let mut prof = [0u16; 512];
        let mut plen = prof.len() as u32;
        let profile = if GetUserProfileDirectoryW(primary.0, prof.as_mut_ptr(), &mut plen) != 0 {
            from_wide_buf(&prof)
        } else {
            String::new()
        };
        let env = environment_block(&profile);

        let psd = SecDesc::from_sddl(UI_PROCESS_SDDL).map_err(|e| format!("process sddl: {e}"))?;
        let tsd = SecDesc::from_sddl(UI_THREAD_SDDL).map_err(|e| format!("thread sddl: {e}"))?;
        let psa = psd.attributes();
        let tsa = tsd.attributes();

        let mut desktop = wide("WinSta0\\Default");
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.lpDesktop = desktop.as_mut_ptr();
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();

        let app = wide(exe);
        let mut cmd = wide(&format!("\"{exe}\" {args}"));
        let cwd = std::path::Path::new(exe).parent().map(|p| wide(&p.to_string_lossy()));
        let ok = CreateProcessAsUserW(
            primary.0,
            app.as_ptr(),
            cmd.as_mut_ptr(),
            &psa,
            &tsa,
            0,
            NORMAL_PRIORITY_CLASS | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            env.as_ptr() as *const c_void,
            cwd.as_ref().map(|c| c.as_ptr()).unwrap_or(null()),
            &si,
            &mut pi,
        );
        if ok == 0 {
            return Err(format!("CreateProcessAsUserW: {}", last_error()));
        }
        drop(Handle(pi.hThread));
        Ok(Spawned { process: Handle(pi.hProcess), pid: pi.dwProcessId })
    }
}

pub fn logoff(session: u32) -> bool {
    unsafe { WTSLogoffSession(WTS_CURRENT_SERVER_HANDLE, session, 0) != 0 }
}

/// Is `sid` a direct member of the local Administrators group (S-1-5-32-544)?
/// The group name is localized, so it is looked up from the well-known SID.
pub fn is_local_admin(sid: &str) -> Option<bool> {
    unsafe {
        let admins = wide("S-1-5-32-544");
        let mut psid = null_mut();
        if ConvertStringSidToSidW(admins.as_ptr(), &mut psid) == 0 {
            return None;
        }
        let mut name = [0u16; 256];
        let mut dom = [0u16; 256];
        let (mut nlen, mut dlen) = (name.len() as u32, dom.len() as u32);
        let mut use_: SID_NAME_USE = 0;
        let ok = LookupAccountSidW(null(), psid, name.as_mut_ptr(), &mut nlen, dom.as_mut_ptr(), &mut dlen, &mut use_);
        windows_sys::Win32::Foundation::LocalFree(psid as _);
        if ok == 0 {
            return None;
        }
        let mut buf: *mut u8 = null_mut();
        let (mut read, mut total, mut resume) = (0u32, 0u32, 0usize);
        let rc = NetLocalGroupGetMembers(null(), name.as_ptr(), 0, &mut buf, MAX_PREFERRED_LENGTH, &mut read, &mut total, &mut resume);
        if rc != 0 {
            return None;
        }
        let members = std::slice::from_raw_parts(buf as *const LOCALGROUP_MEMBERS_INFO_0, read as usize);
        let found = members.iter().any(|m| sid_to_string(m.lgrmi0_sid).is_some_and(|s| s.eq_ignore_ascii_case(sid)));
        NetApiBufferFree(buf as *const c_void);
        Some(found)
    }
}

/// (pid, exe name) of every process in `session`.
pub fn processes_in_session(session: u32) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        let Some(snap) = Handle::valid(snap) else { return out };
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap.0, &mut e) != 0 {
            loop {
                let mut sid = u32::MAX;
                if ProcessIdToSessionId(e.th32ProcessID, &mut sid) != 0 && sid == session {
                    out.push((e.th32ProcessID, from_wide_buf(&e.szExeFile)));
                }
                if Process32NextW(snap.0, &mut e) == 0 {
                    break;
                }
            }
        }
    }
    out
}

pub fn terminate(pid: u32) -> bool {
    unsafe {
        match Handle::valid(OpenProcess(PROCESS_TERMINATE, 0, pid)) {
            Some(h) => TerminateProcess(h.0, 1) != 0,
            None => false,
        }
    }
}

/// Is the process running elevated (e.g. the setup wizard)? None if unknown.
pub fn is_elevated(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION};
    use windows_sys::Win32::System::Threading::{OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let p = Handle::valid(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))?;
        let mut tok = null_mut();
        if OpenProcessToken(p.0, TOKEN_QUERY, &mut tok) == 0 {
            return None;
        }
        let tok = Handle(tok);
        let mut el: TOKEN_ELEVATION = std::mem::zeroed();
        let mut len = 0u32;
        let ok = GetTokenInformation(tok.0, TokenElevation, &mut el as *mut _ as *mut c_void, std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        (ok != 0).then_some(el.TokenIsElevated != 0)
    }
}

/// Kill leftovers of our own UI in a session (e.g. after a service restart).
/// Elevated copies (the setup wizard run by the parent) are never touched.
pub fn kill_named_in_session(session: u32, exe_name: &str, except_pid: Option<u32>) {
    for (pid, name) in processes_in_session(session) {
        // Never ourselves (under Wine the service shares the user session).
        if pid == std::process::id() {
            continue;
        }
        if name.eq_ignore_ascii_case(exe_name) && Some(pid) != except_pid && is_elevated(pid) == Some(false) {
            terminate(pid);
        }
    }
}
