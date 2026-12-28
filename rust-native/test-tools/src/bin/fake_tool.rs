//! Fake tunnel tool used by integration tests (documented in section 22.2 of
//! the rewrite specification). Modes, combinable:
//!   --listen <port>     listen on 127.0.0.1:<port> and accept connections
//!   --exit-immediately  exit at once with code 3 after printing an error
//!   --exit-after <ms>   exit after the given delay
//!   --spawn-child       also spawn a copy of self with --sleep <ms>
//!   --sleep <ms>        just sleep (used for the child copy)
//!   --noisy             write several MB to stdout and stderr
//!   --ignore-close      ignore a graceful close request is meaningless for a
//!                       console tool; kept for symmetry with the spec list
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| -> Option<String> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let millis = |flag: &str| -> Option<u64> { value(flag).and_then(|v| v.parse().ok()) };
    if args.iter().any(|a| a == "--noisy") {
        let line_out = "o".repeat(1000);
        let line_err = "e".repeat(1000);
        for _ in 0..1500 {
            let _ = writeln!(std::io::stdout(), "{line_out}");
            let _ = writeln!(std::io::stderr(), "{line_err}");
        }
        let _ = std::io::stdout().flush();
    }
    if args.iter().any(|a| a == "--exit-immediately") {
        eprintln!("fake-tool: simulated immediate failure (missing driver)");
        std::process::exit(3);
    }
    if args.iter().any(|a| a == "--spawn-child") {
        let exe = std::env::current_exe().expect("current_exe");
        let child = std::process::Command::new(exe)
            .arg("--sleep")
            .arg("60000")
            .spawn();
        match child {
            Ok(c) => {
                println!("fake-tool: child {}", c.id());
                let _ = std::io::stdout().flush();
                // Deliberately do not wait for the child: it must be cleaned
                // up by the Job Object when the parent is terminated.
                std::mem::forget(c);
            }
            Err(e) => eprintln!("fake-tool: cannot spawn child: {e}"),
        }
    }
    if let Some(port) = value("--listen").and_then(|p| p.parse::<u16>().ok()) {
        let listener = match TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("fake-tool: cannot listen on 127.0.0.1:{port}: {e}");
                std::process::exit(4);
            }
        };
        // Port 0 asks the OS for a free port; report the one actually chosen so
        // parallel tests never race on a pre-reserved port.
        println!(
            "fake-tool: listening on 127.0.0.1:{}",
            listener.local_addr().map(|a| a.port()).unwrap_or(port)
        );
        let exit_at = millis("--exit-after").map(|ms| Instant::now() + Duration::from_millis(ms));
        loop {
            if let Some(t) = exit_at {
                if Instant::now() >= t {
                    eprintln!("fake-tool: exiting after readiness");
                    std::process::exit(5);
                }
                listener.set_nonblocking(true).ok();
                if let Ok((mut s, _)) = listener.accept() {
                    let mut buf = [0u8; 64];
                    let _ = s.read(&mut buf);
                    let _ = s.write_all(b"OK");
                }
                std::thread::sleep(Duration::from_millis(20));
            } else if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 64];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"OK");
            }
        }
    }
    if let Some(ms) = millis("--exit-after") {
        std::thread::sleep(Duration::from_millis(ms));
        eprintln!("fake-tool: exiting after {ms} ms");
        std::process::exit(5);
    }
    if let Some(ms) = millis("--sleep") {
        std::thread::sleep(Duration::from_millis(ms));
    }
    if value("--listen").is_none() && !args.iter().any(|a| a == "--sleep") {
        eprintln!("fake-tool: nothing to do");
        std::process::exit(2);
    }
}
