//! The Windows service (LocalSystem) and the `Platform` implementation it uses.
//!
//! UI supervision follows docs/vigil-port/service.md §2: the wall is started in
//! the child's session; an exit is judged 10 s later (a logoff up to 30 s earlier
//! excuses it); 3 unexpected exits within 60 s log the session off and alert the
//! parent. If the wall cannot be shown for 60 s while locked, the session is
//! logged off as well (fail closed).

use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
    SessionChangeReason,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;

use super::dpapi::SecretStore;
use super::enforce::Enforcer;
use super::pipe::PipeServer;
use super::session::{self, Spawned};
use super::{data_dir, LocalConfig, Logger};
use crate::brand;
use crate::core::agent::{random_id, Agent, AgentConfig, Platform, Session};
use crate::core::ipc::{encode, FromUi, ToUi};
use crate::core::protocol::{AgentEvent, Enforcement};
use crate::platform::http::UreqTransport;

const SETTLE_MS: u64 = 10_000;
const KILL_WINDOW_MS: u64 = 60_000;
const KILLS_BEFORE_LOGOFF: usize = 3;
const LOGOFF_EXCUSE_MS: u64 = 30_000;
const CONNECT_GRACE_MS: u64 = 15_000;
const NO_WALL_LOGOFF_MS: u64 = 60_000;

pub fn mono_ms() -> u64 {
    unsafe { GetTickCount64() }
}

pub fn pc_utc_ms() -> i64 {
    let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    let t = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    ((t - 116_444_736_000_000_000) / 10_000) as i64
}

pub struct WinPlatform {
    store: SecretStore,
    cfg: LocalConfig,
    exe: String,
    log: Logger,
    pipe: Option<PipeServer>,
    ui: Option<Spawned>,
    ui_session: Option<u32>,
    ui_spawned_ms: u64,
    ui_expected: bool,
    pending_exits: Vec<u64>,
    unexpected_exits: Vec<u64>,
    was_connected: bool,
    state_msg: Option<ToUi>,
    wall_missing_since: Option<u64>,
    child_session: Option<u32>,
    admin_cache: (u64, Option<bool>),
    enforcer: Enforcer,
    events: Vec<AgentEvent>,
    logoffs: Arc<Mutex<HashMap<u32, u64>>>,
    last_spawn_error: String,
    last_guardian_check_ms: u64,
}

impl WinPlatform {
    pub fn new(cfg: LocalConfig, logoffs: Arc<Mutex<HashMap<u32, u64>>>) -> WinPlatform {
        let log = Logger::new("agent.log");
        let pipe = match PipeServer::create() {
            Ok(p) => Some(p),
            Err(e) => {
                log.line(&format!("pipe create failed: {e}"));
                None
            }
        };
        WinPlatform {
            store: SecretStore { dir: data_dir() },
            cfg,
            exe: std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            log,
            pipe,
            ui: None,
            ui_session: None,
            ui_spawned_ms: 0,
            ui_expected: false,
            pending_exits: Vec::new(),
            unexpected_exits: Vec::new(),
            was_connected: false,
            state_msg: None,
            wall_missing_since: None,
            child_session: None,
            admin_cache: (0, None),
            enforcer: Enforcer::default(),
            events: Vec::new(),
            logoffs,
            last_spawn_error: String::new(),
            last_guardian_check_ms: 0,
        }
    }

    fn event(&mut self, kind: &str, details: serde_json::Value) {
        self.events.push(AgentEvent { id: random_id(), kind: kind.into(), at_ms: pc_utc_ms(), details });
    }

    fn forget_ui(&mut self, kill: bool) {
        if let Some(ui) = self.ui.take() {
            if kill && ui.running() {
                if let Some(p) = &self.pipe {
                    p.send(&encode(&ToUi::Exit));
                }
                std::thread::sleep(Duration::from_millis(300));
                session::terminate(ui.pid);
            }
        }
        self.ui_expected = false;
        self.pending_exits.clear();
        self.unexpected_exits.clear();
        self.was_connected = false;
        if let Some(p) = &self.pipe {
            p.expected_pid.store(0, Ordering::SeqCst);
        }
    }

    fn locked(&self) -> bool {
        matches!(self.state_msg, Some(ToUi::Lock { .. }))
    }

