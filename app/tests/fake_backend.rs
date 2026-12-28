//! Real-process tests against `fake-tool.exe` (test-tools crate). These cover
//! the Windows process wrapper: redirected stdout/stderr without pipe
//! deadlocks, the Job Object killing the whole process tree, and exit codes.
//!
//! Build the helper once before running: `cargo build -p test-tools --bins`
//! (or run `cargo xtask test`).

#![cfg(windows)]

use network_tunnel::platform::ProcessHandle;
use network_tunnel::win::process::{is_alive_pid, spawn_tool};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn fake_tool() -> String {
    if let Some(p) = std::env::var_os("NT_FAKE_TOOL") {
        return p.to_string_lossy().into_owned();
    }
    let exe = std::env::current_exe().expect("current test exe");
    // Test binaries may live under target/<profile>/deps, target/<profile>/ or
    // target/<profile>/build/<pkg>/<hash>/out; check nearby and workspace
    // ancestors for the built helper.
    for ancestor in exe.ancestors().skip(1).take(10) {
        for candidate in [
            ancestor.join("fake-tool.exe"),
            ancestor.join("deps").join("fake-tool.exe"),
            ancestor.join("target").join("debug").join("fake-tool.exe"),
        ] {
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    panic!(
        "fake-tool.exe was not found. Run `cargo build -p test-tools --bins` and set NT_FAKE_TOOL to target/debug/fake-tool.exe (or use `cargo xtask test`)."
    );
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Spawns the tool on an OS-chosen port and returns `(handle, log, port)` so
/// parallel tests never race on a port that was reserved and released.
fn spawn_listener(
    extra: &[&str],
    log_dir: &tempfile::TempDir,
) -> (Box<dyn ProcessHandle>, std::path::PathBuf, u16) {
    let log = log_dir.path().join("tool.log");
    let mut args = vec![arg("--listen"), arg("0")];
    args.extend(extra.iter().map(|a| arg(a)));
    let handle =
        spawn_tool(&fake_tool(), &args, &log, log_dir.path()).expect("spawn listening tool");
    let port = {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(text) = std::fs::read_to_string(&log) {
                if let Some(port) = text
                    .lines()
                    .find_map(|l| l.strip_prefix("fake-tool: listening on 127.0.0.1:"))
                    .and_then(|p| p.trim().parse::<u16>().ok())
                {
                    break port;
                }
            }
            assert!(Instant::now() < deadline, "tool never reported its port");
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    (handle, log, port)
}

fn arg(s: &str) -> String {
    s.to_string()
}

#[test]
fn exit_immediately_is_observed_and_output_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("tools").join("tool.log");
    let h = spawn_tool(&fake_tool(), &[arg("--exit-immediately")], &log, dir.path())
        .expect("spawn fake tool");
    assert!(
        wait_until(Duration::from_secs(5), || !h.is_alive()),
        "tool should exit"
    );
    let text = std::fs::read_to_string(&log).expect("log exists");
    assert!(
        text.contains("simulated immediate failure"),
        "stderr redirected to log, got: {text:?}"
    );
}

#[test]
fn listening_tool_accepts_connections_and_reports_ok() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, _log, port) = spawn_listener(&[], &dir);
    let mut stream = None;
    assert!(
        wait_until(Duration::from_secs(5), || {
            if let Ok(s) = TcpStream::connect_timeout(
                &format!("127.0.0.1:{port}").parse().unwrap(),
                Duration::from_millis(200),
            ) {
                stream = Some(s);
                true
            } else {
                false
            }
        }),
        "listener should open"
    );
    let mut s = stream.unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    s.write_all(b"ping").unwrap();
    let mut buf = [0u8; 2];
    s.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"OK");
    assert!(h.is_alive());
    h.kill();
    assert!(wait_until(Duration::from_secs(5), || !h.is_alive()));
    assert!(
        TcpStream::connect_timeout(
            &format!("127.0.0.1:{port}").parse().unwrap(),
            Duration::from_millis(200)
        )
        .is_err(),
        "port must be closed after kill"
    );
}

#[test]
fn job_object_kills_spawned_children_too() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, log, _port) = spawn_listener(&["--spawn-child", "--sleep", "60000"], &dir);
    let mut child_pid = None;
    assert!(
        wait_until(Duration::from_secs(5), || {
            if let Ok(text) = std::fs::read_to_string(&log) {
                if let Some(line) = text.lines().find(|l| l.starts_with("fake-tool: child ")) {
                    child_pid = line
                        .trim()
                        .rsplit(' ')
                        .next()
                        .and_then(|v| v.parse::<u32>().ok());
                }
            }
            child_pid.is_some()
        }),
        "child pid should be logged"
    );
    let child = child_pid.unwrap();
    assert_ne!(child, std::process::id());
    assert!(is_alive_pid(child), "child should be running before kill");
    h.kill();
    assert!(wait_until(Duration::from_secs(5), || !h.is_alive()));
    assert!(
        wait_until(Duration::from_secs(5), || !is_alive_pid(child)),
        "child {child} must die with the tool's Job Object"
    );
}

#[test]
fn several_megabytes_of_stdout_and_stderr_do_not_block_the_tool() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("tool.log");
    // --noisy writes ~1.5 MB to stdout and ~1.5 MB to stderr, then --sleep
    // finishes 400 ms later and the process exits by itself.
    let h = spawn_tool(
        &fake_tool(),
        &[arg("--noisy"), arg("--sleep"), arg("400")],
        &log,
        dir.path(),
    )
    .expect("spawn noisy tool");
    assert!(
        wait_until(Duration::from_secs(15), || !h.is_alive()),
        "noisy tool must finish; a full pipe would deadlock it"
    );
    let len = std::fs::metadata(&log).unwrap().len();
    assert!(
        len > 2_500_000,
        "both streams should be fully redirected to the log, got {len} bytes"
    );
}

#[test]
fn exit_after_delay_is_reflected_in_is_alive() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("tool.log");
    let start = Instant::now();
    let h = spawn_tool(
        &fake_tool(),
        &[arg("--exit-after"), arg("300")],
        &log,
        dir.path(),
    )
    .expect("spawn delayed tool");
    assert!(h.is_alive());
    assert!(wait_until(Duration::from_secs(5), || !h.is_alive()));
    assert!(start.elapsed() >= Duration::from_millis(250));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("exiting after 300 ms"), "{text:?}");
}

#[test]
fn missing_program_is_a_clean_error_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let err = spawn_tool(
        r"C:\definitely-not-here\nope.exe",
        &[],
        &dir.path().join("tool.log"),
        dir.path(),
    )
    .err()
    .expect("missing program must fail");
    assert!(!err.is_empty());
}
