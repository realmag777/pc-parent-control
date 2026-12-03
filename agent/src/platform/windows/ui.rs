//! The lock wall, running as `pc-parent-control ui --pipe NAME` in the child's session
//! (started by the service). Plain Win32, one window per monitor.
//!
//! Behaviour follows docs/vigil-port/server-ui.md §9: pixel-exact topmost windows
//! without a system menu, a keyboard filter while locked (Win, Alt+Tab, Alt+F4,
//! Alt+Esc, Alt+Space, Ctrl+Esc, F1, F11, F12), a 500 ms topmost/foreground
//! enforcer, the taskbar hidden while locked and restored at start and unlock, a
//! "Shut down" button with confirmation. The code field sends the typed code to
//! the service, which checks it — the UI never sees any secret.
//!
//! `pc-parent-control ui --demo <reason> …` renders the wall without a service (screenshots
//! under Wine); it never installs the keyboard filter or hides the taskbar.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, EnumDisplayMonitors, FillRect,
    GetMonitorInfoW, InvalidateRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_BOLD,
    FW_NORMAL, HDC, HFONT, HMONITOR, MONITORINFO, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Shutdown::{ExitWindowsEx, EWX_POWEROFF, EWX_SHUTDOWN, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, OpenProcessToken};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_F1, VK_F11, VK_F12, VK_F4, VK_LWIN, VK_RETURN, VK_RWIN, VK_SPACE,
    VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::pipe::PipeClient;
use super::strings::{self, Lang};
use super::util::{from_wide_buf, wide, Handle};
use crate::core::ipc::{encode, FromUi, LockView, ToUi};

const WM_INBOX: u32 = WM_APP + 1;
const EM_LIMITTEXT: u32 = 0x00C5;
const TIMER_TICK: usize = 1;
const ID_EDIT: i32 = 101;
const ID_COMBO: i32 = 102;
const ID_UNLOCK: i32 = 103;
const ID_RETRY: i32 = 104;
const ID_SHUTDOWN: i32 = 105;

static INBOX: Mutex<VecDeque<ToUi>> = Mutex::new(VecDeque::new());
static MAIN: AtomicIsize = AtomicIsize::new(0);
static LOCKED: AtomicBool = AtomicBool::new(false);
static FILTER_KEYS: AtomicBool = AtomicBool::new(false);
static HOOK: AtomicIsize = AtomicIsize::new(0);

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}
const BG: COLORREF = rgb(11, 13, 18);
const FG: COLORREF = rgb(236, 239, 245);
const DIM: COLORREF = rgb(150, 158, 175);
const ACCENT: COLORREF = rgb(255, 196, 92);

#[derive(Clone, Copy)]
struct Wall {
    hwnd: HWND,
    rect: RECT,
}

struct Fonts {
    clock: HFONT,
    title: HFONT,
    text: HFONT,
    ctrl: HFONT,
}

