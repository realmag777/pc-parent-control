//! Setup wizard for the parent (double-click `pc-parent-control.exe`). Three steps:
//! connect (server + pairing code) -> child's account -> protections -> Install.
//! When already installed it opens a menu: check, repair/update, pair again,
//! uninstall. All real work is in `install.rs`; this is only the window.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows_sys::Win32::Graphics::Gdi::{
    UpdateWindow, CreateFontW, GetSysColorBrush, SetBkMode, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_WINDOW, DEFAULT_CHARSET,
    DEFAULT_PITCH, FW_BOLD, FW_NORMAL, HDC, HFONT, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::install::{self, Account, Child, InstallRequest, Protections};
use super::strings::{detect, Lang};
use super::util::{from_wide_buf, wide};
use super::LocalConfig;

const WM_PROGRESS: u32 = WM_APP + 2;
const W: i32 = 640;
const H: i32 = 520;

// Control ids
const ID_NEXT: i32 = 201;
const ID_BACK: i32 = 202;
const ID_URL: i32 = 203;
const ID_CODE: i32 = 204;
const ID_LIST: i32 = 205;
const ID_R_EXISTING: i32 = 206;
const ID_R_CREATE: i32 = 207;
const ID_R_EVERYONE: i32 = 208;
const ID_NAME: i32 = 209;
const ID_PW: i32 = 210;
const ID_C_TASKMGR: i32 = 211;
const ID_C_SHORTCUTS: i32 = 212;
const ID_C_SAFEMODE: i32 = 213;
const ID_M_VERIFY: i32 = 214;
const ID_M_REPAIR: i32 = 215;
const ID_M_REPAIR_PAIR: i32 = 216;
const ID_M_UNINSTALL: i32 = 217;

