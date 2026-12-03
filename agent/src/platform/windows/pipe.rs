//! Named pipe between the service (server end) and the lock UI (client end).
//!
//! Hardening beyond vigil (docs/vigil-port/service.md §8a):
//! * one pipe instance for the life of the service, random name, created with
//!   FILE_FLAG_FIRST_PIPE_INSTANCE — nobody can squat or add instances;
//! * the service accepts only the PID it spawned (GetNamedPipeClientProcessId);
//! * the UI accepts only a pipe owned by SYSTEM (only the service can create one).
//! Overlapped I/O so a pending read never blocks writes.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows_sys::Win32::Security::OWNER_SECURITY_INFORMATION;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::IO::{CancelIo, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use super::util::{last_error, sid_to_string, wide, Handle, SecDesc};
use crate::brand;
use crate::core::signing::random_bytes;

/// SYSTEM and Administrators full; authenticated users read/write (the PID check
/// keeps other programs out).
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)";
const MAX_LINE: usize = 64 * 1024;

pub fn random_pipe_name() -> String {
    let id: String = random_bytes(8).iter().map(|b| format!("{b:02x}")).collect();
    format!("{}{id}", brand::PIPE_PREFIX)
}

struct Ov {
    ov: OVERLAPPED,
    event: Handle,
}

impl Ov {
    fn new() -> Ov {
        let ev = unsafe { CreateEventW(null(), 1, 0, null()) };
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = ev;
        Ov { ov, event: Handle(ev) }
    }
}

/// Waits for an overlapped operation; `Some(bytes)` on success.
unsafe fn finish(h: HANDLE, ov: &mut Ov, started_ok: bool, stop: Option<&AtomicBool>) -> Option<u32> {
    if !started_ok && last_error() != ERROR_IO_PENDING {
        return None;
    }
    loop {
        let r = WaitForSingleObject(ov.event.0, 250);
        if r == WAIT_OBJECT_0 {
            break;
        }
        if stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
            CancelIo(h);
            return None;
        }
    }
    let mut n = 0u32;
    (GetOverlappedResult(h, &ov.ov, &mut n, 0) != 0).then_some(n)
}

unsafe fn write_all(h: HANDLE, data: &[u8]) -> bool {
    let mut ov = Ov::new();
    let ok = WriteFile(h, data.as_ptr(), data.len() as u32, null_mut(), &mut ov.ov) != 0;
    matches!(finish(h, &mut ov, ok, None), Some(n) if n as usize == data.len())
}

/// Splits a byte stream into JSON lines.
struct LineBuf(Vec<u8>);

impl LineBuf {
    fn push(&mut self, data: &[u8], mut on_line: impl FnMut(&[u8])) {
        self.0.extend_from_slice(data);
        while let Some(i) = self.0.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.0.drain(..=i).collect();
            on_line(&line[..line.len() - 1]);
        }
        if self.0.len() > MAX_LINE {
            self.0.clear();
        }
    }
}

// ---------------------------------------------------------------------------
// Server end (service)
// ---------------------------------------------------------------------------

pub struct PipeServer {
    pub name: String,
    handle: Arc<Handle>,
    connected: Arc<AtomicBool>,
    pub expected_pid: Arc<AtomicU32>,
    write_lock: Mutex<()>,
    inbox: Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
    pub rejected: Arc<AtomicU32>,
}

impl PipeServer {
    pub fn create() -> Result<PipeServer, String> {
        let name = random_pipe_name();
        let sd = SecDesc::from_sddl(PIPE_SDDL).map_err(|e| format!("pipe sddl: {e}"))?;
        let sa = sd.attributes();
        let w = wide(&name);
        let h = unsafe {
            CreateNamedPipeW(
                w.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                &sa,
            )
        };
        let handle = Arc::new(Handle::valid(h).ok_or_else(|| format!("CreateNamedPipeW: {}", last_error()))?);
        let (tx, rx) = channel();
        let server = PipeServer {
            name,
            handle: handle.clone(),
            connected: Arc::new(AtomicBool::new(false)),
            expected_pid: Arc::new(AtomicU32::new(0)),
            write_lock: Mutex::new(()),
            inbox: rx,
            stop: Arc::new(AtomicBool::new(false)),
            rejected: Arc::new(AtomicU32::new(0)),
        };
        server.spawn_reader(tx);
        Ok(server)
    }

