//! Simulated platform for the Docker end-to-end tests. Runs the real core on Linux
//! and exposes a tiny control API so a test can play the child and the clock:
//!
//!   GET  /state                       -> agent view (locked, reason, UI log…)
//!   POST /session {"active": bool}    -> child signs in / out
//!   POST /code {"code": "...", "minutes": 60}   -> typed on the wall
//!   POST /advance {"ms": 600000}      -> jump both clocks forward (looks like sleep)
//!   POST /speed {"factor": 60}        -> run the clocks faster (usage still counts)
//!   POST /event {"type": "...", "details": {}}  -> inject a platform event
//!   POST /pair {"code": "1234 5678"}  -> pair now; GET /pair -> result
//!   POST /retry                       -> "Try again" button on the wall
//!   POST /restart                     -> rebuild the agent from storage (restart)
//!   POST /shutdown                    -> exit the process

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::core::agent::{random_id, Agent, AgentConfig, Platform, Session};
use crate::core::ipc::{FromUi, ToUi};
use crate::core::protocol::{AgentEvent, Enforcement};
use crate::platform::http::UreqTransport;

#[derive(Default)]
pub struct Shared {
    pub session_active: bool,
    /// Virtual clock: virt = base_virt + (now - base_real) * factor
    pub base_virt: u64,
    pub base_real: Option<Instant>,
    pub factor: f64,
    /// Total of /advance jumps (applies to the wall clock too).
    pub jump_ms: u64,
    pub pair_request: Option<String>,
    pub pair_result: Option<serde_json::Value>,
    pub ui_log: VecDeque<ToUi>,
    pub ui_in: Vec<FromUi>,
    pub events_in: Vec<AgentEvent>,
    pub enforcement: Option<(Enforcement, bool)>,
    pub log: VecDeque<String>,
    pub status: serde_json::Value,
    pub quit: bool,
    pub restart: bool,
}

pub struct SimPlatform {
    pub shared: Arc<Mutex<Shared>>,
    start: Instant,
    epoch_at_start: i64,
    dir: PathBuf,
}

impl SimPlatform {
    pub fn new(dir: PathBuf, shared: Arc<Mutex<Shared>>) -> Self {
        std::fs::create_dir_all(&dir).ok();
        let start = Instant::now();
        {
            let mut s = shared.lock().unwrap();
            if s.base_real.is_none() {
                s.base_real = Some(start);
            }
            if s.factor == 0.0 {
                s.factor = 1.0;
            }
        }
        let epoch_at_start = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
        SimPlatform { shared, start, epoch_at_start, dir }
    }
    /// Virtual milliseconds since start.
    fn virt(&self) -> u64 {
        let s = self.shared.lock().unwrap();
        let real = s.base_real.unwrap_or(self.start).elapsed().as_millis() as f64;
        s.base_virt + (real * s.factor) as u64
    }
}

impl Platform for SimPlatform {
    fn mono_ms(&self) -> u64 {
        self.virt()
    }
    fn pc_utc_ms(&self) -> i64 {
        // Wall clock: real time plus explicit jumps. /speed only affects the
        // monotonic clock (usage counting), so signed timestamps stay valid.
        let jump = self.shared.lock().unwrap().jump_ms;
        self.epoch_at_start + self.start.elapsed().as_millis() as i64 + jump as i64
    }
    fn awake_ms(&self) -> u64 {
        self.mono_ms()
    }
    fn child_session(&mut self) -> Session {
        Session { active: self.shared.lock().unwrap().session_active }
    }
    fn child_is_admin(&mut self) -> Option<bool> {
        Some(false)
    }
    fn to_ui(&mut self, msg: ToUi) {
        let mut s = self.shared.lock().unwrap();
        s.ui_log.push_back(msg);
        while s.ui_log.len() > 50 {
            s.ui_log.pop_front();
        }
    }
    fn from_ui(&mut self) -> Vec<FromUi> {
        std::mem::take(&mut self.shared.lock().unwrap().ui_in)
    }
    fn enforce(&mut self, e: &Enforcement, active: bool) {
        self.shared.lock().unwrap().enforcement = Some((e.clone(), active));
    }
    fn take_events(&mut self) -> Vec<AgentEvent> {
        std::mem::take(&mut self.shared.lock().unwrap().events_in)
    }
    fn load(&mut self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(name)).ok()
    }
    fn save(&mut self, name: &str, data: &[u8]) {
        let tmp = self.dir.join(format!("{name}.tmp"));
        if std::fs::write(&tmp, data).is_ok() {
            let _ = std::fs::rename(tmp, self.dir.join(name));
        }
    }
    fn log(&mut self, msg: &str) {
        println!("[sim] {msg}");
        let mut s = self.shared.lock().unwrap();
        s.log.push_back(msg.to_string());
        while s.log.len() > 100 {
            s.log.pop_front();
        }
    }
}

/// Fold elapsed real time into base_virt before changing the clock.
fn rebase(s: &mut Shared) {
    let now = Instant::now();
    if let Some(br) = s.base_real {
        s.base_virt += (br.elapsed().as_millis() as f64 * s.factor) as u64;
    }
    s.base_real = Some(now);
}

fn respond(stream: &mut std::net::TcpStream, code: u16, body: &serde_json::Value) {
    let b = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
        b.len()
    );
}

