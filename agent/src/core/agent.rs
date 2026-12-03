//! The agent's main loop, independent of the OS. The Windows service and the
//! Linux `sim` agent both drive `Agent::tick()` about once a second.
//!
//! Every decision is made locally from the last policy/state the server sent plus
//! local usage and local code grants, so the PC keeps enforcing the rules when the
//! server is unreachable. When the server answers, its state replaces ours.

use serde::{Deserialize, Serialize};

use super::blocklist;
use super::clock::{parse_server_time, ServerClock};
use super::ipc::{FromUi, LockView, ToUi};
use super::policy::{decide, ChildState, Decision, Policy};
use super::protocol::{AgentEvent, Enforcement, HeartbeatReq, HeartbeatResp, PairReq, PairResp};
use super::signing;
use super::time::{iso_utc, local_at, TzInfo};
use super::unlock::{Attempt, UnlockSecrets, UnlockState};
use super::usage::{counted_delta, UsageBook};

pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RESPONSE_CAP: usize = 64 * 1024;
const WARN_AT_MIN: [u32; 2] = [5, 1];

// ---------------------------------------------------------------------------
// Ports to the outside world
// ---------------------------------------------------------------------------

pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub trait Transport {
    /// POST without redirects or proxies; Err on network failure.
    fn post(&mut self, url: &str, headers: &[(&str, String)], body: &[u8]) -> Result<HttpResponse, String>;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Session {
    /// The child's session is the active console session.
    pub active: bool,
}

pub trait Platform {
    /// Monotonic milliseconds (counts sleep).
    fn mono_ms(&self) -> u64;
    /// The PC's wall clock, UTC ms. Never used for durations.
    fn pc_utc_ms(&self) -> i64;
    /// Milliseconds of awake time (excludes sleep), for tamper telemetry.
    fn awake_ms(&self) -> u64;
    fn child_session(&mut self) -> Session;
    fn child_is_admin(&mut self) -> Option<bool>;
    /// Deliver a command to the lock UI (the platform starts the UI if needed).
    fn to_ui(&mut self, msg: ToUi);
    fn from_ui(&mut self) -> Vec<FromUi>;
    /// Apply site/app/internet controls; `active` = child session present.
    fn enforce(&mut self, e: &Enforcement, active: bool);
    /// Tamper or health events noticed by the platform.
    fn take_events(&mut self) -> Vec<AgentEvent>;
    /// Protected storage (DPAPI on Windows).
    fn load(&mut self, name: &str) -> Option<Vec<u8>>;
    fn save(&mut self, name: &str, data: &[u8]);
    fn log(&mut self, msg: &str);
}

// ---------------------------------------------------------------------------
// Persisted state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Saved {
    pub policy: Policy,
    pub state: ChildState,
    pub tz: TzInfo,
    pub clock: ServerClock,
    pub enforcement: Enforcement,
    pub message: Option<String>,
    pub usage: UsageBook,
    pub unlock: UnlockState,
    pub events: Vec<AgentEvent>,
    /// Local date of the last successful sync and this device's seconds then.
    pub sync_date: String,
    pub my_sec_at_sync: u64,
    pub ever_synced: bool,
}

pub const STORE_STATE: &str = "state";
pub const STORE_SECRETS: &str = "secrets";
pub const STORE_KEY: &str = "key";

pub struct AgentConfig {
    pub server_url: String,
}

// ---------------------------------------------------------------------------
// Agent
// ---------------------------------------------------------------------------

pub struct Agent<P: Platform, T: Transport> {
    pub cfg: AgentConfig,
    pub p: P,
    pub t: T,
    pub saved: Saved,
    pub secrets: UnlockSecrets,
    key: Option<Vec<u8>>,
    instance_id: String,
    awake_at_start: u64,
    start_mono: u64,
    last_mono: u64,
    next_poll_mono: u64,
    last_ok_mono: Option<u64>,
    failed_attempts: u32,
    key_rejected: bool,
    last_save_mono: u64,
    dirty: bool,
    // UI bookkeeping
    shown: Option<LockView>,
    warned: Vec<u32>,
    pub last_decision: Option<Decision>,
    pub locked_now: bool,
}

pub fn random_id() -> String {
    signing::random_bytes(8).iter().map(|b| format!("{b:02x}")).collect()
}