fn t(lang: Lang, key: &str) -> &'static str {
    match (lang, key) {
        (Lang::Ru, "title") => "PC Parent Control — установка",
        (Lang::Es, "title") => "PC Parent Control — instalación",
        (_, "title") => "PC Parent Control — setup",
        (Lang::Ru, "p1") => "Шаг 1 из 3. Подключение к вашему серверу",
        (Lang::Es, "p1") => "Paso 1 de 3. Conexión con tu servidor",
        (_, "p1") => "Step 1 of 3. Connect to your server",
        (Lang::Ru, "url") => "Адрес сервера (например, kids.example.com)",
        (Lang::Es, "url") => "Dirección del servidor (p. ej. kids.example.com)",
        (_, "url") => "Server address (e.g. kids.example.com)",
        (Lang::Ru, "code") => "Код сопряжения из панели (Добавить компьютер)",
        (Lang::Es, "code") => "Código de vinculación del panel (Añadir ordenador)",
        (_, "code") => "Pairing code from your panel (Add computer)",
        (Lang::Ru, "p2") => "Шаг 2 из 3. Для чьего аккаунта ограничения?",
        (Lang::Es, "p2") => "Paso 2 de 3. ¿Para qué cuenta son los límites?",
        (_, "p2") => "Step 2 of 3. Whose account gets the limits?",
        (Lang::Ru, "existing") => "Существующий аккаунт ребёнка:",
        (Lang::Es, "existing") => "Cuenta existente del niño:",
        (_, "existing") => "The child's existing account:",
        (Lang::Ru, "create") => "Создать новый обычный аккаунт для ребёнка (рекомендуется):",
        (Lang::Es, "create") => "Crear una cuenta estándar nueva para el niño (recomendado):",
        (_, "create") => "Create a new standard account for the child (recommended):",
        (Lang::Ru, "name_pw") => "Имя и пароль (пароль можно не задавать)",
        (Lang::Es, "name_pw") => "Nombre y contraseña (la contraseña es opcional)",
        (_, "name_pw") => "Name and password (password is optional)",
        (Lang::Ru, "everyone") => "Все, кто входит на этот компьютер (не рекомендуется)",
        (Lang::Es, "everyone") => "Todos los que entren en este ordenador (no recomendado)",
        (_, "everyone") => "Everyone who signs in on this PC (not recommended)",
        (Lang::Ru, "admin_warn") => "Внимание: у этого аккаунта права администратора — ребёнок сможет удалить программу. Лучше отдельный обычный аккаунт.",
        (Lang::Es, "admin_warn") => "Atención: esta cuenta es administrador; el niño podría quitar el programa. Mejor una cuenta estándar aparte.",
        (_, "admin_warn") => "Warning: this account is an administrator, so the child could remove the program. A separate standard account is better.",
        (Lang::Ru, "p3") => "Шаг 3 из 3. Защита",
        (Lang::Es, "p3") => "Paso 3 de 3. Protección",
        (_, "p3") => "Step 3 of 3. Protection",
        (Lang::Ru, "taskmgr") => "Запретить ребёнку Диспетчер задач и смену пароля",
        (Lang::Es, "taskmgr") => "Bloquear al niño el Administrador de tareas y el cambio de contraseña",
        (_, "taskmgr") => "Block Task Manager and password change for the child",
        (Lang::Ru, "shortcuts") => "Отключить трюки с залипанием клавиш и т. п.",
        (Lang::Es, "shortcuts") => "Desactivar trucos de teclas especiales",
        (_, "shortcuts") => "Turn off sticky-keys tricks",
        (Lang::Ru, "safemode") => "Работать и в безопасном режиме Windows",
        (Lang::Es, "safemode") => "Funcionar también en el modo seguro de Windows",
        (_, "safemode") => "Keep working in Windows Safe Mode",
        (Lang::Ru, "panel_note") => "Расписание, лимит, коды разблокировки и запреты сайтов настраиваются в вашей панели.",
        (Lang::Es, "panel_note") => "Horario, límite, códigos y sitios bloqueados se configuran en tu panel.",
        (_, "panel_note") => "Schedule, limit, unlock codes and blocked sites are set in your panel.",
        (Lang::Ru, "next") => "Далее >",
        (Lang::Es, "next") => "Siguiente >",
        (_, "next") => "Next >",
        (Lang::Ru, "back") => "< Назад",
        (Lang::Es, "back") => "< Atrás",
        (_, "back") => "< Back",
        (Lang::Ru, "install") => "Установить",
        (Lang::Es, "install") => "Instalar",
        (_, "install") => "Install",
        (Lang::Ru, "close") => "Закрыть",
        (Lang::Es, "close") => "Cerrar",
        (_, "close") => "Close",
        (Lang::Ru, "checking") => "Проверяю сервер…",
        (Lang::Es, "checking") => "Comprobando el servidor…",
        (_, "checking") => "Checking the server…",
        (Lang::Ru, "bad_code") => "Код — это 8 цифр из панели.",
        (Lang::Es, "bad_code") => "El código son 8 cifras del panel.",
        (_, "bad_code") => "The code is 8 digits from your panel.",
        (Lang::Ru, "pick") => "Выберите аккаунт или создайте новый.",
        (Lang::Es, "pick") => "Elige una cuenta o crea una nueva.",
        (_, "pick") => "Choose an account or create a new one.",
        (Lang::Ru, "working") => "Устанавливаю…",
        (Lang::Es, "working") => "Instalando…",
        (_, "working") => "Installing…",
        (Lang::Ru, "done") => "Готово. Ребёнок может входить в свой аккаунт.",
        (Lang::Es, "done") => "Listo. El niño ya puede entrar en su cuenta.",
        (_, "done") => "Done. The child can sign in to their account now.",
        (Lang::Ru, "failed") => "Не получилось:",
        (Lang::Es, "failed") => "No se pudo:",
        (_, "failed") => "Failed:",
        (Lang::Ru, "menu") => "Программа уже установлена.",
        (Lang::Es, "menu") => "El programa ya está instalado.",
        (_, "menu") => "The program is already installed.",
        (Lang::Ru, "verify") => "Проверить",
        (Lang::Es, "verify") => "Comprobar",
        (_, "verify") => "Check",
        (Lang::Ru, "repair") => "Обновить / починить",
        (Lang::Es, "repair") => "Actualizar / reparar",
        (_, "repair") => "Update / repair",
        (Lang::Ru, "repair_pair") => "Связать заново…",
        (Lang::Es, "repair_pair") => "Vincular de nuevo…",
        (_, "repair_pair") => "Pair again…",
        (Lang::Ru, "uninstall") => "Удалить",
        (Lang::Es, "uninstall") => "Desinstalar",
        (_, "uninstall") => "Uninstall",
        _ => "",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Menu,
    Connect,
    Account,
    Options,
    Progress,
}