struct Ui {
    lang: Lang,
    demo: bool,
    walls: Vec<Wall>,
    edit: HWND,
    combo: HWND,
    b_unlock: HWND,
    b_retry: HWND,
    b_shutdown: HWND,
    toast: HWND,
    fonts: Fonts,
    view: Option<LockView>,
    status: String,
    toast_text: String,
    toast_until: Option<Instant>,
    confirm_until: Option<Instant>,
    pending_since: Option<Instant>,
    pipe: Option<PipeClient>,
    lost_since: Option<Instant>,
    exit_at: Option<Instant>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn main_hwnd() -> HWND {
    MAIN.load(Ordering::SeqCst) as HWND
}

// ---------------------------------------------------------------------------
// Taskbar, keyboard filter, foreground
// ---------------------------------------------------------------------------

unsafe fn taskbars() -> Vec<HWND> {
    let mut v = Vec::new();
    let tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
    if !tray.is_null() {
        v.push(tray);
    }
    let cls = wide("Shell_SecondaryTrayWnd");
    let mut h: HWND = null_mut();
    loop {
        h = FindWindowExW(null_mut(), h, cls.as_ptr(), null());
        if h.is_null() {
            break;
        }
        v.push(h);
    }
    v
}

fn hide_taskbar() {
    unsafe {
        for h in taskbars() {
            ShowWindow(h, SW_HIDE);
        }
    }
}

fn restore_taskbar() {
    unsafe {
        for h in taskbars() {
            ShowWindow(h, SW_SHOW);
            SetWindowPos(h, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            PostMessageW(h, WM_SETTINGCHANGE, 0, 0);
        }
    }
}

unsafe extern "system" fn keyboard_filter(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && (wparam == WM_KEYDOWN as usize || wparam == WM_SYSKEYDOWN as usize) {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        let vk = kb.vkCode as u16;
        let alt = kb.flags & LLKHF_ALTDOWN != 0;
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;

        // Developer escape, debug builds only: Ctrl+Alt+Shift+End drops the wall.
        #[cfg(debug_assertions)]
        {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_END, VK_SHIFT};
            if vk == VK_END && alt && ctrl && GetKeyState(VK_SHIFT as i32) < 0 {
                restore_taskbar();
                std::process::exit(0);
            }
        }

        if FILTER_KEYS.load(Ordering::SeqCst) {
            let block = vk == VK_LWIN
                || vk == VK_RWIN
                || (alt && matches!(vk, VK_TAB | VK_F4 | VK_ESCAPE | VK_SPACE))
                || (ctrl && vk == VK_ESCAPE)
                || matches!(vk, VK_F1 | VK_F11 | VK_F12);
            if block {
                return 1;
            }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

fn set_filter(on: bool) {
    FILTER_KEYS.store(on, Ordering::SeqCst);
    unsafe {
        let cur = HOOK.load(Ordering::SeqCst) as HHOOK;
        if on && cur.is_null() {
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_filter), GetModuleHandleW(null()), 0);
            HOOK.store(h as isize, Ordering::SeqCst);
        } else if !on && !cur.is_null() {
            UnhookWindowsHookEx(cur);
            HOOK.store(0, Ordering::SeqCst);
        }
    }
}

fn force_foreground(target: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg == target {
            return;
        }
        let ours = GetCurrentThreadId();
        let theirs = GetWindowThreadProcessId(fg, null_mut());
        if theirs != 0 && theirs != ours {
            AttachThreadInput(theirs, ours, TRUE);
            SetForegroundWindow(target);
            BringWindowToTop(target);
            AttachThreadInput(theirs, ours, 0);
        } else {
            SetForegroundWindow(target);
        }
    }
}

// ---------------------------------------------------------------------------
// Windows and layout
// ---------------------------------------------------------------------------

unsafe extern "system" fn monitor_cb(mon: HMONITOR, _hdc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
    let list = &mut *(data as *mut Vec<(RECT, bool)>);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut mi) != 0 {
        list.push((mi.rcMonitor, mi.dwFlags & MONITORINFOF_PRIMARY != 0));
    }
    TRUE
}

fn monitors() -> Vec<(RECT, bool)> {
    let mut list: Vec<(RECT, bool)> = Vec::new();
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(monitor_cb), &mut list as *mut _ as LPARAM) };
    if list.is_empty() {
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        list.push((RECT { left: 0, top: 0, right: w, bottom: h }, true));
    }
    if !list.iter().any(|m| m.1) {
        list[0].1 = true;
    }
    list.sort_by_key(|m| !m.1); // primary first
    list
}

fn font(px: i32, bold: bool) -> HFONT {
    let face = wide("Segoe UI");
    unsafe {
        CreateFontW(
            -px, 0, 0, 0,
            if bold { FW_BOLD as i32 } else { FW_NORMAL as i32 },
            0, 0, 0,
            DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, face.as_ptr(),
        )
    }
}

fn scale(r: &RECT) -> f32 {
    ((r.bottom - r.top) as f32 / 1080.0).clamp(0.6, 3.0)
}