    /// Keep exactly one wall process alive in the child's session.
    fn supervise_ui(&mut self, sid: u32) {
        let now = mono_ms();
        if self.ui_session != Some(sid) {
            self.forget_ui(true);
            self.ui_session = Some(sid);
        }
        // Process gone?
        if let Some(ui) = &self.ui {
            if !ui.running() {
                if self.ui_expected {
                    self.pending_exits.push(now);
                }
                // 3 = could not connect to the pipe (see ui::run).
                self.log.line(&format!("lock wall exited, code {:?}", ui.exit_code()));
                self.ui = None;
                self.was_connected = false;
            }
        }
        // Judge exits that have settled.
        let logoff_at = self.logoffs.lock().unwrap().get(&sid).copied();
        let mut still_pending = Vec::new();
        for t in std::mem::take(&mut self.pending_exits) {
            if now < t + SETTLE_MS {
                still_pending.push(t);
            } else if logoff_at.is_some_and(|l| l + LOGOFF_EXCUSE_MS >= t) {
                // The session was ending: not a kill.
            } else {
                self.unexpected_exits.push(t);
            }
        }
        self.pending_exits = still_pending;
        if let Some(&newest) = self.unexpected_exits.last() {
            self.unexpected_exits.retain(|&t| t + KILL_WINDOW_MS >= newest);
        }
        if self.unexpected_exits.len() >= KILLS_BEFORE_LOGOFF {
            let kills = self.unexpected_exits.len();
            let logged_off = session::logoff(sid);
            self.log.line(&format!("lock wall killed {kills} times in 60 s; logoff={logged_off}"));
            self.event("tamper_lockscreen_killed", serde_json::json!({ "kills": kills, "window_sec": 60, "logged_off": logged_off }));
            self.forget_ui(false);
            return;
        }

        // Connected? Replay the current state once after each (re)connect.
        let connected = self.pipe.as_ref().is_some_and(|p| p.is_connected());
        if connected && !self.was_connected {
            if let (Some(p), Some(m)) = (&self.pipe, &self.state_msg) {
                p.send(&encode(m));
            }
        }
        self.was_connected = connected;

        // Running but never connected: kill (not counted) and start again.
        if self.ui.is_some() && !connected && now.saturating_sub(self.ui_spawned_ms) > CONNECT_GRACE_MS {
            self.log.line("lock wall did not connect; restarting it");
            self.forget_ui(true);
            self.ui_session = Some(sid);
        }

        if self.ui.is_none() {
            if let Some(p) = &self.pipe {
                session::kill_named_in_session(sid, brand::EXE_NAME, None);
                match session::launch_in_session(sid, &self.exe, &format!("ui --pipe {}", p.name)) {
                    Ok(sp) => {
                        p.expected_pid.store(sp.pid, Ordering::SeqCst);
                        self.ui = Some(sp);
                        self.ui_spawned_ms = now;
                        self.ui_expected = true;
                        self.last_spawn_error.clear();
                    }
                    Err(e) => {
                        if e != self.last_spawn_error {
                            self.log.line(&format!("cannot start lock wall: {e}"));
                            self.last_spawn_error = e;
                        }
                    }
                }
            }
        }

        // Fail closed: locked, but no connected wall for a minute -> log off.
        if self.locked() && !connected {
            let since = *self.wall_missing_since.get_or_insert(now);
            if now - since > NO_WALL_LOGOFF_MS {
                let ok = session::logoff(sid);
                self.log.line(&format!("no lock wall for 60 s while locked; logoff={ok}"));
                self.event("wall_unavailable_logoff", serde_json::json!({ "logged_off": ok }));
                self.wall_missing_since = None;
            }
        } else {
            self.wall_missing_since = None;
        }
    }

    pub fn shutdown(&mut self) {
        self.forget_ui(true);
        self.enforcer.clear(self.cfg.child_sid.as_deref());
        if let Some(p) = &self.pipe {
            p.stop();
        }
    }
}

impl Platform for WinPlatform {
    fn mono_ms(&self) -> u64 {
        mono_ms()
    }

    fn pc_utc_ms(&self) -> i64 {
        pc_utc_ms()
    }

    fn awake_ms(&self) -> u64 {
        let mut t = 0u64;
        unsafe { QueryUnbiasedInterruptTime(&mut t) };
        t / 10_000
    }

