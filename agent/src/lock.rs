//! The lock "wall" for the parental-control agent.
//!
//! When engaged it shows a borderless, always-on-top window covering every
//! monitor with a short message for the child ("ask a parent to unlock").
//! A low-level keyboard hook keeps common task-switch keys contained while the
//! wall is up — standard kiosk behaviour for parental-control software.
//!
//! SAFETY (important for development on the owner's own machine):
//!   * `Ctrl+Alt+Shift+End` is a hard-wired panic combo. It always tears the
//!     wall down, removes the hook and exits the process, regardless of the
//!     server, the network or any password. The hook never consumes it.
//!   * If the file `C:\BLOCKER_UNLOCK` exists, the wall comes down.
//!   * In safe/test mode the wall is never drawn at all — the agent only logs
//!     "WOULD LOCK/UNLOCK", so the loop can be exercised with zero risk.
//!   * An optional max-lock timeout auto-releases the wall after N seconds.

#![allow(non_snake_case)]

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

static DESIRED_LOCK: AtomicBool = AtomicBool::new(false);
static PANIC: AtomicBool = AtomicBool::new(false);
static ENGAGED_AT: AtomicI64 = AtomicI64::new(0);
static MAX_LOCK_SECS: AtomicU64 = AtomicU64::new(0); // 0 = no auto-timeout
static UI_STARTED: AtomicBool = AtomicBool::new(false);
static MESSAGE: LazyLock<Mutex<String>> =
    LazyLock::new(|| Mutex::new("Компьютер заблокирован.".to_string()));

const UNLOCK_FILE: &str = r"C:\BLOCKER_UNLOCK";

fn now_unix() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Print a line and flush immediately (stdout is block-buffered when the
/// agent's output is redirected to a file/pipe).
pub fn logln(s: &str) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{s}");
    let _ = out.flush();
}

/// Public handle used by the main loop.
pub struct Locker {
    safe: bool,
    engaged: bool,
}

impl Locker {
    pub fn new(safe: bool, max_lock_secs: u64) -> Self {
        MAX_LOCK_SECS.store(max_lock_secs, Ordering::SeqCst);
        Locker { safe, engaged: false }
    }

    pub fn engage(&mut self, message: &str) {
        if self.engaged {
            // Keep message current even while already engaged.
            *MESSAGE.lock().unwrap() = message.to_string();
            return;
        }
        self.engaged = true;
        *MESSAGE.lock().unwrap() = message.to_string();
        if self.safe {
            logln(&format!("[SAFE MODE] WOULD LOCK — wall text: {:?}", message));
            return;
        }
        ENGAGED_AT.store(now_unix(), Ordering::SeqCst);
        DESIRED_LOCK.store(true, Ordering::SeqCst);
        ensure_ui_thread();
    }

    pub fn release(&mut self) {
        if !self.engaged {
            return;
        }
        self.engaged = false;
        if self.safe {
            logln("[SAFE MODE] WOULD UNLOCK");
            return;
        }
        DESIRED_LOCK.store(false, Ordering::SeqCst);
    }

    pub fn is_engaged(&self) -> bool {
        self.engaged
    }

    /// Did the panic combo fire? The main loop checks this and exits cleanly.
    pub fn panic_requested(&self) -> bool {
        PANIC.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------
// Win32 UI thread (only used outside safe mode)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::ptr::null_mut;
    use winapi::shared::minwindef::{LPARAM, LRESULT, UINT, WPARAM};
    use winapi::shared::windef::{HBRUSH, HHOOK, HWND, RECT};
    use winapi::um::libloaderapi::GetModuleHandleW;
    use winapi::um::wingdi::{
        CreateSolidBrush, SetBkMode, SetTextColor, RGB, TRANSPARENT,
    };
    use winapi::um::winuser::*;

    thread_local! {
        static HWND_CELL: RefCell<HWND> = RefCell::new(null_mut());
        static HOOK_CELL: RefCell<HHOOK> = RefCell::new(null_mut());
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn down(vk: i32) -> bool {
        unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
    }

    /// Low-level keyboard hook: detect the panic combo and contain task-switch
    /// keys while the wall is up.
    unsafe extern "system" fn ll_keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            let vk = kb.vkCode as i32;
            let is_down = wparam == WM_KEYDOWN as usize || wparam == WM_SYSKEYDOWN as usize;

            // Panic combo: Ctrl+Alt+Shift+End — always honoured, never consumed.
            if is_down
                && vk == VK_END
                && down(VK_CONTROL)
                && down(VK_MENU)
                && down(VK_SHIFT)
            {
                PANIC.store(true, Ordering::SeqCst);
                // Let it flow; the UI timer will tear everything down.
                return CallNextHookEx(null_mut(), code, wparam, lparam);
            }

            // Only contain keys while the wall is actually up.
            if DESIRED_LOCK.load(Ordering::SeqCst) && is_down {
                let alt = down(VK_MENU);
                let contain = (vk == VK_LWIN || vk == VK_RWIN)
                    || (alt && vk == VK_TAB)
                    || (alt && vk == VK_ESCAPE)
                    || (alt && vk == VK_F4)
                    || (down(VK_CONTROL) && vk == VK_ESCAPE);
                if contain {
                    return 1; // swallow
                }
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let brush = CreateSolidBrush(RGB(10, 12, 18));
                FillRect(hdc, &rc, brush as HBRUSH);
                winapi::um::wingdi::DeleteObject(brush as _);

                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, RGB(235, 238, 245));
                let text = MESSAGE.lock().unwrap().clone();
                let mut wtext = wide(&text);
                // Inset rect a bit for margins.
                let mut tr = rc;
                tr.left += 60;
                tr.right -= 60;
                DrawTextW(
                    hdc,
                    wtext.as_mut_ptr(),
                    -1,
                    &mut tr,
                    DT_CENTER | DT_VCENTER | DT_WORDBREAK,
                );
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_CLOSE => 0, // ignore external close requests while up
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn create_wall() -> HWND {
        unsafe {
            let hinst = GetModuleHandleW(null_mut());
            let cls = wide("BlockerWallClass");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null_mut(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);

            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);

            let title = wide("");
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                null_mut(),
                null_mut(),
                hinst,
                null_mut(),
            );
            hwnd
        }
    }

