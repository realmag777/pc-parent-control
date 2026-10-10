//! blocker — parental-control / screen-time agent for Windows.
//!
//! Installed by the owner (a parent) on their child's PC to limit screen time
//! by a weekly schedule and by remote commands from the parent's own control
//! server. Not hidden: the lock wall is plainly visible and the child knows it
//! is there. This is the same category as Microsoft Family Safety / Qustodio.
//!
//! Subcommands:
//!   blocker                 run the agent (shows the real wall when locked)
//!   blocker --safe          run in safe/test mode (never draws the wall; logs)
//!   blocker --max-lock N    auto-release the wall after N seconds (test safety)
//!   blocker install         copy to install dir, write config, set autostart
//!   blocker uninstall PASS  remove autostart (requires the parent password)
//!   blocker status          print the local config summary

mod block;
mod client;
mod config;
mod lock;
mod schedule;
mod state;

use config::Config;
use state::{Decider, Directive};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Subcommands.
    if args.len() > 1 {
        match args[1].as_str() {
            "install" => return cmd_install(),
            "uninstall" => return cmd_uninstall(&args),
            "status" => return cmd_status(),
            "--safe" | "--max-lock" => {} // handled as flags below
            other => {
                eprintln!("unknown subcommand: {other}");
                return;
            }
        }
    }

    let safe = args.iter().any(|a| a == "--safe");
    let max_lock = parse_flag_u64(&args, "--max-lock").unwrap_or(if safe { 0 } else { 0 });

    run_agent(safe, max_lock);
}

fn parse_flag_u64(args: &[String], flag: &str) -> Option<u64> {
    let i = args.iter().position(|a| a == flag)?;
    args.get(i + 1)?.parse().ok()
}

fn run_agent(safe: bool, max_lock: u64) {
    let mut cfg = Config::load().unwrap_or_else(|| {
        println!("No config found — using setup defaults. Run `blocker install` first for real use.");
        Config::default_for_setup()
    });

    println!(
        "blocker agent starting — mode: {}, server: {}, device: {}, poll: {}s",
        if safe { "SAFE/TEST" } else { "REAL" },
        cfg.server_url,
        cfg.device_id,
        cfg.poll_interval_secs
    );
    println!("Panic combo: Ctrl+Alt+Shift+End  |  unlock file: C:\\BLOCKER_UNLOCK");

    let mut locker = lock::Locker::new(safe, max_lock);
    let mut last_directive = Directive::default();
    let mut local_unlock_until: Option<i64> = None;

    // Apply any site blocklist already in the local config at startup.
    block::apply_sites(&cfg.blocklist.sites, safe);

    loop {
        if locker.panic_requested() {
            println!("panic requested — exiting main loop.");
            break;
        }

        let cli = client::ServerClient::new(&cfg.server_url, &cfg.device_id, &cfg.device_token);
        match cli.fetch_directive() {
            Ok(d) => {
                // Apply any pushed config (new schedule / password / codes /
                // blocklist). Re-apply site blocking when it changed.
                let sites_changed = apply_config_push(&mut cfg, &d);
                if sites_changed {
                    block::apply_sites(&cfg.blocklist.sites, safe);
                }
                last_directive = d;
            }
            Err(e) => {
                // Offline: keep the last directive and fall back to schedule.
                // The emergency offline code still works locally.
                println!("[offline] {e} — using last directive + local schedule");
            }
        }

        let decider = Decider {
            directive: &last_directive,
            schedule: &cfg.schedule,
            local_unlock_until,
        };
        let locked = decider.should_be_locked();
        lock::logln(&format!(
            "poll: mode={} unlock_until={:?} -> decision: {}",
            last_directive.mode,
            last_directive.unlock_until,
            if locked { "LOCKED" } else { "unlocked" }
        ));

        if locked {
            locker.engage(&decider.wall_message());
        } else {
            locker.release();
            // Clear an expired local override.
            local_unlock_until = None;
        }

        // Enforce the app blocklist every poll (terminate matching processes).
        block::enforce_apps(&cfg.blocklist.apps, safe);

        cli.heartbeat(locker.is_engaged(), cfg.config_version);

        // Sleep in half-second slices so the panic check stays responsive.
        let mut ticks = cfg.poll_interval_secs.max(1) * 2;
        while ticks > 0 {
            if locker.panic_requested() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            ticks -= 1;
        }
    }
}

/// Returns true if the site blocklist changed (caller must re-apply hosts).
fn apply_config_push(cfg: &mut Config, d: &Directive) -> bool {
    let mut sites_changed = false;
    if d.config_version > cfg.config_version {
        if let Some(s) = &d.schedule {
            cfg.schedule = s.clone();
        }
        if let Some(b) = &d.blocklist {
            if b.sites != cfg.blocklist.sites {
                sites_changed = true;
            }
            cfg.blocklist = b.clone();
        }
        if let Some(h) = &d.password_hash {
            cfg.password_hash = h.clone();
        }
        if let Some(h) = &d.emergency_code_hash {
            cfg.emergency_code_hash = h.clone();
        }
        if let Some(p) = d.poll_interval_secs {
            cfg.poll_interval_secs = p.max(5);
        }
        cfg.config_version = d.config_version;
        if let Err(e) = cfg.save() {
            eprintln!("failed to save pushed config: {e}");
        } else {
            lock::logln(&format!(
                "applied server config push -> version {}",
                cfg.config_version
            ));
        }
    }
    sites_changed
}

fn cmd_install() {
    // v1: write a default config next to the exe and register user-level
    // autostart. Phase 2 adds a SYSTEM service for a standard-user child.
    let cfg = Config::load().unwrap_or_else(Config::default_for_setup);
    if let Err(e) = cfg.save() {
        eprintln!("could not write config: {e}");
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let exe_str = exe.to_string_lossy().to_string();
    // HKCU Run entry (child standard-user). For kill-resistance use the service
    // path described in DEPLOY.md.
    let _ = std::process::Command::new("reg")
        .args([
            "add",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "ParentalControlAgent",
            "/t",
            "REG_SZ",
            "/d",
            &exe_str,
            "/f",
        ])
        .status();
    println!("installed. config at {}", Config::path().display());
    println!("autostart registered for current user. Change password/token in the config and set the server URL.");
}

fn cmd_uninstall(args: &[String]) {
    let cfg = match Config::load() {
        Some(c) => c,
        None => {
            eprintln!("no config found");
            return;
        }
    };
    let pass = args.get(2).map(|s| s.as_str()).unwrap_or("");
    if !cfg.check_password(pass) {
        eprintln!("wrong parent password — uninstall refused.");
        return;
    }
    let _ = std::process::Command::new("reg")
        .args([
            "delete",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "ParentalControlAgent",
            "/f",
        ])
        .status();
    println!("autostart removed. You can now delete the executable and config.");
}

fn cmd_status() {
    match Config::load() {
        Some(c) => {
            println!("server_url       : {}", c.server_url);
            println!("device_id        : {}", c.device_id);
            println!("poll_interval    : {}s", c.poll_interval_secs);
            println!("config_version   : {}", c.config_version);
            println!("schedule allowed now: {}", c.schedule.allowed_now());
        }
        None => println!("no config found (run `blocker install`)"),
    }
}
