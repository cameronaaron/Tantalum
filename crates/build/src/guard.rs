//! A free-space floor for `fetch` and `compile`.
//!
//! The step runs in its own process group and the whole group is stopped if
//! free space drops below the floor, so compilers under `autoninja` don't
//! keep writing. Ctrl-C is passed on to the group too. Both steps resume
//! where they stopped.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use thiserror::Error;

/// Default floor: stop a step once less than this is left.
pub const DEFAULT_FLOOR_GIB: u64 = 20;

const GIB: u64 = 1 << 30;

#[derive(Debug, Error)]
pub enum GuardError {
    #[error("{program}: {source}")]
    Spawn { program: String, source: std::io::Error },
    #[error("{program} exited with {status}")]
    Failed { program: String, status: ExitStatus },
    #[error(
        "stopped {program}: {free_gib} GiB free at {where_}, below the {floor_gib} GiB floor; free space and run the step again to continue"
    )]
    BelowFloor { program: String, free_gib: u64, floor_gib: u64, where_: String },
    #[error("free space at {0} cannot be read")]
    Unreadable(String),
    #[error("stopped {program}: interrupted")]
    Interrupted { program: String },
    #[error("cannot catch Ctrl-C to pass it on to {program}: {source}")]
    Signals { program: String, source: std::io::Error },
}

/// Set by a termination signal that arrives during a step.
struct Signals {
    /// True outside a step, so a signal then has its default effect.
    outside: Arc<AtomicBool>,
    interrupted: Arc<AtomicBool>,
}

const SIGNALS: [i32; 3] = [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP];

/// Installed once per process, never removed: signal-hook cannot give a
/// signal its default action back once an action is unregistered.
fn signals() -> std::io::Result<&'static Signals> {
    static CELL: OnceLock<Signals> = OnceLock::new();
    if let Some(s) = CELL.get() {
        return Ok(s);
    }
    let s = Signals { outside: Arc::new(AtomicBool::new(true)), interrupted: Arc::new(AtomicBool::new(false)) };
    for sig in SIGNALS {
        // The default action must be registered first, as signal-hook's
        // double Ctrl-C example shows: it runs only while outside a step.
        signal_hook::flag::register_conditional_default(sig, Arc::clone(&s.outside))?;
        signal_hook::flag::register(sig, Arc::clone(&s.interrupted))?;
    }
    Ok(CELL.get_or_init(|| s))
}

/// Marks a step as running for as long as it lives.
struct Running(&'static Signals);

impl Running {
    fn start(s: &'static Signals) -> Self {
        s.interrupted.store(false, Ordering::SeqCst);
        s.outside.store(false, Ordering::SeqCst);
        Self(s)
    }

    fn interrupted(&self) -> bool {
        self.0.interrupted.load(Ordering::SeqCst)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.outside.store(true, Ordering::SeqCst);
    }
}

/// Runs `cmd` in a process group of its own, checking free space at `watch`
/// every `poll`. Stops the whole group (and fails) if free space drops below
/// `floor_gib` or a termination signal arrives; refuses to start it if free
/// space is already below.
///
/// # Errors
/// [`GuardError`].
pub fn run_with_floor(
    cmd: &mut Command,
    watch: &Path,
    floor_gib: u64,
    poll: Duration,
    free_bytes: impl Fn(&Path) -> Option<u64>,
) -> Result<(), GuardError> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let below = |free: u64| GuardError::BelowFloor {
        program: program.clone(),
        free_gib: free / GIB,
        floor_gib,
        where_: watch.display().to_string(),
    };
    let check = || -> Result<(), GuardError> {
        let free = free_bytes(watch).ok_or_else(|| GuardError::Unreadable(watch.display().to_string()))?;
        if free < floor_gib.saturating_mul(GIB) { Err(below(free)) } else { Ok(()) }
    };
    check()?;
    let signals = signals().map_err(|source| GuardError::Signals { program: program.clone(), source })?;
    let running = Running::start(signals);
    let mut child =
        cmd.process_group(0).spawn().map_err(|source| GuardError::Spawn { program: program.clone(), source })?;
    let tick = poll.min(Duration::from_millis(100));
    let mut next_check = Instant::now() + poll;
    loop {
        if let Some(status) =
            child.try_wait().map_err(|source| GuardError::Spawn { program: program.clone(), source })?
        {
            // Members the leader left behind are not the step's result, but
            // they must not keep running either.
            signal_group(&child, rustix::process::Signal::KILL);
            return if status.success() { Ok(()) } else { Err(GuardError::Failed { program, status }) };
        }
        if running.interrupted() {
            stop(&mut child);
            return Err(GuardError::Interrupted { program });
        }
        if Instant::now() >= next_check {
            if let Err(e) = check() {
                stop(&mut child);
                return Err(e);
            }
            next_check = Instant::now() + poll;
        }
        std::thread::sleep(tick);
    }
}

