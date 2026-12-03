//! blocker — parental screen-time control agent.
//!
//! Subcommands (Windows-only ones arrive with the Windows platform layer):
//!   blocker sim --server URL --data DIR [--control ADDR] [--pair CODE] [--session]
//!   blocker version

use std::path::PathBuf;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("");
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
            eprintln!("usage: blocker <sim|version> ...");
            2
        }
    };
    std::process::exit(code);
}
