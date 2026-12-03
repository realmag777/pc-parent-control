//! Registry helpers (HKLM values, SafeBoot keys, IFEO, and per-user hives loaded
//! from NTUSER.DAT when the user is not signed in).

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LUID};
use windows_sys::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegLoadKeyW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, RegUnLoadKeyW, HKEY, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::util::{wide, Handle};

pub struct Key(pub HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { RegCloseKey(self.0) };
        }
    }
}

pub fn create(root: HKEY, path: &str) -> Option<Key> {
    let mut h: HKEY = null_mut();
    let rc = unsafe {
        RegCreateKeyExW(root, wide(path).as_ptr(), 0, null(), REG_OPTION_NON_VOLATILE, KEY_READ | KEY_WRITE, null(), &mut h, null_mut())
    };
    (rc == ERROR_SUCCESS).then_some(Key(h))
}

pub fn open(root: HKEY, path: &str) -> Option<Key> {
    let mut h: HKEY = null_mut();
    let rc = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut h) };
    (rc == ERROR_SUCCESS).then_some(Key(h))
}

pub fn set_dword(root: HKEY, path: &str, name: &str, v: u32) -> bool {
    let Some(k) = create(root, path) else { return false };
    let b = v.to_le_bytes();
    unsafe { RegSetValueExW(k.0, wide(name).as_ptr(), 0, REG_DWORD, b.as_ptr(), 4) == ERROR_SUCCESS }
}

pub fn set_sz(root: HKEY, path: &str, name: &str, v: &str) -> bool {
    let Some(k) = create(root, path) else { return false };
    let w = wide(v);
    let wname = wide(name);
    let n = if name.is_empty() { null() } else { wname.as_ptr() };
    unsafe { RegSetValueExW(k.0, n, 0, REG_SZ, w.as_ptr() as *const u8, (w.len() * 2) as u32) == ERROR_SUCCESS }
}

fn query_raw(root: HKEY, path: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let k = open(root, path)?;
    let wname = wide(name);
    let n = if name.is_empty() { null() } else { wname.as_ptr() };
    let (mut ty, mut len) = (0u32, 0u32);
    unsafe {
        if RegQueryValueExW(k.0, n, null(), &mut ty, null_mut(), &mut len) != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        if RegQueryValueExW(k.0, n, null(), &mut ty, buf.as_mut_ptr(), &mut len) != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(len as usize);
        Some((ty, buf))
    }
}

pub fn get_dword(root: HKEY, path: &str, name: &str) -> Option<u32> {
    let (ty, b) = query_raw(root, path, name)?;
    (ty == REG_DWORD && b.len() >= 4).then(|| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn get_sz(root: HKEY, path: &str, name: &str) -> Option<String> {
    let (_, b) = query_raw(root, path, name)?;
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(super::util::from_wide_buf(&w))
}

pub fn get_binary(root: HKEY, path: &str, name: &str) -> Option<Vec<u8>> {
    query_raw(root, path, name).map(|(_, b)| b)
}

pub fn delete_value(root: HKEY, path: &str, name: &str) {
    unsafe { RegDeleteKeyValueW(root, wide(path).as_ptr(), wide(name).as_ptr()) };
}

pub fn delete_tree(root: HKEY, path: &str) {
    unsafe { RegDeleteTreeW(root, wide(path).as_ptr()) };
}

pub fn hklm() -> HKEY {
    HKEY_LOCAL_MACHINE
}

pub fn enable_privilege(name: &str) -> bool {
    unsafe {
        let mut tok = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok) == 0 {
            return false;
        }
        let tok = Handle(tok);
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        if LookupPrivilegeValueW(null(), wide(name).as_ptr(), &mut luid) == 0 {
            return false;
        }
        let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        AdjustTokenPrivileges(tok.0, 0, &tp, 0, null_mut(), null_mut()) != 0 && super::util::last_error() == 0
    }
}

/// A user's registry hive: the live HKU\<SID> if signed in, otherwise NTUSER.DAT
/// loaded under a temporary name and unloaded on drop.
pub struct UserHive {
    pub root: String,
    loaded: Option<String>,
}

impl UserHive {
    /// `sid` for a real user, or None with `ntuser` for the Default profile.
    pub fn open(sid: Option<&str>, ntuser: &std::path::Path) -> Result<UserHive, String> {
        if let Some(s) = sid {
            if open(HKEY_USERS, s).is_some() {
                return Ok(UserHive { root: s.to_string(), loaded: None });
            }
        }
        if !ntuser.exists() {
            return Err(format!("no hive at {}", ntuser.display()));
        }
        enable_privilege("SeBackupPrivilege");
        enable_privilege("SeRestorePrivilege");
        let name = format!("Blocker_{}_{}", std::process::id(), crate::core::agent::random_id());
        let rc = unsafe { RegLoadKeyW(HKEY_USERS, wide(&name).as_ptr(), wide(&ntuser.to_string_lossy()).as_ptr()) };
        if rc != ERROR_SUCCESS {
            return Err(format!("RegLoadKey {}: {rc}", ntuser.display()));
        }
        Ok(UserHive { root: name.clone(), loaded: Some(name) })
    }

    pub fn path(&self, sub: &str) -> String {
        format!("{}\\{}", self.root, sub)
    }
}

impl Drop for UserHive {
    fn drop(&mut self) {
        if let Some(n) = &self.loaded {
            unsafe { RegUnLoadKeyW(HKEY_USERS, wide(n).as_ptr()) };
        }
    }
}

pub fn subkeys(root: HKEY, path: &str) -> Vec<String> {
    use windows_sys::Win32::System::Registry::RegEnumKeyExW;
    let Some(k) = open(root, path) else { return Vec::new() };
    let mut out = Vec::new();
    for i in 0.. {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let rc = unsafe { RegEnumKeyExW(k.0, i, buf.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut()) };
        if rc != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    out
}

pub fn hku() -> HKEY {
    HKEY_USERS
}