struct Layout {
    edit: RECT,
    combo: RECT,
    unlock: RECT,
    retry: RECT,
    shutdown: RECT,
}

fn layout(r: &RECT) -> Layout {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let s = scale(r);
    let px = |v: f32| (v * s) as i32;
    let row_y = (h as f32 * 0.55) as i32;
    let (ew, cw, bw, gap, rh) = (px(260.0), px(170.0), px(210.0), px(16.0), px(56.0));
    let total = ew + cw + bw + 2 * gap;
    let x0 = (w - total) / 2;
    Layout {
        edit: RECT { left: x0, top: row_y, right: x0 + ew, bottom: row_y + rh },
        combo: RECT { left: x0 + ew + gap, top: row_y + px(8.0), right: x0 + ew + gap + cw, bottom: row_y + px(300.0) },
        unlock: RECT { left: x0 + ew + cw + 2 * gap, top: row_y, right: x0 + total, bottom: row_y + rh },
        retry: RECT { left: (w - px(240.0)) / 2, top: (h as f32 * 0.72) as i32, right: (w + px(240.0)) / 2, bottom: (h as f32 * 0.72) as i32 + px(50.0) },
        shutdown: RECT { left: (w - px(200.0)) / 2, top: h - px(96.0), right: (w + px(200.0)) / 2, bottom: h - px(52.0) },
    }
}

unsafe fn child(class: &str, text: &str, style: u32, id: i32, parent: HWND, r: &RECT, f: HFONT) -> HWND {
    let h = CreateWindowExW(
        0,
        wide(class).as_ptr(),
        wide(text).as_ptr(),
        WS_CHILD | WS_TABSTOP | style,
        r.left, r.top, r.right - r.left, r.bottom - r.top,
        parent,
        id as isize as HMENU,
        GetModuleHandleW(null()),
        null(),
    );
    SendMessageW(h, WM_SETFONT, f as WPARAM, 1);
    h
}