    fn child_session(&mut self) -> Session {
        let found = session::active_session().filter(|&sid| match &self.cfg.child_sid {
            None => true,
            // Unknown owner counts as the child (fail closed).
            Some(child) => session::session_user_sid(sid).map(|s| s.eq_ignore_ascii_case(child)).unwrap_or(true),
        });
        match found {
            Some(sid) => {
                self.child_session = Some(sid);
                self.supervise_ui(sid);
                Session { active: true }
            }
            None => {
                if self.ui.is_some() {
                    self.forget_ui(true);
                }
                self.ui_session = None;
                self.child_session = None;
                Session { active: false }
            }
        }
    }

    fn child_is_admin(&mut self) -> Option<bool> {
        let now = mono_ms();
        if now.saturating_sub(self.admin_cache.0) > 60_000 || self.admin_cache.0 == 0 {
            let sid = self.cfg.child_sid.clone().or_else(|| self.child_session.and_then(session::session_user_sid));
            if let Some(sid) = sid {
                if let Some(v) = session::is_local_admin(&sid) {
                    self.admin_cache = (now, Some(v));
                }
            }
        }
        self.admin_cache.1
    }

    fn to_ui(&mut self, msg: ToUi) {
        if matches!(msg, ToUi::Lock { .. } | ToUi::Unlock) {
            self.state_msg = Some(msg.clone());
        }
        if let Some(p) = &self.pipe {
            p.send(&encode(&msg));
        }
    }

    fn from_ui(&mut self) -> Vec<FromUi> {
        let lines = self.pipe.as_ref().map(|p| p.drain()).unwrap_or_default();
        lines.iter().filter_map(|l| serde_json::from_slice(l).ok()).collect()
    }

    fn enforce(&mut self, e: &Enforcement, active: bool) {
        let sid = if active { self.child_session } else { None };
        for line in self.enforcer.apply(e, sid, self.cfg.child_sid.as_deref(), mono_ms()) {
            self.log.line(&line);
        }
    }

    fn take_events(&mut self) -> Vec<AgentEvent> {
        // Repairs done by the guardian task become alerts for the parent.
        let gfile = data_dir().join("guardian.jsonl");
        if let Ok(text) = std::fs::read_to_string(&gfile) {
            let _ = std::fs::remove_file(&gfile);
            for line in text.lines() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                    self.event("tamper_guardian_repaired", v);
                }
            }
        }
        // Mutual watch: the service makes sure the guardian task still exists.
        let now = mono_ms();
        if self.last_guardian_check_ms == 0 || now - self.last_guardian_check_ms > 600_000 {
            self.last_guardian_check_ms = now;
            if super::install::exe_path().exists() && !super::install::guardian_task_exists() {
                let ok = super::install::create_guardian_task().is_ok();
                self.log.line(&format!("guardian task was missing; recreated={ok}"));
                self.event("tamper_guardian_repaired", serde_json::json!({ "check": "guardian_task_missing", "repaired": ok }));
            }
        }
        if let Some(p) = &self.pipe {
            let n = p.rejected.swap(0, Ordering::SeqCst);
            if n > 0 {
                self.event("pipe_client_rejected", serde_json::json!({ "count": n }));
            }
        }
        std::mem::take(&mut self.events)
    }

    fn load(&mut self, name: &str) -> Option<Vec<u8>> {
        self.store.load(name)
    }

    fn save(&mut self, name: &str, data: &[u8]) {
        if let Err(e) = self.store.save(name, data) {
            self.log.line(&format!("cannot save {name}: {e}"));
        }
    }

    fn log(&mut self, msg: &str) {
        self.log.line(msg);
    }
}

// ---------------------------------------------------------------------------
// Service entry
// ---------------------------------------------------------------------------

define_windows_service!(ffi_service_main, service_main);

pub fn run_dispatcher() -> i32 {
    match service_dispatcher::start(brand::SERVICE_NAME, ffi_service_main) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("not started by the service manager: {e}");
            1
        }
    }
}

fn service_main(_args: Vec<OsString>) {
    let log = Logger::new("agent.log");
    // A panic must leave a trace; the service manager will restart us.
    std::panic::set_hook(Box::new(|info| {
        Logger::new("agent.log").line(&format!("PANIC: {info}"));
    }));
    if let Err(e) = run_service(&log) {
        log.line(&format!("service failed: {e}"));
    }
}

