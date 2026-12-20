//! Ctrl-C during a guarded step reaches the step's whole process group.
//!
//! In a test binary of its own: it sends SIGINT to its own process, which
//! the guard must catch rather than die of.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use tantalum_build::guard::{GuardError, run_with_floor};

const GIB: u64 = 1 << 30;

fn alive(pid: i32) -> bool {
    rustix::process::test_kill_process(rustix::process::Pid::from_raw(pid).unwrap()).is_ok()
}

#[test]
fn ctrl_c_stops_the_step_and_its_children_and_not_this_process() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("grandchild");
    let me = rustix::process::getpid();
    let watcher = {
        let pidfile = pidfile.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !pidfile.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(100));
            rustix::process::kill_process(me, rustix::process::Signal::INT).unwrap();
        })
    };
    let mut sh = Command::new("/bin/sh");
    sh.arg("-c").arg(format!("/bin/sleep 60 & echo $! > '{}'; wait", pidfile.display()));
    let start = Instant::now();
    let err = run_with_floor(&mut sh, Path::new("/"), 20, Duration::from_millis(20), |_| Some(100 * GIB)).unwrap_err();
    watcher.join().unwrap();
    assert!(matches!(err, GuardError::Interrupted { .. }), "{err}");
    assert!(start.elapsed() < Duration::from_secs(20));
    let pid: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(pid), "the grandchild {pid} survived Ctrl-C");
}
