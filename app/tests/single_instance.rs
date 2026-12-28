//! Single-instance guard and the local SHOW pipe used by a second launch.
//!
//! Kept in its own test binary: the mutex and pipe name are per logon session,
//! so only one test in this process may own them.

#![cfg(windows)]

use network_tunnel::win::single;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn second_launch_show_message_reaches_the_running_instance() {
    // While this test's guard is alive a second acquire must fail, exactly as
    // a second launch of NetworkTunnel.exe would observe.
    let guard = single::acquire().expect("first instance acquires the mutex");
    assert!(
        single::acquire().is_none(),
        "second instance must be refused while the first holds the mutex"
    );

    let shown = Arc::new(AtomicBool::new(false));
    let (launch_tx, launch_rx) = std::sync::mpsc::channel();
    {
        let shown = shown.clone();
        single::spawn_listener(move |request| match request {
            single::Request::Show => shown.store(true, Ordering::SeqCst),
            single::Request::Launch(path) => launch_tx.send(path).unwrap(),
        });
    }

    // The listener thread may need a moment to create its first pipe instance.
    let mut delivered = false;
    for _ in 0..100 {
        if single::notify_existing(&single::Request::Show) {
            delivered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        delivered,
        "SHOW message should be delivered to the listener"
    );
    assert!(
        wait_until(Duration::from_secs(2), || shown.load(Ordering::SeqCst)),
        "listener callback should run for the SHOW message"
    );

    // The same listener accepts a Unicode launch path with spaces.
    let path = r"C:\Test Apps\ブラウザ\brave.exe";
    let request = single::Request::Launch(path.to_owned());
    let mut again = false;
    for _ in 0..100 {
        if single::notify_existing(&request) {
            again = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(again, "a later LAUNCH message should be delivered too");
    assert_eq!(
        launch_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        path
    );

    drop(guard);
    // Once the guard is released the mutex can be acquired again.
    let second = single::acquire().expect("mutex released after guard drop");
    drop(second);
}