fn run_service(log: &Logger) -> windows_service::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(AtomicBool::new(false));
    let logoffs: Arc<Mutex<HashMap<u32, u64>>> = Arc::new(Mutex::new(HashMap::new()));

    let (st, sd, lo) = (stop.clone(), shutdown.clone(), logoffs.clone());
    let handler = move |control| -> ServiceControlHandlerResult {
        match control {
            ServiceControl::Stop => {
                st.store(true, Ordering::SeqCst);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Shutdown => {
                sd.store(true, Ordering::SeqCst);
                st.store(true, Ordering::SeqCst);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::SessionChange(p) => {
                if p.reason == SessionChangeReason::SessionLogoff {
                    lo.lock().unwrap().insert(p.notification.session_id, mono_ms());
                }
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };
    let status = service_control_handler::register(brand::SERVICE_NAME, handler)?;
    let running = |state| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN | ServiceControlAccept::SESSION_CHANGE
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::from_secs(5),
        process_id: None,
    };
    status.set_service_status(running(ServiceState::Running))?;

    let reason = agent_loop(log, &stop, &shutdown, logoffs, None, |_| status.set_service_status(running(ServiceState::StopPending)).map(|_| ()).ok());
    log.line(&format!("service stopped ({reason})"));
    status.set_service_status(running(ServiceState::Stopped))?;
    Ok(())
}

/// The service body, shared by the SCM entry and `service --console` (diagnostics
/// on test machines). `max_secs` ends the loop early. Returns the stop reason.
fn agent_loop(
    log: &Logger,
    stop: &AtomicBool,
    shutdown: &AtomicBool,
    logoffs: Arc<Mutex<HashMap<u32, u64>>>,
    max_secs: Option<u64>,
    on_stopping: impl Fn(()) -> Option<()>,
) -> &'static str {
    // Missing config still runs: the agent then locks the child as "unpaired".
    let cfg = LocalConfig::load().unwrap_or_else(|| {
        log.line("config.json missing or invalid; running unpaired (child stays locked)");
        LocalConfig::default()
    });
    log.line(&format!("service started, version {}", crate::core::agent::CLIENT_VERSION));
    let platform = WinPlatform::new(cfg.clone(), logoffs);
    log.line("platform ready");
    let mut agent = Agent::new(AgentConfig { server_url: cfg.server_url.clone() }, platform, UreqTransport::default());
    log.line(&format!("agent ready, paired={}", agent.paired()));
    let started = mono_ms();
    let mut ticks = 0u64;
    while !stop.load(Ordering::SeqCst) {
        agent.tick();
        ticks += 1;
        if ticks == 1 {
            log.line(&format!("first tick done, locked={}", agent.locked_now));
        }
        if max_secs.is_some_and(|m| mono_ms() - started > m * 1000) {
            break;
        }
        for _ in 0..5 {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    on_stopping(());
    let reason = if shutdown.load(Ordering::SeqCst) { "shutdown" } else { planned_stop().unwrap_or("service_stop") };
    agent.goodbye(reason);
    agent.save_now();
    agent.p.shutdown();
    reason
}

/// A fresh marker left by the installer just before stopping us.
fn planned_stop() -> Option<&'static str> {
    let path = data_dir().join(super::install::PLANNED_STOP_FILE);
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let mut parts = text.split_whitespace();
    let reason = parts.next()?;
    let at: i64 = parts.next()?.parse().ok()?;
    if pc_utc_ms() - at > 300_000 {
        return None;
    }
    match reason {
        "update" => Some("update"),
        "uninstall" => Some("uninstall"),
        _ => None,
    }
}

/// `pc-parent-control service --console [--seconds N]`: run the service body in a console.
pub fn run_console(max_secs: Option<u64>) -> i32 {
    let log = Logger::new("agent.log");
    std::panic::set_hook(Box::new(|info| {
        eprintln!("PANIC: {info}");
        Logger::new("agent.log").line(&format!("PANIC: {info}"));
    }));
    let stop = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let reason = agent_loop(&log, &stop, &shutdown, Arc::new(Mutex::new(HashMap::new())), max_secs, |_| Some(()));
    println!("console run ended ({reason})");
    0
}
