//! Secrets at rest: DPAPI (machine scope + per-file entropy), files created with
//! their restrictive DACL already in place (vigil bug #120: writing first under
//! the inherited ACL left the blob readable by every user).

use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{LocalFree, GENERIC_WRITE};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, MoveFileExW, WriteFile, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

use super::util::{last_error, wide, Handle, SecDesc};
use crate::brand;

/// SYSTEM and Administrators full control, nobody else; not inherited.
/// (vigil gives Administrators read only, but then the elevated installer cannot
/// replace a key on re-pairing; machine-scope DPAPI lets admins decrypt anyway.)
pub const SECRET_SDDL: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
}

pub fn protect(data: &[u8], entropy: &str) -> Result<Vec<u8>, u32> {
    let input = blob(data);
    let ent = blob(entropy.as_bytes());
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    let ok = unsafe {
        CryptProtectData(&input, null(), &ent, null(), null(), CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN, &mut out)
    };
    if ok == 0 {
        return Err(last_error());
    }
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Ok(v)
}

pub fn unprotect(data: &[u8], entropy: &str) -> Result<Vec<u8>, u32> {
    let input = blob(data);
    let ent = blob(entropy.as_bytes());
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    let ok = unsafe { CryptUnprotectData(&input, null_mut(), &ent, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
    if ok == 0 {
        return Err(last_error());
    }
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Ok(v)
}

/// Write `bytes` to `path` atomically; the file is born with `sddl` as its DACL.
pub fn write_with_dacl(path: &Path, bytes: &[u8], sddl: &str) -> Result<(), String> {
    let sd = SecDesc::from_sddl(sddl).map_err(|e| format!("sddl: {e}"))?;
    let sa = sd.attributes();
    let tmp = path.with_extension("tmp");
    let wtmp = wide(&tmp.to_string_lossy());
    let h = unsafe { CreateFileW(wtmp.as_ptr(), GENERIC_WRITE, 0, &sa, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, null_mut()) };
    let h = Handle::valid(h).ok_or_else(|| format!("create {}: {}", tmp.display(), last_error()))?;
    let mut written = 0u32;
    let ok = unsafe { WriteFile(h.0, bytes.as_ptr(), bytes.len() as u32, &mut written, null_mut()) };
    if ok == 0 || written as usize != bytes.len() {
        return Err(format!("write: {}", last_error()));
    }
    unsafe { FlushFileBuffers(h.0) };
    drop(h);
    let wdst = wide(&path.to_string_lossy());
    let ok = unsafe { MoveFileExW(wtmp.as_ptr(), wdst.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) };
    if ok == 0 {
        return Err(format!("replace: {}", last_error()));
    }
    Ok(())
}

/// Protected key/value storage in a directory: `<dir>\<name>.dat`.
pub struct SecretStore {
    pub dir: PathBuf,
}

impl SecretStore {
    fn entropy(name: &str) -> String {
        format!("{}{name}-v1", brand::DPAPI_ENTROPY_PREFIX)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.dat"))
    }

    pub fn load(&self, name: &str) -> Option<Vec<u8>> {
        let raw = std::fs::read(self.path(name)).ok()?;
        unprotect(&raw, &Self::entropy(name)).ok()
    }

    pub fn save(&self, name: &str, data: &[u8]) -> Result<(), String> {
        let enc = protect(data, &Self::entropy(name)).map_err(|e| format!("protect: {e}"))?;
        write_with_dacl(&self.path(name), &enc, SECRET_SDDL)
    }
}