fn create_windows(lang: Lang, demo: bool) -> Ui {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let cls = wide("PCParentControlWall");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wall_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: CreateSolidBrush(BG),
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);

        let mons = monitors();
        let s = scale(&mons[0].0);
        let px = |v: f32| (v * s) as i32;
        let fonts = Fonts { clock: font(px(96.0), false), title: font(px(46.0), true), text: font(px(26.0), false), ctrl: font(px(28.0), false) };

        let mut walls = Vec::new();
        for (r, _primary) in &mons {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                wide(crate::brand::PRODUCT).as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                r.left, r.top, r.right - r.left, r.bottom - r.top,
                null_mut(), null_mut(), hinst, null(),
            );
            walls.push(Wall { hwnd, rect: *r });
        }
        let main = walls[0].hwnd;
        MAIN.store(main as isize, Ordering::SeqCst);

        let l = layout(&walls[0].rect);
        let edit = child("EDIT", "", WS_BORDER | (ES_CENTER | ES_NUMBER) as u32, ID_EDIT, main, &l.edit, fonts.ctrl);
        SendMessageW(edit, EM_LIMITTEXT, 12, 0);
        let combo = child("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL, ID_COMBO, main, &l.combo, fonts.ctrl);
        for (label, _) in strings::durations(lang) {
            SendMessageW(combo, CB_ADDSTRING, 0, wide(label).as_ptr() as LPARAM);
        }
        SendMessageW(combo, CB_SETCURSEL, 1, 0);
        let b_unlock = child("BUTTON", strings::label(lang, "unlock"), BS_DEFPUSHBUTTON as u32, ID_UNLOCK, main, &l.unlock, fonts.ctrl);
        let b_retry = child("BUTTON", strings::label(lang, "retry"), BS_PUSHBUTTON as u32, ID_RETRY, main, &l.retry, fonts.text);
        let b_shutdown = child("BUTTON", strings::label(lang, "shutdown"), BS_PUSHBUTTON as u32, ID_SHUTDOWN, main, &l.shutdown, fonts.text);

        // Warning toast, bottom-right of the primary monitor, never takes focus.
        let pr = walls[0].rect;
        let (tw, th) = (px(520.0), px(110.0));
        let toast = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            wide("").as_ptr(),
            WS_POPUP | WS_BORDER,
            pr.right - tw - px(24.0), pr.bottom - th - px(72.0), tw, th,
            null_mut(), null_mut(), hinst, null(),
        );

        SetTimer(main, TIMER_TICK, 500, None);
        Ui {
            lang,
            demo,
            walls,
            edit,
            combo,
            b_unlock,
            b_retry,
            b_shutdown,
            toast,
            fonts,
            view: None,
            status: String::new(),
            toast_text: String::new(),
            toast_until: None,
            confirm_until: None,
            pending_since: None,
            pipe: None,
            lost_since: None,
            exit_at: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

struct PaintSnap {
    lang: Lang,
    view: Option<LockView>,
    status: String,
    primary: bool,
    is_toast: bool,
    toast_text: String,
    title: HFONT,
    clock: HFONT,
    text: HFONT,
    code_enabled: bool,
}

unsafe fn draw(hdc: HDC, text: &str, f: HFONT, color: COLORREF, r: &mut RECT, flags: u32) {
    if text.is_empty() {
        return;
    }
    SelectObject(hdc, f);
    SetTextColor(hdc, color);
    let w: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(hdc, w.as_ptr(), w.len() as i32, r, flags | DT_NOPREFIX);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let bg = CreateSolidBrush(BG);
    FillRect(hdc, &rc, bg);
    DeleteObject(bg);
    SetBkMode(hdc, TRANSPARENT as i32);

    let snap = with_ui(|u| PaintSnap {
        lang: u.lang,
        view: u.view.clone(),
        status: u.status.clone(),
        primary: u.walls.first().map(|w| w.hwnd) == Some(hwnd),
        is_toast: u.toast == hwnd,
        toast_text: u.toast_text.clone(),
        title: u.fonts.title,
        clock: u.fonts.clock,
        text: u.fonts.text,
        code_enabled: u.view.as_ref().is_some_and(|v| v.code_enabled),
    });
    if let Some(s) = snap {
        let (w, h) = (rc.right, rc.bottom);
        let band = |y: f32, hh: i32| RECT { left: w / 12, top: (h as f32 * y) as i32, right: w - w / 12, bottom: (h as f32 * y) as i32 + hh };
        if s.is_toast {
            let mut r = rc;
            draw(hdc, &s.toast_text, s.text, ACCENT, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        } else if let Some(v) = &s.view {
            let t = strings::lock_texts(s.lang, &v.reason, v.opens_at.as_deref(), s.code_enabled);
            draw(hdc, &v.clock, s.clock, DIM, &mut band(0.12, h / 7), DT_CENTER | DT_SINGLELINE | DT_VCENTER);
            draw(hdc, &t.title, s.title, FG, &mut band(0.29, h / 12), DT_CENTER | DT_WORDBREAK);
            draw(hdc, &t.detail, s.text, DIM, &mut band(0.37, h / 10), DT_CENTER | DT_WORDBREAK);
            if let Some(m) = &v.message {
                draw(hdc, &format!("“{m}”"), s.text, ACCENT, &mut band(0.45, h / 14), DT_CENTER | DT_WORDBREAK);
            }
            if s.primary {
                if s.code_enabled {
                    draw(hdc, strings::label(s.lang, "code"), s.text, DIM, &mut band(0.505, h / 24), DT_CENTER | DT_SINGLELINE);
                }
                draw(hdc, &s.status, s.text, ACCENT, &mut band(0.63, h / 16), DT_CENTER | DT_WORDBREAK);
            }
        }
    }
    EndPaint(hwnd, &ps);
}

fn repaint_all() {
    let hs: Vec<HWND> = with_ui(|u| u.walls.iter().map(|w| w.hwnd).chain([u.toast]).collect()).unwrap_or_default();
    for h in hs {
        unsafe { InvalidateRect(h, null(), 1) };
    }
}

// ---------------------------------------------------------------------------
// State changes
// ---------------------------------------------------------------------------

fn set_status(s: String) {
    with_ui(|u| u.status = s);
    repaint_all();
}

fn apply(msg: ToUi) {
    match msg {
        ToUi::Lock { view } => {
            let first = !LOCKED.swap(true, Ordering::SeqCst);
            let info = with_ui(|u| {
                let reason_changed = u.view.as_ref().map(|v| v.reason.clone()) != Some(view.reason.clone());
                if first || reason_changed {
                    u.status.clear();
                }
                u.view = Some(view.clone());
                (u.walls.clone(), u.edit, u.combo, u.b_unlock, u.b_retry, u.demo, u.toast, u.b_shutdown)
            });
            let Some((walls, edit, combo, unlock, retry, demo, toast, shutdown)) = info else { return };
            unsafe {
                let code = if view.code_enabled { SW_SHOW } else { SW_HIDE };
                ShowWindow(edit, code);
                ShowWindow(combo, code);
                ShowWindow(unlock, code);
                let r = if matches!(view.reason.as_str(), "offline" | "unpaired") { SW_SHOW } else { SW_HIDE };
                ShowWindow(retry, r);
                ShowWindow(shutdown, SW_SHOW);
                ShowWindow(toast, SW_HIDE);
                for w in &walls {
                    SetWindowPos(w.hwnd, HWND_TOPMOST, w.rect.left, w.rect.top, w.rect.right - w.rect.left, w.rect.bottom - w.rect.top, SWP_SHOWWINDOW);
                }
                if first {
                    if !demo {
                        set_filter(true);
                        hide_taskbar();
                    }
                    force_foreground(walls[0].hwnd);
                    SetFocus(edit);
                }
            }
            repaint_all();
        }
        ToUi::Unlock => {
            LOCKED.store(false, Ordering::SeqCst);
            set_filter(false);
            restore_taskbar();
            let walls = with_ui(|u| {
                u.view = None;
                u.status.clear();
                u.pending_since = None;
                u.walls.clone()
            })
            .unwrap_or_default();
            for w in walls {
                unsafe { ShowWindow(w.hwnd, SW_HIDE) };
            }
        }
        ToUi::Warn { minutes } => {
            let toast = with_ui(|u| {
                u.toast_text = strings::warn(u.lang, minutes);
                u.toast_until = Some(Instant::now() + Duration::from_secs(15));
                u.toast
            });
            if let Some(t) = toast {
                unsafe {
                    ShowWindow(t, SW_SHOWNOACTIVATE);
                    SetWindowPos(t, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    InvalidateRect(t, null(), 1);
                }
            }
        }
        ToUi::CodeResult { ok, minutes, error, lockout_sec } => {
            let info = with_ui(|u| {
                u.pending_since = None;
                u.status = if ok {
                    strings::granted(u.lang, minutes.unwrap_or(0))
                } else {
                    match (error.as_deref(), lockout_sec) {
                        (Some("lockout"), Some(s)) => strings::lockout(u.lang, s),
                        (Some("not_configured"), _) => strings::label(u.lang, "not_configured").into(),
                        _ => strings::label(u.lang, "wrong").into(),
                    }
                };
                (u.edit, u.b_unlock)
            });
            if let Some((edit, unlock)) = info {
                unsafe {
                    SetWindowTextW(edit, wide("").as_ptr());
                    EnableWindow(unlock, TRUE);
                    SetFocus(edit);
                }
            }
            repaint_all();
        }
        ToUi::Exit => {
            set_filter(false);
            restore_taskbar();
            unsafe { PostQuitMessage(0) };
        }
    }
}

fn send(msg: &FromUi) -> bool {
    with_ui(|u| u.pipe.as_ref().map(|p| p.send(&encode(msg))).unwrap_or(false)).unwrap_or(false)
}

fn submit_code() {
    let info = with_ui(|u| (u.edit, u.combo, u.b_unlock, u.lang, u.demo));
    let Some((edit, combo, unlock, lang, demo)) = info else { return };
    let mut buf = [0u16; 32];
    unsafe { GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) };
    let code: String = from_wide_buf(&buf).chars().filter(|c| c.is_ascii_digit()).collect();
    if code.len() < 4 {
        set_status(strings::label(lang, "too_short").into());
        return;
    }
    let idx = unsafe { SendMessageW(combo, CB_GETCURSEL, 0, 0) };
    let minutes = strings::durations(lang).get(idx.max(0) as usize).map(|d| d.1).unwrap_or(60);
    if demo {
        apply(ToUi::CodeResult { ok: false, minutes: None, error: Some("wrong".into()), lockout_sec: None });
        return;
    }
    if send(&FromUi::Code { code, minutes }) {
        with_ui(|u| u.pending_since = Some(Instant::now()));
        unsafe { EnableWindow(unlock, 0) };
        set_status(strings::label(lang, "checking").into());
    } else {
        set_status(strings::label(lang, "no_service").into());
    }
}

fn shutdown_clicked() {
    let info = with_ui(|u| {
        let confirmed = u.confirm_until.is_some_and(|t| Instant::now() < t);
        if !confirmed {
            u.confirm_until = Some(Instant::now() + Duration::from_secs(5));
        }
        (confirmed, u.b_shutdown, u.lang)
    });
    let Some((confirmed, btn, lang)) = info else { return };
    if !confirmed {
        unsafe { SetWindowTextW(btn, wide(strings::label(lang, "confirm")).as_ptr()) };
        return;
    }
    unsafe {
        let mut tok = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok) != 0 {
            let tok = Handle(tok);
            let mut tp: TOKEN_PRIVILEGES = std::mem::zeroed();
            tp.PrivilegeCount = 1;
            tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            if LookupPrivilegeValueW(null(), wide("SeShutdownPrivilege").as_ptr(), &mut tp.Privileges[0].Luid) != 0 {
                AdjustTokenPrivileges(tok.0, 0, &tp, 0, null_mut(), null_mut());
            }
        }
        ExitWindowsEx(EWX_SHUTDOWN | EWX_POWEROFF, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED);
    }
}

fn on_tick() {
    // Inbox from the pipe thread is also drained here as a safety net.
    drain_inbox();
    let info = with_ui(|u| {
        let now = Instant::now();
        let mut hide_toast = None;
        if u.toast_until.is_some_and(|t| now >= t) {
            u.toast_until = None;
            hide_toast = Some(u.toast);
        }
        if u.confirm_until.is_some_and(|t| now >= t) {
            u.confirm_until = None;
            unsafe { SetWindowTextW(u.b_shutdown, wide(strings::label(u.lang, "shutdown")).as_ptr()) };
        }
        if u.pending_since.is_some_and(|t| now - t > Duration::from_secs(15)) {
            u.pending_since = None;
            u.status = strings::label(u.lang, "no_service").into();
            unsafe { EnableWindow(u.b_unlock, TRUE) };
        }
        // Pipe lost: stay locked (a new UI will replace us); quit after 30 s if unlocked.
        let lost = u.pipe.as_ref().is_some_and(|p| p.closed.load(Ordering::SeqCst));
        if lost && u.lost_since.is_none() {
            u.lost_since = Some(now);
        }
        let quit_lost = !LOCKED.load(Ordering::SeqCst) && u.lost_since.is_some_and(|t| now - t > Duration::from_secs(30));
        let quit_demo = u.exit_at.is_some_and(|t| now >= t);
        (hide_toast, u.walls.clone(), u.demo, quit_lost || quit_demo)
    });
    let Some((hide_toast, walls, demo, quit)) = info else { return };
    if let Some(t) = hide_toast {
        unsafe { ShowWindow(t, SW_HIDE) };
    }
    if quit {
        apply(ToUi::Exit);
        return;
    }
    if LOCKED.load(Ordering::SeqCst) {
        unsafe {
            for w in &walls {
                SetWindowPos(w.hwnd, HWND_TOPMOST, w.rect.left, w.rect.top, w.rect.right - w.rect.left, w.rect.bottom - w.rect.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
        if !demo {
            force_foreground(walls[0].hwnd);
            hide_taskbar();
        }
    }
}

fn drain_inbox() {
    let msgs: Vec<ToUi> = INBOX.lock().unwrap().drain(..).collect();
    for m in msgs {
        apply(m);
    }
}

unsafe extern "system" fn wall_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_INBOX => {
            drain_inbox();
            0
        }
        WM_TIMER => {
            on_tick();
            0
        }
        WM_COMMAND => {
            match (wparam & 0xffff) as i32 {
                ID_UNLOCK => submit_code(),
                ID_RETRY => {
                    send(&FromUi::RetryNow);
                }
                ID_SHUTDOWN => shutdown_clicked(),
                _ => {}
            }
            0
        }
        WM_SYSCOMMAND => {
            let cmd = (wparam & 0xfff0) as u32;
            if [SC_CLOSE, SC_MOVE, SC_SIZE, SC_MINIMIZE, SC_MAXIMIZE, SC_RESTORE, SC_KEYMENU, SC_MOUSEMENU].contains(&cmd) {
                0
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_CLOSE => 0, // closing is refused; we quit only through ToUi::Exit
        WM_QUERYENDSESSION => 1,
        WM_DESTROY => {
            if hwnd == main_hwnd() {
                PostQuitMessage(0);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

pub struct UiArgs {
    pub pipe: Option<String>,
    pub demo: Option<LockView>,
    pub demo_status: Option<String>,
    pub demo_warn: Option<u32>,
    pub exit_after: Option<u64>,
}

fn post_inbox(m: ToUi) {
    INBOX.lock().unwrap().push_back(m);
    let h = main_hwnd();
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_INBOX, 0, 0) };
    }
}

pub fn run(args: UiArgs) -> i32 {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    restore_taskbar(); // a killed previous instance may have left it hidden
    let lang = strings::detect();
    let demo = args.demo.is_some();
    let ui = create_windows(lang, demo);
    UI.with(|u| *u.borrow_mut() = Some(ui));

    if let Some(name) = &args.pipe {
        // The service sets the expected PID right after spawning us; retry briefly.
        let mut client = None;
        for _ in 0..50 {
            match PipeClient::connect(name, true, |line| {
                if let Ok(m) = serde_json::from_slice::<ToUi>(&line) {
                    post_inbox(m);
                }
            }) {
                Ok(c) => {
                    client = Some(c);
                    break;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
        match client {
            Some(c) => {
                with_ui(|u| u.pipe = Some(c));
            }
            None => return 3,
        }
    }
    // "--demo none" shows only the warning toast (the state before a lock).
    if let Some(view) = args.demo.filter(|v| v.reason != "none") {
        apply(ToUi::Lock { view });
        if let Some(s) = args.demo_status {
            set_status(s);
        }
    }
    if let Some(m) = args.demo_warn {
        apply(ToUi::Warn { minutes: m });
    }
    if let Some(sec) = args.exit_after {
        with_ui(|u| u.exit_at = Some(Instant::now() + Duration::from_secs(sec)));
    }

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            let edit = with_ui(|u| u.edit).unwrap_or(null_mut());
            if msg.hwnd == edit && msg.message == WM_KEYDOWN {
                if msg.wParam == VK_RETURN as usize {
                    submit_code();
                    continue;
                }
                if msg.wParam == VK_ESCAPE as usize {
                    SetWindowTextW(edit, wide("").as_ptr());
                    continue;
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    set_filter(false);
    restore_taskbar();
    with_ui(|u| unsafe {
        for f in [u.fonts.clock, u.fonts.title, u.fonts.text, u.fonts.ctrl] {
            DeleteObject(f);
        }
    });
    0
}