impl<P: Platform, T: Transport> Agent<P, T> {
    pub fn new(cfg: AgentConfig, mut p: P, t: T) -> Self {
        let saved: Saved = p
            .load(STORE_STATE)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let secrets: UnlockSecrets = p
            .load(STORE_SECRETS)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let key = p.load(STORE_KEY).and_then(|b| signing::decode_key(&String::from_utf8_lossy(&b)));
        let mono = p.mono_ms();
        let awake = p.awake_ms();
        Agent {
            cfg,
            saved,
            secrets,
            key,
            instance_id: random_id(),
            awake_at_start: awake,
            start_mono: mono,
            last_mono: mono,
            next_poll_mono: mono,
            last_ok_mono: None,
            failed_attempts: 0,
            key_rejected: false,
            last_save_mono: mono,
            dirty: false,
            shown: None,
            warned: Vec::new(),
            last_decision: None,
            locked_now: false,
            p,
            t,
        }
    }

    /// Store a signing key obtained by pairing (base64url).
    pub fn set_key(&mut self, key_b64: &str) -> bool {
        match signing::decode_key(key_b64) {
            Some(k) => {
                self.p.save(STORE_KEY, key_b64.as_bytes());
                self.key = Some(k);
                self.next_poll_mono = self.p.mono_ms();
                true
            }
            None => false,
        }
    }

    pub fn paired(&self) -> bool {
        self.key.is_some()
    }

    pub fn server_ok(&self) -> bool {
        self.last_ok_mono.is_some() && self.failed_attempts == 0 && !self.key_rejected
    }

    fn now_utc(&self) -> i64 {
        self.saved.clock.now(self.p.pc_utc_ms())
    }

    /// The child's state for today: server state at the last sync, plus this
    /// device's usage since then, plus grants made on this PC.
    pub fn effective_state(&self, today: &str) -> ChildState {
        let mine = self.saved.usage.seconds(today);
        let mut st = self.saved.state.clone();
        if self.saved.sync_date == today {
            st.used_sec = self.saved.state.used_sec + mine.saturating_sub(self.saved.my_sec_at_sync);
        } else {
            st.used_sec = mine;
            st.extra_min = 0;
        }
        st.grant_until_ms = st.grant_until_ms.max(self.saved.unlock.grant_until_ms());
        st
    }

    pub fn tick(&mut self) {
        let mono = self.p.mono_ms();
        let dt = mono.saturating_sub(self.last_mono);
        self.last_mono = mono;
        let utc = self.now_utc();
        let local = local_at(utc, &self.saved.tz);
        let session = self.p.child_session();

        // 1. Count the interval that just passed, using the lock state it had.
        if session.active && !self.locked_now {
            self.saved.usage.add(&local.date, counted_delta(dt));
            self.dirty = true;
        }

        // 2. Codes typed on the wall.
        for msg in self.p.from_ui() {
            let (code, minutes) = match msg {
                FromUi::Code { code, minutes } => (code, minutes),
                FromUi::RetryNow => {
                    self.next_poll_mono = mono;
                    continue;
                }
            };
            let reply = match self.saved.unlock.try_code(&self.secrets, &code, utc, minutes) {
                Attempt::Granted { minutes, method } => {
                    self.p.log(&format!("unlock granted on the PC: {minutes} min via {method}"));
                    ToUi::CodeResult { ok: true, minutes: Some(minutes), error: None, lockout_sec: None }
                }
                Attempt::Wrong { lockout_sec } => ToUi::CodeResult {
                    ok: false,
                    minutes: None,
                    error: Some(if lockout_sec.is_some() { "lockout" } else { "wrong" }.into()),
                    lockout_sec,
                },
                Attempt::LockedOut { seconds } => ToUi::CodeResult {
                    ok: false,
                    minutes: None,
                    error: Some("lockout".into()),
                    lockout_sec: Some(seconds),
                },
                Attempt::NotConfigured => ToUi::CodeResult {
                    ok: false,
                    minutes: None,
                    error: Some("not_configured".into()),
                    lockout_sec: None,
                },
            };
            self.p.to_ui(reply);
            self.dirty = true;
            self.save_now();
        }

        // 3. Platform events (tamper etc.) go into the persisted queue.
        for ev in self.p.take_events() {
            self.saved.events.push(ev);
            self.dirty = true;
        }

        // 4. Talk to the server when due.
        if self.key.is_some() && mono >= self.next_poll_mono {
            self.poll(session, mono, &local.date);
        }

        // 5. Decide and apply.
        let utc = self.now_utc();
        let local = local_at(utc, &self.saved.tz);
        let silent_sec = (mono - self.last_ok_mono.unwrap_or(self.start_mono)) / 1000;
        let state = self.effective_state(&local.date);
        let mut d = decide(&self.saved.policy, &state, &local, utc, Some(silent_sec));
        let mut reason = d.reason.map(|r| r.code().to_string());
        if self.key.is_none() && !d.locked {
            // Not paired (key missing or damaged): fail closed, never fail open.
            d = Decision { locked: true, reason: None, minutes_left: None, opens_at: None };
            reason = Some("unpaired".into());
        }

        if session.active && d.locked {
            let view = LockView {
                reason: reason.clone().unwrap_or_default(),
                clock: local.hhmm.clone(),
                opens_at: d.opens_at.clone(),
                message: self.saved.message.clone(),
                code_enabled: self.secrets.configured(),
            };
            if self.shown.as_ref() != Some(&view) {
                self.p.to_ui(ToUi::Lock { view: view.clone() });
                self.shown = Some(view);
            }
            self.warned.clear();
        } else {
            if self.shown.take().is_some() {
                self.p.to_ui(ToUi::Unlock);
            }
            if session.active {
                if let Some(left) = d.minutes_left {
                    for w in WARN_AT_MIN {
                        if left <= w && !self.warned.contains(&w) {
                            self.warned.push(w);
                            self.p.to_ui(ToUi::Warn { minutes: left });
                            break;
                        }
                    }
                    if left > WARN_AT_MIN[0] {
                        self.warned.clear();
                    }
                }
            }
        }
        self.locked_now = session.active && d.locked;
        self.p.enforce(&self.saved.enforcement, session.active);
        self.last_decision = Some(d);

        if self.dirty && mono.saturating_sub(self.last_save_mono) >= 15_000 {
            self.save_now();
        }
    }

