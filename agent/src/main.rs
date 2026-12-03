//! blocker — parental screen-time control agent.
//!
//!   blocker service                     (started by the Service Control Manager)
//!   blocker ui --pipe NAME              (started by the service in the child's session)
//!   blocker ui --demo REASON [--opens HH:MM] [--message TEXT] [--status TEXT]
//!              [--warn MIN] [--no-code] [--exit-after SEC]   (visual check only)
//!   blocker selftest [DIR]              (Windows building blocks, no side effects)
//!   blocker sim --server URL --data DIR [--control ADDR] [--pair CODE] [--session]
//!   blocker version

use std::path::PathBuf;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

#[cfg(windows)]
fn windows_command(cmd: &str, args: &[String]) -> Option<i32> {
    use blocker::platform::windows::{selftest, service, ui};
    Some(match cmd {
        "service" => service::run_dispatcher(),
        "selftest" => selftest::run(args.get(2).cloned()),
        "ui" => {
            let demo = arg(args, "--demo").map(|reason| blocker::core::ipc::LockView {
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
            println!("blocker {}", blocker::core::agent::CLIENT_VERSION);
            0
        }
        "sim" => {
            let Some(server) = arg(&args, "--server") else {
                eprintln!("sim: --server URL is required");
                std::process::exit(2);
            };
            blocker::platform::sim::run(blocker::platform::sim::SimArgs {
                server,
                data: PathBuf::from(arg(&args, "--data").unwrap_or_else(|| "./sim-data".into())),
                control: arg(&args, "--control").unwrap_or_else(|| "127.0.0.1:7070".into()),
                pair_code: arg(&args, "--pair"),
                session_active: args.iter().any(|a| a == "--session"),
            })
        }
        _ => {
            eprintln!("usage: blocker <service|ui|selftest|sim|version> ...");
            2
        }
    };
    std::process::exit(code);
}