    fn spawn_reader(&self, tx: Sender<Vec<u8>>) {
        let h = self.handle.clone();
        let connected = self.connected.clone();
        let expected = self.expected_pid.clone();
        let stop = self.stop.clone();
        let rejected = self.rejected.clone();
        std::thread::spawn(move || unsafe {
            let hp = h.0;
            while !stop.load(Ordering::SeqCst) {
                // Wait for a client.
                let mut ov = Ov::new();
                let ok = ConnectNamedPipe(hp, &mut ov.ov) != 0;
                let got = if !ok && last_error() == ERROR_PIPE_CONNECTED { true } else { finish(hp, &mut ov, ok, Some(&stop)).is_some() };
                if !got {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    DisconnectNamedPipe(hp);
                    continue;
                }
                let mut pid = 0u32;
                let want = expected.load(Ordering::SeqCst);
                if GetNamedPipeClientProcessId(hp, &mut pid) == 0 || want == 0 || pid != want {
                    rejected.fetch_add(1, Ordering::SeqCst);
                    DisconnectNamedPipe(hp);
                    continue;
                }
                connected.store(true, Ordering::SeqCst);
                let mut lines = LineBuf(Vec::new());
                let mut buf = vec![0u8; 4096];
                loop {
                    let mut ov = Ov::new();
                    let ok = ReadFile(hp, buf.as_mut_ptr(), buf.len() as u32, null_mut(), &mut ov.ov) != 0;
                    match finish(hp, &mut ov, ok, Some(&stop)) {
                        Some(0) | None => break,
                        Some(n) => lines.push(&buf[..n as usize], |l| {
                            let _ = tx.send(l.to_vec());
                        }),
                    }
                }
                connected.store(false, Ordering::SeqCst);
                DisconnectNamedPipe(hp);
            }
        });
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn send(&self, line: &[u8]) -> bool {
        if !self.is_connected() {
            return false;
        }
        let _g = self.write_lock.lock().unwrap();
        unsafe { write_all(self.handle.0, line) }
    }

    pub fn drain(&self) -> Vec<Vec<u8>> {
        self.inbox.try_iter().collect()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------
// Client end (lock UI)
// ---------------------------------------------------------------------------

pub struct PipeClient {
    handle: Arc<Handle>,
    write_lock: Mutex<()>,
    pub closed: Arc<AtomicBool>,
}

/// Was the object behind `h` created by the service? A LocalSystem process gets
/// BUILTIN\Administrators as the default owner of new objects (found on a real
/// Windows CI run: the wall refused every pipe when only S-1-5-18 was accepted).
/// A standard user can create neither owner, so both keep squatters out.
fn owned_by_system(h: HANDLE) -> bool {
    unsafe {
        let mut owner = null_mut();
        let mut sd = null_mut();
        let rc = GetSecurityInfo(h, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, null_mut(), null_mut(), null_mut(), &mut sd);
        if rc != 0 {
            return false;
        }
        let s = sid_to_string(owner);
        windows_sys::Win32::Foundation::LocalFree(sd as _);
        matches!(s.as_deref(), Some("S-1-5-18") | Some("S-1-5-32-544"))
    }
}

impl PipeClient {
    /// Connect and start a reader thread that forwards lines to `on_line`.
    pub fn connect(name: &str, require_system_owner: bool, on_line: impl Fn(Vec<u8>) + Send + 'static) -> Result<PipeClient, String> {
        let w = wide(name);
        let h = unsafe {
            CreateFileW(w.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, null_mut())
        };
        let handle = Arc::new(Handle::valid(h).ok_or_else(|| format!("open pipe: {}", last_error()))?);
        if require_system_owner && !owned_by_system(handle.0) {
            return Err("pipe is not owned by SYSTEM".into());
        }
        let closed = Arc::new(AtomicBool::new(false));
        let (hc, cc) = (handle.clone(), closed.clone());
        std::thread::spawn(move || unsafe {
            let mut lines = LineBuf(Vec::new());
            let mut buf = vec![0u8; 4096];
            loop {
                let mut ov = Ov::new();
                let ok = ReadFile(hc.0, buf.as_mut_ptr(), buf.len() as u32, null_mut(), &mut ov.ov) != 0;
                match finish(hc.0, &mut ov, ok, None) {
                    Some(0) | None => break,
                    Some(n) => lines.push(&buf[..n as usize], |l| on_line(l.to_vec())),
                }
            }
            cc.store(true, Ordering::SeqCst);
        });
        Ok(PipeClient { handle, write_lock: Mutex::new(()), closed })
    }

    pub fn send(&self, line: &[u8]) -> bool {
        let _g = self.write_lock.lock().unwrap();
        unsafe { write_all(self.handle.0, line) }
    }
}
