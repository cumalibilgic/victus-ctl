//! Console control events (Ctrl+C, Ctrl+Break, window close, logoff,
//! shutdown) turned into a stop flag, so the main thread can restore fan
//! control before the process ends.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::core::BOOL;
use windows::Win32::System::Console::{
    SetConsoleCtrlHandler, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
};

static STOP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);

/// Windows kills the process ~5 s after a close/logoff/shutdown event.
const CLOSE_GRACE: Duration = Duration::from_millis(4500);

unsafe extern "system" fn handler(event: u32) -> BOOL {
    STOP.store(true, Ordering::SeqCst);
    if matches!(
        event,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        // The process ends as soon as this returns: wait for the main thread
        // to finish restoring the fans.
        let start = Instant::now();
        while !DONE.load(Ordering::SeqCst) && start.elapsed() < CLOSE_GRACE {
            sleep(Duration::from_millis(20));
        }
    }
    BOOL(1) // handled: don't run the default handler (which exits immediately)
}

pub fn install() {
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(handler), true);
    }
}

pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Call after cleanup so a pending close event can let the process end.
pub fn mark_done() {
    DONE.store(true, Ordering::SeqCst);
}

/// Sleeps for `d`, waking early on a stop request. Returns false if stopped.
pub fn sleep_unless_stopped(d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if stop_requested() {
            return false;
        }
        sleep(Duration::from_millis(100).min(end.saturating_duration_since(Instant::now())));
    }
    !stop_requested()
}
