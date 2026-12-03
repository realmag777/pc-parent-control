//! pc-parent-control — PC Parent Control, parental screen-time control agent.
//!
//!   pc-parent-control [setup]                     setup wizard (asks for administrator rights)
//!   pc-parent-control install --server URL --code CODE [--child-sid SID | --create-child NAME | (everyone)]
//!                   [--no-taskmgr] [--no-shortcuts] [--no-safemode] [--no-start]
//!                   (child password from env PCPC_CHILD_PASSWORD)
//!   pc-parent-control repair [--code CODE] | uninstall | verify | guardian
//!   pc-parent-control service                     (started by the Service Control Manager)
//!   pc-parent-control ui --pipe NAME              (started by the service in the child's session)
//!   pc-parent-control ui --demo REASON [--opens HH:MM] [--message TEXT] [--status TEXT]
//!              [--warn MIN] [--no-code] [--exit-after SEC]   (visual check only)
//!   pc-parent-control selftest [DIR]              (Windows building blocks, no side effects)
//!   pc-parent-control sim --server URL --data DIR [--control ADDR] [--pair CODE] [--session]
//!   pc-parent-control version

use std::path::PathBuf;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

#[cfg(windows)]
fn need_admin(cmd: &str, args: &[String]) -> Option<i32> {
    use pcpc::platform::windows as w;
    // Test stands (Wine) only: skip our pre-check. Windows itself still refuses
    // every admin-only operation to a non-admin, so this grants nothing.
    if w::is_elevated() || std::env::var("PCPC_ASSUME_ADMIN").as_deref() == Ok("1") {
        return None;
    }
    if cmd.is_empty() || cmd == "setup" {
        // Double-click: ask UAC and run the wizard elevated.
        return Some(w::relaunch_elevated(&["setup".to_string()]).unwrap_or(1));
    }
    eprintln!("'{cmd}' needs administrator rights (run from an elevated prompt)");
    let _ = args;
    Some(5)
}

#[cfg(windows)]
fn windows_command(cmd: &str, args: &[String]) -> Option<i32> {
    use pcpc::platform::windows::install::{self, Child, InstallRequest, Protections};
    use pcpc::platform::windows::{selftest, service, setup, ui};
    let flag = |n: &str| args.iter().any(|a| a == n);
    let print_step = |name: &str, ok: bool| println!("{} {name}", if ok { "ok  " } else { "FAIL" });
    if matches!(cmd, "" | "setup" | "install" | "uninstall" | "repair") {
        if let Some(code) = need_admin(cmd, args) {
            return Some(code);
        }
    }
    Some(match cmd {
        "" | "setup" => {
            pcpc::platform::windows::hide_own_console();
            setup::run(arg(args, "--page").as_deref())
        }
        "install" => {
            let Some(server) = arg(args, "--server") else {
                eprintln!("install: --server URL is required");
                return Some(2);
            };
            let child = if let Some(sid) = arg(args, "--child-sid") {
                Child::Existing(sid)
            } else if let Some(name) = arg(args, "--create-child") {
                Child::Create { name, password: std::env::var("PCPC_CHILD_PASSWORD").unwrap_or_default() }
            } else {
                Child::Everyone
            };
            let req = InstallRequest {
                server_url: install::normalize_url(&server),
                pairing_code: arg(args, "--code"),
                child,
                protections: Protections {
                    task_manager: !flag("--no-taskmgr"),
                    shortcuts: !flag("--no-shortcuts"),
                    safe_mode: !flag("--no-safemode"),
                },
                start: !flag("--no-start"),
            };
            match install::install(&req, &mut |n, ok| print_step(n, ok)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("install failed: {e}");
                    1
                }
            }
        }
        "repair" => {
            let Some(cfg) = pcpc::platform::windows::LocalConfig::load() else {
                eprintln!("not installed (no settings)");
                return Some(1);
            };
            let req = InstallRequest {
                server_url: cfg.server_url.clone(),
                pairing_code: arg(args, "--code"),
                child: cfg.child_sid.clone().map(Child::Existing).unwrap_or(Child::Everyone),
                protections: cfg.protections.clone(),
                start: true,
            };
            match install::install(&req, &mut |n, ok| print_step(n, ok)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("repair failed: {e}");
                    1
                }
            }
        }
        "uninstall" => {
            install::uninstall(&mut |n, ok| print_step(n, ok));
            0
        }
        "verify" => {
            let all = install::verify();
            for (n, ok) in &all {
                print_step(n, *ok);
            }
            if all.iter().all(|c| c.1) { 0 } else { 1 }
        }
        "guardian" => install::guardian(),
        "service" if flag("--console") => service::run_console(arg(args, "--seconds").and_then(|v| v.parse().ok())),
        "service" => service::run_dispatcher(),
        "selftest" => selftest::run(args.get(2).cloned()),
        "ui" => {
            let demo = arg(args, "--demo").map(|reason| pcpc::core::ipc::LockView {
                reason,
                clock: arg(args, "--clock").unwrap_or_else(|| "18:42".into()),
                opens_at: arg(args, "--opens"),
                message: arg(args, "--message"),
                code_enabled: !args.iter().any(|a| a == "--no-code"),
            });
            ui::run(ui::UiArgs {
                pipe: arg(args, "--pipe"),
                demo,
                demo_status: arg(args, "--status"),
                demo_warn: arg(args, "--warn").and_then(|v| v.parse().ok()),
                exit_after: arg(args, "--exit-after").and_then(|v| v.parse().ok()),
            })
        }
        _ => return None,
    })
}

#[cfg(not(windows))]
fn windows_command(_cmd: &str, _args: &[String]) -> Option<i32> {
    None
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("");
    if let Some(code) = windows_command(cmd, &args) {
        std::process::exit(code);
    }
    let code = match cmd {
        "version" | "--version" => {
            println!("pc-parent-control {}", pcpc::core::agent::CLIENT_VERSION);
            0
        }
        "sim" => {
            let Some(server) = arg(&args, "--server") else {
                eprintln!("sim: --server URL is required");
                std::process::exit(2);
            };
            pcpc::platform::sim::run(pcpc::platform::sim::SimArgs {
                server,
                data: PathBuf::from(arg(&args, "--data").unwrap_or_else(|| "./sim-data".into())),
                control: arg(&args, "--control").unwrap_or_else(|| "127.0.0.1:7070".into()),
                pair_code: arg(&args, "--pair"),
                session_active: args.iter().any(|a| a == "--session"),
            })
        }
        _ => {
            eprintln!("usage: pc-parent-control <service|ui|selftest|sim|version> ...");
            2
        }
    };
    std::process::exit(code);
}