    fn show_wall() {
        HWND_CELL.with(|c| {
            let mut h = c.borrow_mut();
            if h.is_null() {
                *h = create_wall();
            }
            unsafe {
                ShowWindow(*h, SW_SHOW);
                SetWindowPos(
                    *h,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                SetForegroundWindow(*h);
                InvalidateRect(*h, null_mut(), 1);
            }
        });
        HOOK_CELL.with(|c| {
            let mut hk = c.borrow_mut();
            if hk.is_null() {
                unsafe {
                    *hk = SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(ll_keyboard),
                        GetModuleHandleW(null_mut()),
                        0,
                    );
                }
            }
        });
    }

    fn hide_wall() {
        HWND_CELL.with(|c| {
            let h = *c.borrow();
            if !h.is_null() {
                unsafe {
                    ShowWindow(h, SW_HIDE);
                }
            }
        });
        HOOK_CELL.with(|c| {
            let mut hk = c.borrow_mut();
            if !hk.is_null() {
                unsafe {
                    UnhookWindowsHookEx(*hk);
                }
                *hk = null_mut();
            }
        });
    }

    fn teardown_and_exit() -> ! {
        hide_wall();
        HWND_CELL.with(|c| {
            let h = *c.borrow();
            if !h.is_null() {
                unsafe {
                    DestroyWindow(h);
                }
            }
        });
        super::logln("[PANIC] Ctrl+Alt+Shift+End — wall removed, agent exiting.");
        std::process::exit(0);
    }

    pub fn run_ui_thread() {
        unsafe {
            // 150ms reconcile timer.
            SetTimer(null_mut(), 1, 150, None);
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let got = GetMessageW(&mut msg, null_mut(), 0, 0);
                if got <= 0 {
                    break;
                }

                if msg.message == WM_TIMER {
                    // Safety exits first.
                    if PANIC.load(Ordering::SeqCst) {
                        teardown_and_exit();
                    }
                    if std::path::Path::new(UNLOCK_FILE).exists() {
                        DESIRED_LOCK.store(false, Ordering::SeqCst);
                    }
                    let max = MAX_LOCK_SECS.load(Ordering::SeqCst);
                    if max > 0 && DESIRED_LOCK.load(Ordering::SeqCst) {
                        let elapsed = now_unix() - ENGAGED_AT.load(Ordering::SeqCst);
                        if elapsed >= max as i64 {
                            super::logln("[SAFETY] max-lock timeout reached, releasing wall.");
                            DESIRED_LOCK.store(false, Ordering::SeqCst);
                        }
                    }

                    // Reconcile window visibility with desired state.
                    let want = DESIRED_LOCK.load(Ordering::SeqCst);
                    let shown = HWND_CELL.with(|c| {
                        let h = *c.borrow();
                        !h.is_null() && IsWindowVisible(h) != 0
                    });
                    if want && !shown {
                        show_wall();
                    } else if !want && shown {
                        hide_wall();
                    } else if want {
                        // Keep it on top and repainted.
                        HWND_CELL.with(|c| {
                            let h = *c.borrow();
                            if !h.is_null() {
                                SetWindowPos(
                                    h,
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE,
                                );
                            }
                        });
                    }
                    continue;
                }

                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(windows)]
fn ensure_ui_thread() {
    if UI_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        std::thread::spawn(|| {
            win::run_ui_thread();
        });
    }
}

#[cfg(not(windows))]
fn ensure_ui_thread() {
    // Non-Windows build (e.g. type checking on Linux): no-op.
}