    /// Tell the server we are stopping on purpose (service stop or shutdown), so a
    /// restart is not reported as tampering. Best effort.
    pub fn goodbye(&mut self, reason: &str) {
        let Some(key) = self.key.clone() else { return };
        let body = serde_json::to_vec(&serde_json::json!({ "instance_id": self.instance_id, "reason": reason }))
            .expect("serializable");
        let _ = self.signed_post("/v1/goodbye", &body, &key);
    }

    pub fn save_now(&mut self) {
        if let Ok(b) = serde_json::to_vec(&self.saved) {
            self.p.save(STORE_STATE, &b);
        }
        self.last_save_mono = self.p.mono_ms();
        self.dirty = false;
    }

    fn signed_post(&mut self, path: &str, body: &[u8], key: &[u8]) -> Result<(HttpResponse, String), String> {
        let ts = self.now_utc();
        let nonce = signing::new_nonce();
        let canonical = signing::canonical("POST", path, ts, &nonce, body);
        let headers = [
            ("Content-Type", "application/json; charset=utf-8".to_string()),
            ("X-Timestamp", ts.to_string()),
            ("X-Nonce", nonce.clone()),
            ("X-Signature", signing::sign(key, canonical.as_bytes())),
        ];
        let url = format!("{}{}", self.cfg.server_url.trim_end_matches('/'), path);
        let resp = self.t.post(&url, &headers, body)?;
        if resp.body.len() > RESPONSE_CAP {
            return Err("response too large".into());
        }
        Ok((resp, nonce))
    }