fn serve_control(addr: &str, shared: Arc<Mutex<Shared>>) {
    let listener = TcpListener::bind(addr).expect("bind control port");
    for stream in listener.incoming().flatten() {
        let mut stream = stream;
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; len];
        let _ = reader.read_exact(&mut body);
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or(json!({}));
        let mut s = shared.lock().unwrap();
        match (method.as_str(), path.as_str()) {
            ("GET", "/state") => {
                let mut out = s.status.clone();
                out["ui_log"] = json!(s.ui_log.iter().collect::<Vec<_>>());
                out["log"] = json!(s.log.iter().collect::<Vec<_>>());
                out["enforcement"] = json!(s.enforcement.as_ref().map(|(e, a)| json!({"e": e, "active": a})));
                respond(&mut stream, 200, &out);
            }
            ("POST", "/session") => {
                s.session_active = v["active"].as_bool().unwrap_or(false);
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            ("POST", "/code") => {
                s.ui_in.push(FromUi::Code {
                    code: v["code"].as_str().unwrap_or("").to_string(),
                    minutes: v["minutes"].as_u64().unwrap_or(60) as u32,
                });
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            ("POST", "/advance") => {
                rebase(&mut s);
                let ms = v["ms"].as_u64().unwrap_or(0);
                s.base_virt += ms;
                s.jump_ms += ms;
                respond(&mut stream, 200, &json!({"ok": true, "virt_ms": s.base_virt}));
            }
            ("POST", "/speed") => {
                rebase(&mut s);
                s.factor = v["factor"].as_f64().unwrap_or(1.0).clamp(0.0, 1000.0);
                respond(&mut stream, 200, &json!({"ok": true, "factor": s.factor}));
            }
            ("POST", "/event") => {
                s.events_in.push(AgentEvent {
                    id: random_id(),
                    kind: v["type"].as_str().unwrap_or("test").to_string(),
                    at_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64,
                    details: v["details"].clone(),
                });
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            ("POST", "/clear_ui_log") => {
                s.ui_log.clear();
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            ("POST", "/pair") => {
                s.pair_result = None;
                s.pair_request = Some(v["code"].as_str().unwrap_or("").to_string());
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            ("GET", "/pair") => {
                let r = s.pair_result.clone().unwrap_or(json!(null));
                respond(&mut stream, 200, &json!({"result": r}));
            }
            ("POST", "/retry") => {
                s.ui_in.push(FromUi::RetryNow);
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            ("POST", "/restart") => {
                s.restart = true;
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            ("POST", "/shutdown") => {
                s.quit = true;
                respond(&mut stream, 200, &json!({"ok": true}));
            }
            _ => respond(&mut stream, 404, &json!({"error": "not found"})),
        }
    }
}

pub struct SimArgs {
    pub server: String,
    pub data: PathBuf,
    pub control: String,
    pub pair_code: Option<String>,
    pub session_active: bool,
}

pub fn run(args: SimArgs) -> i32 {
    let shared = Arc::new(Mutex::new(Shared { session_active: args.session_active, ..Default::default() }));
    let mut platform = SimPlatform::new(args.data.clone(), shared.clone());

    if platform.load(crate::core::agent::STORE_KEY).is_none() {
        let Some(code) = args.pair_code.as_deref() else {
            eprintln!("[sim] not paired and no --pair code given; running unpaired");
            return run_loop(args, platform, shared);
        };
        let mut t = UreqTransport::default();
        match crate::core::agent::pair(&mut t, &args.server, code) {
            Ok(key) => {
                platform.save(crate::core::agent::STORE_KEY, key.as_bytes());
                println!("[sim] paired with {}", args.server);
            }
            Err(e) => {
                eprintln!("[sim] pairing failed: {e:?}");
                return 3;
            }
        }
    }
    run_loop(args, platform, shared)
}

fn run_loop(args: SimArgs, platform: SimPlatform, shared: Arc<Mutex<Shared>>) -> i32 {
    let ctl_shared = shared.clone();
    let addr = args.control.clone();
    std::thread::spawn(move || serve_control(&addr, ctl_shared));
    let mut agent = Agent::new(AgentConfig { server_url: args.server.clone() }, platform, UreqTransport::default());
    println!("[sim] agent running, control on {}", args.control);
    loop {
        if std::mem::take(&mut shared.lock().unwrap().restart) {
            // Simulate a process restart: save, drop, rebuild from storage.
            agent.save_now();
            drop(agent);
            let p = SimPlatform::new(args.data.clone(), shared.clone());
            agent = Agent::new(AgentConfig { server_url: args.server.clone() }, p, UreqTransport::default());
            println!("[sim] agent restarted from storage");
        }
        let req = shared.lock().unwrap().pair_request.take();
        if let Some(code) = req {
            let server = agent.cfg.server_url.clone();
            let result = match crate::core::agent::pair(&mut agent.t, &server, &code) {
                Ok(key) => json!({"ok": agent.set_key(&key)}),
                Err(e) => json!({"ok": false, "error": format!("{e:?}")}),
            };
            agent.p.log(&format!("pairing: {result}"));
            shared.lock().unwrap().pair_result = Some(result);
        }
        agent.tick();
        let d = agent.last_decision.clone();
        let today = crate::core::time::local_at(agent.saved.clock.now(agent.p.pc_utc_ms()), &agent.saved.tz).date;
        let status = json!({
            "paired": agent.paired(),
            "server_ok": agent.server_ok(),
            "locked": agent.locked_now,
            "decision": d,
            "today": today,
            "state": agent.effective_state(&today),
            "my_usage_sec": agent.saved.usage.seconds(&today),
            "pending_grants": agent.saved.unlock.pending.len(),
            "pending_events": agent.saved.events.len(),
            "secrets_configured": agent.secrets.configured(),
            "policy": agent.saved.policy,
        });
        {
            let mut s = shared.lock().unwrap();
            s.status = status;
            if s.quit {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    agent.save_now();
    0
}