/// Signals every process in `child`'s group. The group outlives its leader
/// while any member is left, so this reaches a leader's orphans too.
fn signal_group(child: &Child, sig: rustix::process::Signal) {
    let Some(pgid) = i32::try_from(child.id()).ok().and_then(rustix::process::Pid::from_raw) else {
        return;
    };
    // ESRCH: the group is already gone.
    let _ = rustix::process::kill_process_group(pgid, sig);
}

/// SIGTERM to the group, up to ten seconds for the leader to exit, then
/// SIGKILL to whatever of the group is left, and the leader reaped.
fn stop(child: &mut Child) {
    signal_group(child, rustix::process::Signal::TERM);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    signal_group(child, rustix::process::Signal::KILL);
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Instant;

    const MS: Duration = Duration::from_millis(20);

    #[test]
    fn a_step_with_room_runs_to_completion() {
        run_with_floor(&mut Command::new("/usr/bin/true"), Path::new("/"), 20, MS, |_| Some(100 * GIB)).unwrap();
        let err = run_with_floor(&mut Command::new("/usr/bin/false"), Path::new("/"), 20, MS, |_| Some(100 * GIB))
            .unwrap_err();
        assert!(matches!(err, GuardError::Failed { .. }), "{err}");
    }

    #[test]
    fn a_step_is_not_started_below_the_floor() {
        let err =
            run_with_floor(&mut Command::new("/usr/bin/true"), Path::new("/"), 20, MS, |_| Some(19 * GIB)).unwrap_err();
        assert!(matches!(err, GuardError::BelowFloor { free_gib: 19, floor_gib: 20, .. }), "{err}");
    }

    #[test]
    fn a_running_step_is_stopped_when_the_disk_fills() {
        // Free space shrinks by 1 GiB per poll, from 25 GiB: crosses the 20 GiB floor on the 6th check.
        let polls = Cell::new(0u64);
        let start = Instant::now();
        let mut sleeper = Command::new("/bin/sleep");
        sleeper.arg("30");
        let err = run_with_floor(&mut sleeper, Path::new("/"), 20, MS, |_| {
            polls.set(polls.get() + 1);
            Some((26 - polls.get()) * GIB)
        })
        .unwrap_err();
        assert!(matches!(err, GuardError::BelowFloor { free_gib: 19, .. }), "{err}");
        assert!(start.elapsed() < Duration::from_secs(10), "the child was killed, not waited for");
        assert_eq!(polls.get(), 7);
    }

    /// Whether a process with this ID still exists (a zombie counts).
    fn alive(pid: i32) -> bool {
        rustix::process::test_kill_process(rustix::process::Pid::from_raw(pid).unwrap()).is_ok()
    }

    fn wait_dead(pid: i32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// The step's own children (siso and the compilers under autoninja)
    /// are stopped too, not only the process the guard started.
    #[test]
    fn stopping_a_step_stops_its_whole_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("grandchild");
        let mut sh = Command::new("/bin/sh");
        // The grandchild ignores nothing and outlives its parent unless signalled.
        sh.arg("-c").arg(format!("/bin/sleep 60 & echo $! > '{}'; wait", pidfile.display()));
        let polls = Cell::new(0u64);
        let err = run_with_floor(&mut sh, Path::new("/"), 20, MS, |_| {
            polls.set(polls.get() + 1);
            // Room until the grandchild has written its PID, then full.
            Some(if pidfile.exists() && polls.get() > 3 { GIB } else { 100 * GIB })
        })
        .unwrap_err();
        assert!(matches!(err, GuardError::BelowFloor { .. }), "{err}");
        let pid: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        assert!(wait_dead(pid), "the grandchild {pid} survived the stop");
    }

    #[test]
    fn unreadable_free_space_is_an_error_not_a_pass() {
        let err = run_with_floor(&mut Command::new("/usr/bin/true"), Path::new("/"), 20, MS, |_| None).unwrap_err();
        assert!(matches!(err, GuardError::Unreadable(_)), "{err}");
    }
}
