//! Small Win32 helpers: wide strings, owned handles, security descriptors, SIDs.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_USER};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub unsafe fn from_wide_ptr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

pub fn from_wide_buf(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

pub fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// Owned kernel handle, closed on drop.
pub struct Handle(pub HANDLE);

impl Handle {
    pub fn valid(h: HANDLE) -> Option<Handle> {
        (!h.is_null() && h != INVALID_HANDLE_VALUE).then_some(Handle(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

// Kernel handles may be used from any thread; we only share them read-only.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

/// A security descriptor built from SDDL, freed with LocalFree.
pub struct SecDesc(pub PSECURITY_DESCRIPTOR);

impl SecDesc {
    pub fn from_sddl(sddl: &str) -> Result<SecDesc, u32> {
        let w = wide(sddl);
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        let ok = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), SDDL_REVISION_1, &mut sd, null_mut()) };
        if ok == 0 {
            return Err(last_error());
        }
        Ok(SecDesc(sd))
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for SecDesc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0 as _) };
        }
    }
}

pub unsafe fn sid_to_string(sid: *mut c_void) -> Option<String> {
    let mut s: *mut u16 = null_mut();
    if ConvertSidToStringSidW(sid, &mut s) == 0 {
        return None;
    }
    let out = from_wide_ptr(s);
    LocalFree(s as _);
    Some(out)
}

/// The user SID of a token as an "S-1-5-21-…" string.
pub unsafe fn token_user_sid(token: HANDLE) -> Option<String> {
    let mut len = 0u32;
    GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len);
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as _, len, &mut len) == 0 {
        return None;
    }
    let tu = &*(buf.as_ptr() as *const TOKEN_USER);
    sid_to_string(tu.User.Sid)
}

pub fn null_handle() -> HANDLE {
    null_mut()
}

pub fn no_sa() -> *const SECURITY_ATTRIBUTES {
    null()
}
