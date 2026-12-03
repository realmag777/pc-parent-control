//! `pc-parent-control selftest [DIR]` — exercises the Windows-only building blocks that can
//! run without a real session or service (used under Wine in Docker, and on CI).
//! Prints one line per check and exits non-zero on any failure.

use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::time::Duration;

use super::dpapi::{self, SecretStore};
use super::pipe::{PipeClient, PipeServer};
use super::util::SecDesc;
use crate::core::blocklist;
use crate::core::ipc::{encode, FromUi, ToUi};

const SDDLS: [&str; 5] = [
    dpapi::SECRET_SDDL,
    "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)",
    "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x121410;;;AU)(A;;0x121410;;;OW)",
    "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x120800;;;AU)(A;;0x120800;;;OW)",
    "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;0x1301bf;;;BA)(A;OICI;0x1200a9;;;AU)",
];

pub fn run(dir: Option<String>) -> i32 {
    let dir = std::path::PathBuf::from(dir.unwrap_or_else(|| std::env::temp_dir().join("pcpc-selftest").to_string_lossy().into()));
    let _ = std::fs::create_dir_all(&dir);
    let mut fails = 0;
    let mut check = |name: &str, r: Result<String, String>| match r {
        Ok(info) => println!("ok   {name} {info}"),
        Err(e) => {
            fails += 1;
            println!("FAIL {name}: {e}");
        }
    };

    check("sddl", SDDLS.iter().try_for_each(|s| SecDesc::from_sddl(s).map(|_| ()).map_err(|e| format!("{s}: {e}"))).map(|_| String::new()));

    check("dpapi roundtrip", (|| {
        let enc = dpapi::protect(b"secret-key", "PCParentControl-key-v1").map_err(|e| format!("protect {e}"))?;
        let dec = dpapi::unprotect(&enc, "PCParentControl-key-v1").map_err(|e| format!("unprotect {e}"))?;
        if dec != b"secret-key" {
            return Err("mismatch".into());
        }
        if dpapi::unprotect(&enc, "wrong-entropy").is_ok() {
            return Err("wrong entropy accepted".into());
        }
        Ok(format!("{} bytes", enc.len()))
    })());

    check("secret store", (|| {
        let st = SecretStore { dir: dir.clone() };
        st.save("unit", b"{\"a\":1}")?;
        st.save("unit", b"{\"a\":2}")?; // replace in place
        let back = st.load("unit").ok_or("load failed")?;
        if back != b"{\"a\":2}" {
            return Err("mismatch".into());
        }
        let raw = std::fs::read(st.path("unit")).map_err(|e| e.to_string())?;
        if raw.windows(5).any(|w| w == b"\"a\":2") {
            return Err("plaintext on disk".into());
        }
        Ok(String::new())
    })());

    check("pipe roundtrip with pid check", (|| {
        let server = PipeServer::create()?;
        server.expected_pid.store(std::process::id(), Ordering::SeqCst);
        let (tx, rx) = channel();
        let client = PipeClient::connect(&server.name, false, move |l| {
            let _ = tx.send(l);
        })?;
        for _ in 0..50 {
            if server.is_connected() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !server.is_connected() {
            return Err("server never saw the client".into());
        }
        if !server.send(&encode(&ToUi::Unlock)) {
            return Err("server send failed".into());
        }
        let got = rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "client got nothing")?;
        if serde_json::from_slice::<ToUi>(&got).map_err(|e| e.to_string())? != ToUi::Unlock {
            return Err("wrong message".into());
        }
        client.send(&encode(&FromUi::RetryNow));
        let mut back = Vec::new();
        for _ in 0..50 {
            back = server.drain();
            if !back.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let m: FromUi = serde_json::from_slice(back.first().ok_or("server got nothing")?).map_err(|e| e.to_string())?;
        if m != FromUi::RetryNow {
            return Err("wrong reply".into());
        }
        // A second server with the same name must be impossible (FIRST_PIPE_INSTANCE).
        server.stop();
        Ok(server.name.clone())
    })());

    check("hosts block on a copy", (|| {
        let p = dir.join("hosts");
        std::fs::write(&p, "127.0.0.1 localhost\r\n").map_err(|e| e.to_string())?;
        let cur = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
        let next = blocklist::apply(&cur, &["youtube.com".into()]);
        std::fs::write(&p, &next).map_err(|e| e.to_string())?;
        if !std::fs::read_to_string(&p).map_err(|e| e.to_string())?.contains("0.0.0.0 youtube.com") {
            return Err("block missing".into());
        }
        Ok(String::new())
    })());

    check("clock", {
        let a = super::service::pc_utc_ms();
        if a > 1_700_000_000_000 { Ok(crate::core::time::iso_utc(a)) } else { Err(format!("odd time {a}")) }
    });

    check("ui language", Ok(format!("{:?}", super::strings::detect())));

    // Session APIs, one by one (printed before each call to locate hangs).
    if std::env::args().any(|a| a == "--sessions") {
        use super::session;
        println!("..   active_session");
        let sid = session::active_session();
        check("active_session", Ok(format!("{sid:?}")));
        if let Some(s) = sid {
            println!("..   session_user_sid");
            check("session_user_sid", Ok(format!("{:?}", session::session_user_sid(s))));
            println!("..   processes_in_session");
            check("processes_in_session", Ok(format!("{} processes", session::processes_in_session(s).len())));
        }
        println!("..   current user + admin check");
        let me = super::install::current_user_sid();
        check("current_user_sid", Ok(format!("{me:?}")));
        if let Some(me) = me {
            check("is_local_admin(me)", Ok(format!("{:?}", session::is_local_admin(&me))));
        }
        println!("..   accounts");
        check("accounts", Ok(format!("{:?}", super::install::accounts().iter().map(|a| (&a.name, a.admin)).collect::<Vec<_>>())));
    }

    // Firewall rule for a given account (real Windows only; CI): create, find, remove.
    let args: Vec<String> = std::env::args().collect();
    if let Some(sid) = args.iter().position(|a| a == "--firewall").and_then(|i| args.get(i + 1)) {
        use super::enforce::{firewall_block, FIREWALL_RULE};
        let exists = || {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &format!("if (Get-NetFirewallRule -DisplayName '{FIREWALL_RULE}' -ErrorAction SilentlyContinue) {{ exit 0 }} else {{ exit 3 }}")])
                .creation_flags(0x0800_0000)
                .status()
                .map(|s| s.code() == Some(0))
                .unwrap_or(false)
        };
        check("firewall rule created", firewall_block(sid, true).and_then(|_| if exists() { Ok(String::new()) } else { Err("not found".into()) }));
        check("firewall rule removed", firewall_block(sid, false).and_then(|_| if exists() { Err("still there".into()) } else { Ok(String::new()) }));
    }

    println!("{}", if fails == 0 { "SELFTEST PASSED" } else { "SELFTEST FAILED" });
    let _ = std::fs::remove_dir_all(&dir);
    if fails == 0 { 0 } else { 1 }
}