    fn poll(&mut self, session: Session, mono: u64, today: &str) {
        let Some(key) = self.key.clone() else { return };
        let usage = self.saved.usage.report();
        let my_today = self.saved.usage.seconds(today);
        let req = HeartbeatReq {
            session_active: session.active,
            locked: self.locked_now,
            lock_reason: self.shown.as_ref().map(|v| v.reason.clone()),
            pc_time_utc: iso_utc(self.p.pc_utc_ms()),
            client_version: CLIENT_VERSION.into(),
            instance_id: self.instance_id.clone(),
            awake_ms: self.p.awake_ms(),
            awake_ms_at_start: self.awake_at_start,
            failed_attempts: self.failed_attempts,
            secrets_fp: self.secrets.fingerprint(),
            usage,
            grants: self.saved.unlock.pending.clone(),
            events: self.saved.events.clone(),
            child_admin: self.p.child_is_admin(),
        };
        let body = serde_json::to_vec(&req).expect("serializable");

        let mut result = self.signed_post("/v1/heartbeat", &body, &key);
        // One retry with the server's clock if our timestamp was refused.
        if let Ok((r, _)) = &result {
            if r.status == 401 && r.header("x-signature").is_none() {
                let detail = String::from_utf8_lossy(&r.body).to_string();
                if detail.contains("timestamp_") {
                    if let Some(st) = parse_server_time(r.header("x-server-time")) {
                        self.saved.clock.observe(st, self.p.pc_utc_ms());
                        result = self.signed_post("/v1/heartbeat", &body, &key);
                    }
                }
            }
        }

        match result {
            Ok((r, nonce)) => {
                let sig = r.header("x-signature").map(str::to_string);
                let signed = sig.as_deref().is_some_and(|s| signing::verify_response(&key, &nonce, &r.body, s));
                if r.status == 200 && signed {
                    match serde_json::from_slice::<HeartbeatResp>(&r.body) {
                        Ok(resp) => {
                            if let Some(st) = parse_server_time(r.header("x-server-time")) {
                                self.saved.clock.observe(st, self.p.pc_utc_ms());
                            }
                            self.apply_response(resp, today, my_today);
                            self.last_ok_mono = Some(mono);
                            if self.failed_attempts > 0 || self.key_rejected {
                                self.p.log("server reachable again");
                            }
                            self.failed_attempts = 0;
                            self.key_rejected = false;
                            return;
                        }
                        Err(e) => self.p.log(&format!("bad heartbeat response: {e}")),
                    }
                } else if r.status == 401 && String::from_utf8_lossy(&r.body).contains("invalid_signature") {
                    if !self.key_rejected {
                        self.p.log("server rejected this device's key (unpaired?)");
                    }
                    self.key_rejected = true;
                } else {
                    self.p.log(&format!("heartbeat failed: HTTP {} signed={signed}", r.status));
                }
            }
            Err(e) => {
                if self.failed_attempts == 0 {
                    self.p.log(&format!("server unreachable: {e}"));
                }
            }
        }
        self.failed_attempts += 1;
        let backoff = (5_000u64 << self.failed_attempts.min(3)).min(30_000);
        self.next_poll_mono = mono + backoff;
    }

    fn apply_response(&mut self, resp: HeartbeatResp, today: &str, my_today: u64) {
        let s = &mut self.saved;
        s.policy = resp.policy;
        s.state = resp.state;
        s.tz = resp.tz;
        s.enforcement = resp.enforcement;
        s.message = resp.message;
        s.unlock.ack(&resp.acked_grants);
        s.events.retain(|e| !resp.acked_events.contains(&e.id));
        s.sync_date = today.to_string();
        s.my_sec_at_sync = my_today;
        s.ever_synced = true;
        if let Some(sec) = resp.secrets {
            self.secrets = sec;
            if let Ok(b) = serde_json::to_vec(&self.secrets) {
                self.p.save(STORE_SECRETS, &b);
            }
            self.p.log("unlock secrets updated from server");
        }
        let next = if self.locked_now { 3 } else { resp.next_check_sec.clamp(3, 60) };
        self.next_poll_mono = self.p.mono_ms() + next as u64 * 1000;
        self.dirty = true;
    }
}

// ---------------------------------------------------------------------------
// Pairing (used by the installer)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum PairError {
    NoActiveCode,
    WrongCode { attempts_left: Option<u32> },
    Network(String),
    Server(u16),
}

/// Exchange a one-time pairing code for this device's signing key (base64url).
pub fn pair<T: Transport>(t: &mut T, server_url: &str, code: &str) -> Result<String, PairError> {
    let digits: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    let body = serde_json::to_vec(&PairReq { code: &digits }).expect("serializable");
    let url = format!("{}/v1/pair", server_url.trim_end_matches('/'));
    let r = t
        .post(&url, &[("Content-Type", "application/json; charset=utf-8".into())], &body)
        .map_err(PairError::Network)?;
    match r.status {
        200 => serde_json::from_slice::<PairResp>(&r.body)
            .map(|p| p.signing_key)
            .map_err(|_| PairError::Server(200)),
        404 => Err(PairError::NoActiveCode),
        401 => {
            let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
            Err(PairError::WrongCode { attempts_left: v["attempts_left"].as_u64().map(|n| n as u32) })
        }
        s => Err(PairError::Server(s)),
    }
}

/// Hosts content helper re-exported for platforms.
pub fn hosts_with(content: &str, e: &Enforcement, active: bool) -> String {
    let sites: &[String] = if active { &e.sites } else { &[] };
    blocklist::apply(content, sites)
}