struct Setup {
    lang: Lang,
    hwnd: HWND,
    page: Page,
    font: HFONT,
    bold: HFONT,
    controls: Vec<(HWND, Page)>,
    title: HWND,
    status: HWND,
    url: HWND,
    code: HWND,
    list: HWND,
    r_existing: HWND,
    r_create: HWND,
    r_everyone: HWND,
    name: HWND,
    pw: HWND,
    warn: HWND,
    c_taskmgr: HWND,
    c_shortcuts: HWND,
    c_safemode: HWND,
    progress: HWND,
    b_next: HWND,
    b_back: HWND,
    accounts: Vec<Account>,
    busy: bool,
    repair_mode: bool,
}

thread_local! {
    static S: RefCell<Option<Setup>> = const { RefCell::new(None) };
}
static PROGRESS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn with<R>(f: impl FnOnce(&mut Setup) -> R) -> Option<R> {
    S.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn font(px: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(-px, 0, 0, 0, if bold { FW_BOLD as i32 } else { FW_NORMAL as i32 }, 0, 0, 0, DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, wide("Segoe UI").as_ptr())
    }
}

unsafe fn ctl(parent: HWND, class: &str, text: &str, style: u32, id: i32, x: i32, y: i32, w: i32, h: i32, f: HFONT) -> HWND {
    let h = CreateWindowExW(
        if class == "EDIT" || class == "LISTBOX" { WS_EX_CLIENTEDGE } else { 0 },
        wide(class).as_ptr(), wide(text).as_ptr(), WS_CHILD | style, x, y, w, h, parent, id as isize as HMENU,
        GetModuleHandleW(null()), null(),
    );
    SendMessageW(h, WM_SETFONT, f as WPARAM, 1);
    h
}

fn text_of(h: HWND) -> String {
    let mut buf = [0u16; 512];
    unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide_buf(&buf)
}

fn set_text(h: HWND, s: &str) {
    unsafe { SetWindowTextW(h, wide(s).as_ptr()) };
}

fn checked(h: HWND) -> bool {
    unsafe { SendMessageW(h, BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
}

fn check(h: HWND, on: bool) {
    unsafe { SendMessageW(h, BM_SETCHECK, if on { BST_CHECKED } else { BST_UNCHECKED } as WPARAM, 0) };
}

fn show_page(page: Page) {
    let info = with(|s| {
        s.page = page;
        let lang = s.lang;
        let title = match page {
            Page::Menu => t(lang, "menu"),
            Page::Connect => t(lang, "p1"),
            Page::Account => t(lang, "p2"),
            Page::Options => t(lang, "p3"),
            Page::Progress => t(lang, "working"),
        };
        set_text(s.title, title);
        set_text(s.status, "");
        let next = match page {
            Page::Options => t(lang, "install"),
            Page::Menu | Page::Progress => t(lang, "close"),
            _ => t(lang, "next"),
        };
        set_text(s.b_next, next);
        (s.controls.clone(), s.b_back, page)
    });
    let Some((controls, back, page)) = info else { return };
    unsafe {
        for (h, p) in controls {
            ShowWindow(h, if p == page { SW_SHOW } else { SW_HIDE });
        }
        ShowWindow(back, if matches!(page, Page::Account | Page::Options) { SW_SHOW } else { SW_HIDE });
    }
    update_admin_warning();
}

fn update_admin_warning() {
    with(|s| {
        let idx = unsafe { SendMessageW(s.list, LB_GETCURSEL, 0, 0) };
        let admin = checked(s.r_existing) && idx >= 0 && s.accounts.get(idx as usize).is_some_and(|a| a.admin);
        unsafe { ShowWindow(s.warn, if s.page == Page::Account && (admin || checked(s.r_everyone)) { SW_SHOW } else { SW_HIDE }) };
    });
}

fn add_progress_line(line: &str) {
    with(|s| unsafe {
        SendMessageW(s.progress, LB_ADDSTRING, 0, wide(line).as_ptr() as LPARAM);
        let n = SendMessageW(s.progress, LB_GETCOUNT, 0, 0);
        SendMessageW(s.progress, LB_SETTOPINDEX, (n - 1).max(0) as WPARAM, 0);
    });
}

fn run_in_background(job: impl FnOnce(&mut dyn FnMut(&str, bool)) -> Result<String, String> + Send + 'static) {
    let hwnd = with(|s| {
        s.busy = true;
        unsafe {
            EnableWindow(s.b_next, 0);
            SendMessageW(s.progress, LB_RESETCONTENT, 0, 0);
        }
        s.hwnd as isize
    })
    .unwrap_or(0);
    show_page(Page::Progress);
    std::thread::spawn(move || {
        let push = |line: String| {
            PROGRESS.lock().unwrap().push(line);
            unsafe { PostMessageW(hwnd as HWND, WM_PROGRESS, 0, 0) };
        };
        let mut step = |name: &str, ok: bool| push(format!("{}  {name}", if ok { "✓" } else { "✗" }));
        let result = job(&mut step);
        push(match result {
            Ok(msg) => format!("\u{0}OK{msg}"),
            Err(e) => format!("\u{0}ERR{e}"),
        });
    });
}

fn on_progress() {
    let lines: Vec<String> = PROGRESS.lock().unwrap().drain(..).collect();
    for l in lines {
        if let Some(msg) = l.strip_prefix("\u{0}OK") {
            add_progress_line("");
            add_progress_line(msg);
            with(|s| {
                s.busy = false;
                unsafe { EnableWindow(s.b_next, 1) };
                set_text(s.b_next, t(s.lang, "close"));
            });
        } else if let Some(err) = l.strip_prefix("\u{0}ERR") {
            add_progress_line("");
            let lang = with(|s| s.lang).unwrap_or(Lang::En);
            add_progress_line(&format!("{} {err}", t(lang, "failed")));
            with(|s| {
                s.busy = false;
                unsafe {
                    EnableWindow(s.b_next, 1);
                    ShowWindow(s.b_back, SW_SHOW);
                }
                set_text(s.b_next, t(s.lang, "close"));
            });
        } else {
            add_progress_line(&l);
        }
    }
}

fn next_clicked() {
    let Some((page, lang, busy)) = with(|s| (s.page, s.lang, s.busy)) else { return };
    if busy {
        return;
    }
    match page {
        Page::Menu | Page::Progress => unsafe { PostQuitMessage(0) },
        Page::Connect => {
            let (url_h, code_h, status) = with(|s| (s.url, s.code, s.status)).unwrap();
            let url = install::normalize_url(&text_of(url_h));
            let code: String = text_of(code_h).chars().filter(|c| c.is_ascii_digit()).collect();
            if code.len() != 8 {
                set_text(status, t(lang, "bad_code"));
                return;
            }
            set_text(status, t(lang, "checking"));
            unsafe { UpdateWindow(status) };
            match install::check_server(&url) {
                Ok(()) => {
                    set_text(url_h, &url);
                    let repair = with(|s| s.repair_mode).unwrap_or(false);
                    if repair {
                        start_install(true);
                    } else {
                        show_page(Page::Account);
                    }
                }
                Err(e) => set_text(status, &e),
            }
        }
        Page::Account => {
            let ok = with(|s| {
                let idx = unsafe { SendMessageW(s.list, LB_GETCURSEL, 0, 0) };
                (checked(s.r_existing) && idx >= 0)
                    || (checked(s.r_create) && install::name_problem(&text_of(s.name)).is_none())
                    || checked(s.r_everyone)
            })
            .unwrap_or(false);
            if ok {
                show_page(Page::Options);
            } else {
                with(|s| set_text(s.status, t(lang, "pick")));
            }
        }
        Page::Options => start_install(false),
    }
}

fn start_install(keep_account: bool) {
    let req = with(|s| {
        let idx = unsafe { SendMessageW(s.list, LB_GETCURSEL, 0, 0) };
        let existing = LocalConfig::load();
        let child = if keep_account {
            existing.as_ref().and_then(|c| c.child_sid.clone()).map(Child::Existing).unwrap_or(Child::Everyone)
        } else if checked(s.r_create) {
            Child::Create { name: text_of(s.name).trim().to_string(), password: text_of(s.pw) }
        } else if checked(s.r_existing) && idx >= 0 {
            Child::Existing(s.accounts[idx as usize].sid.clone())
        } else {
            Child::Everyone
        };
        let protections = if keep_account {
            existing.map(|c| c.protections).unwrap_or_default()
        } else {
            Protections { task_manager: checked(s.c_taskmgr), shortcuts: checked(s.c_shortcuts), safe_mode: checked(s.c_safemode) }
        };
        let code: String = text_of(s.code).chars().filter(|c| c.is_ascii_digit()).collect();
        (InstallRequest { server_url: text_of(s.url), pairing_code: Some(code), child, protections, start: true }, s.lang)
    });
    let Some((req, lang)) = req else { return };
    run_in_background(move |step| {
        install::install(&req, step)?;
        Ok(t(lang, "done").to_string())
    });
}

fn menu_action(id: i32) {
    let lang = with(|s| s.lang).unwrap_or(Lang::En);
    match id {
        ID_M_VERIFY => run_in_background(|step| {
            let all = install::verify();
            for (name, ok) in &all {
                step(name, *ok);
            }
            if all.iter().all(|c| c.1) { Ok("OK".into()) } else { Err("see the list above".into()) }
        }),
        ID_M_REPAIR => run_in_background(move |step| {
            let cfg = LocalConfig::load().ok_or("settings missing; use Pair again")?;
            let req = InstallRequest {
                server_url: cfg.server_url.clone(),
                pairing_code: None,
                child: cfg.child_sid.clone().map(Child::Existing).unwrap_or(Child::Everyone),
                protections: cfg.protections.clone(),
                start: true,
            };
            install::install(&req, step)?;
            Ok(t(lang, "done").to_string())
        }),
        ID_M_REPAIR_PAIR => {
            with(|s| {
                s.repair_mode = true;
                if let Some(c) = LocalConfig::load() {
                    set_text(s.url, &c.server_url);
                }
            });
            show_page(Page::Connect);
            with(|s| set_text(s.b_next, t(lang, "install")));
        }
        ID_M_UNINSTALL => run_in_background(|step| {
            install::uninstall(step);
            Ok("OK".into())
        }),
        _ => {}
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam & 0xffff) as i32;
            let code = ((wparam >> 16) & 0xffff) as u32;
            match id {
                ID_NEXT => next_clicked(),
                ID_BACK => {
                    let p = with(|s| s.page).unwrap_or(Page::Connect);
                    show_page(match p {
                        Page::Options => Page::Account,
                        Page::Progress => Page::Options,
                        _ => Page::Connect,
                    });
                }
                ID_LIST if code == LBN_SELCHANGE => {
                    with(|s| {
                        check(s.r_existing, true);
                        check(s.r_create, false);
                        check(s.r_everyone, false);
                    });
                    update_admin_warning();
                }
                ID_R_EXISTING | ID_R_CREATE | ID_R_EVERYONE => update_admin_warning(),
                ID_M_VERIFY | ID_M_REPAIR | ID_M_REPAIR_PAIR | ID_M_UNINSTALL => menu_action(id),
                _ => {}
            }
            0
        }
        WM_PROGRESS => {
            on_progress();
            0
        }
        WM_CTLCOLORSTATIC => {
            SetBkMode(wparam as HDC, TRANSPARENT as i32);
            GetSysColorBrush(COLOR_WINDOW) as LRESULT
        }
        WM_CLOSE => {
            if !with(|s| s.busy).unwrap_or(false) {
                PostQuitMessage(0);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// `page`: open a given page directly (visual checks: connect|account|options|menu).
pub fn run(page: Option<&str>) -> i32 {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let lang = detect();
    unsafe {
        let hinst = GetModuleHandleW(null());
        let cls = wide("PCParentControlSetup");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(proc_),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);
        let sx = (GetSystemMetrics(SM_CXSCREEN) - W) / 2;
        let sy = (GetSystemMetrics(SM_CYSCREEN) - H) / 2;
        let hwnd = CreateWindowExW(0, cls.as_ptr(), wide(t(lang, "title")).as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, sx, sy, W, H, null_mut(), null_mut(), hinst, null());

        let f = font(17, false);
        let b = font(21, true);
        let v = WS_VISIBLE;
        let mut c: Vec<(HWND, Page)> = Vec::new();
        let title = ctl(hwnd, "STATIC", "", v, 0, 24, 18, W - 60, 30, b);
        let status = ctl(hwnd, "STATIC", "", v, 0, 24, H - 130, W - 60, 40, f);

        // Connect
        c.push((ctl(hwnd, "STATIC", t(lang, "url"), 0, 0, 24, 70, W - 60, 22, f), Page::Connect));
        let url = ctl(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, ID_URL, 24, 94, W - 60, 30, f);
        c.push((url, Page::Connect));
        c.push((ctl(hwnd, "STATIC", t(lang, "code"), 0, 0, 24, 140, W - 60, 22, f), Page::Connect));
        let code = ctl(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, ID_CODE, 24, 164, 200, 30, f);
        c.push((code, Page::Connect));

        // Account
        let r_existing = ctl(hwnd, "BUTTON", t(lang, "existing"), BS_AUTORADIOBUTTON as u32 | WS_GROUP | WS_TABSTOP, ID_R_EXISTING, 24, 62, W - 60, 24, f);
        let list = ctl(hwnd, "LISTBOX", "", (LBS_NOTIFY as u32) | WS_VSCROLL | WS_TABSTOP, ID_LIST, 44, 88, W - 80, 110, f);
        let r_create = ctl(hwnd, "BUTTON", t(lang, "create"), BS_AUTORADIOBUTTON as u32, ID_R_CREATE, 24, 206, W - 60, 24, f);
        let name_lbl = ctl(hwnd, "STATIC", t(lang, "name_pw"), 0, 0, 44, 232, W - 80, 22, f);
        let name = ctl(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, ID_NAME, 44, 256, 220, 28, f);
        let pw = ctl(hwnd, "EDIT", "", (ES_AUTOHSCROLL | ES_PASSWORD) as u32 | WS_TABSTOP, ID_PW, 276, 256, 220, 28, f);
        let r_everyone = ctl(hwnd, "BUTTON", t(lang, "everyone"), BS_AUTORADIOBUTTON as u32, ID_R_EVERYONE, 24, 294, W - 60, 24, f);
        let warn = ctl(hwnd, "STATIC", t(lang, "admin_warn"), 0, 0, 24, 324, W - 60, 46, f);
        for h in [r_existing, list, r_create, name_lbl, name, pw, r_everyone] {
            c.push((h, Page::Account));
        }

        // Options
        let c_taskmgr = ctl(hwnd, "BUTTON", t(lang, "taskmgr"), (BS_AUTOCHECKBOX | BS_MULTILINE) as u32 | WS_TABSTOP, ID_C_TASKMGR, 24, 72, W - 60, 30, f);
        let c_shortcuts = ctl(hwnd, "BUTTON", t(lang, "shortcuts"), (BS_AUTOCHECKBOX | BS_MULTILINE) as u32 | WS_TABSTOP, ID_C_SHORTCUTS, 24, 106, W - 60, 30, f);
        let c_safemode = ctl(hwnd, "BUTTON", t(lang, "safemode"), (BS_AUTOCHECKBOX | BS_MULTILINE) as u32 | WS_TABSTOP, ID_C_SAFEMODE, 24, 140, W - 60, 30, f);
        let note = ctl(hwnd, "STATIC", t(lang, "panel_note"), 0, 0, 24, 190, W - 60, 48, f);
        for h in [c_taskmgr, c_shortcuts, c_safemode, note] {
            check(h, true);
            c.push((h, Page::Options));
        }

        // Progress
        let progress = ctl(hwnd, "LISTBOX", "", WS_VSCROLL | (LBS_NOSEL as u32), 0, 24, 62, W - 60, 300, f);
        c.push((progress, Page::Progress));

        // Menu
        let installed = LocalConfig::load();
        let server_line = installed.as_ref().map(|c| c.server_url.clone()).unwrap_or_default();
        c.push((ctl(hwnd, "STATIC", &server_line, 0, 0, 24, 58, W - 60, 22, f), Page::Menu));
        for (i, (id, key)) in [(ID_M_VERIFY, "verify"), (ID_M_REPAIR, "repair"), (ID_M_REPAIR_PAIR, "repair_pair"), (ID_M_UNINSTALL, "uninstall")].iter().enumerate() {
            c.push((ctl(hwnd, "BUTTON", t(lang, key), WS_TABSTOP, *id, 24, 96 + i as i32 * 48, 260, 38, f), Page::Menu));
        }

        let b_back = ctl(hwnd, "BUTTON", t(lang, "back"), WS_TABSTOP, ID_BACK, W - 330, H - 84, 140, 36, f);
        let b_next = ctl(hwnd, "BUTTON", t(lang, "next"), v | WS_TABSTOP | BS_DEFPUSHBUTTON as u32, ID_NEXT, W - 180, H - 84, 140, 36, f);

        let accounts = install::accounts();
        for a in &accounts {
            let mut label = a.name.clone();
            if a.admin {
                label.push_str(match lang { Lang::Ru => "  (администратор)", Lang::Es => "  (administrador)", Lang::En => "  (administrator)" });
            }
            if a.is_me {
                label.push_str(match lang { Lang::Ru => "  — это вы", Lang::Es => "  — eres tú", Lang::En => "  — you" });
            }
            SendMessageW(list, LB_ADDSTRING, 0, wide(&label).as_ptr() as LPARAM);
        }
        // Default: create a new account when the only account is the parent's.
        let only_me = accounts.iter().all(|a| a.is_me);
        check(if only_me { r_create } else { r_existing }, true);
        if !only_me {
            if let Some(i) = accounts.iter().position(|a| !a.is_me && !a.admin) {
                SendMessageW(list, LB_SETCURSEL, i as WPARAM, 0);
            }
        }

        S.with(|s| {
            *s.borrow_mut() = Some(Setup {
                lang, hwnd, page: Page::Connect, font: f, bold: b, controls: c, title, status, url, code, list,
                r_existing, r_create, r_everyone, name, pw, warn, c_taskmgr, c_shortcuts, c_safemode, progress,
                b_next, b_back, accounts, busy: false, repair_mode: false,
            })
        });
        let first = match page {
            Some("account") => Page::Account,
            Some("options") => Page::Options,
            Some("menu") => Page::Menu,
            Some(_) => Page::Connect,
            None if installed.is_some() && install::service_exists() => Page::Menu,
            None => Page::Connect,
        };
        show_page(first);
        ShowWindow(hwnd, SW_SHOW);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = with(|s| (s.font, s.bold));
    }
    0
}
