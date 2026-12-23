//! Signal handling for an interrupted invocation.
//!
//! `attini tell` and `attini approve` install a handler for SIGINT and
//! SIGTERM at the start of an invocation. The handler does nothing but
//! store the signal number in an atomic: it must not allocate, lock, or
//! write, because it runs on whichever thread was interrupted, possibly
//! in the middle of any of those. The main thread checks the atomic at
//! the points where it waits (the model stream, the child process
//! poll, the turn loop) and, when a signal is pending, ends the
//! invocation cleanly: the record gets an `interrupted_by_signal` end
//! line and the process then re-raises the signal so a shell still sees
//! it as killed by that signal.
//!
//! SIGQUIT is deliberately not handled: its default behaviour (exit and
//! core dump) is left alone, since nobody sends it to a job by accident.

use std::sync::atomic::{AtomicI32, Ordering};

/// The pending signal number, or 0 when none has arrived. Written only by
/// the handler (and by tests, directly).
static PENDING: AtomicI32 = AtomicI32::new(0);

/// Signal numbers this module handles. Kept as an array so `install` and
/// `restore` cover the same set.
const HANDLED: [i32; 2] = [libc::SIGINT, libc::SIGTERM];

extern "C" fn handle(signal: i32) {
    // `store` is async-signal-safe: it compiles to a plain store on the
    // platforms attini targets, and the handler touches nothing else.
    PENDING.store(signal, Ordering::SeqCst);
}

/// Install the SIGINT/SIGTERM handler. Must be called once at the start
/// of an invocation, before the turn begins.
#[expect(
    unsafe_code,
    reason = "sigaction is an unsafe libc call; the handler only stores to an atomic"
)]
pub fn install() {
    let action = libc::sigaction {
        sa_sigaction: handle as *const () as libc::sighandler_t,
        sa_mask: {
            // SAFETY: sigemptyset only writes the sigset_t's own bits.
            let mut mask = unsafe { std::mem::zeroed::<libc::sigset_t>() };
            // SAFETY: mask is a valid sigset_t; sigemptyset initialises it.
            unsafe {
                libc::sigemptyset(&mut mask);
            }
            mask
        },
        sa_flags: 0,
        sa_restorer: None,
    };
    for signal in HANDLED {
        // SAFETY: `action` is a valid sigaction; sigaction copies it into
        // the kernel and returns an error code rather than panicking.
        let ret = unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) };
        assert_eq!(ret, 0, "sigaction for signal {signal} failed");
    }
}

/// Restore the default disposition for the signals [`install`] handled,
/// so re-raising the signal with [`reraise`] kills the process.
#[expect(unsafe_code, reason = "sigaction with SIG_DFL is an unsafe libc call")]
pub fn restore_default() {
    for signal in HANDLED {
        // SAFETY: `SIG_DFL` is a valid disposition; sigaction only copies
        // the value into the kernel.
        let ret = unsafe { libc::signal(signal, libc::SIG_DFL) };
        assert_ne!(ret, libc::SIG_ERR, "signal restore for {signal} failed");
    }
}

/// The signal number that interrupted the invocation, or `None` when no
/// signal has arrived.
pub fn pending() -> Option<i32> {
    let signal = PENDING.load(Ordering::SeqCst);
    if signal == 0 { None } else { Some(signal) }
}

/// Clear the pending signal (used by tests).
#[cfg(test)]
pub fn clear() {
    PENDING.store(0, Ordering::SeqCst);
}

/// Record `signal` as pending (used by tests in place of an actual
/// delivery).
#[cfg(test)]
pub fn set(signal: i32) {
    PENDING.store(signal, Ordering::SeqCst);
}

/// The name of `signal` as recorded in the session log (`"SIGINT"`,
/// `"SIGTERM"`), or `None` for a signal this module does not handle.
pub fn name(signal: i32) -> Option<&'static str> {
    match signal {
        libc::SIGINT => Some("SIGINT"),
        libc::SIGTERM => Some("SIGTERM"),
        _ => None,
    }
}

/// Re-raise `signal` so the process dies from it with the default
/// disposition, which is what a shell reports as `128 + signal`.
#[expect(
    unsafe_code,
    reason = "kill(getpid(), signal) is an unsafe libc call after restoring SIG_DFL"
)]
pub fn reraise(signal: i32) -> ! {
    // SAFETY: `getpid` and `kill` take and return plain integers; the
    // signal disposition was restored to SIG_DFL by the caller.
    let pid = unsafe { libc::getpid() };
    unsafe {
        libc::kill(pid, signal);
    }
    // The default disposition for SIGINT/SIGTERM terminates the process;
    // reaching here would mean the signal was blocked or ignored, so fall
    // back to an exit status that still says "signal".
    std::process::exit(128 + signal);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_starts_unset_and_set_clear_round_trips() {
        clear();
        assert_eq!(pending(), None);
        set(libc::SIGINT);
        assert_eq!(pending(), Some(libc::SIGINT));
        clear();
        assert_eq!(pending(), None);
    }

    #[test]
    fn names_are_stable_and_unknown_is_none() {
        assert_eq!(name(libc::SIGINT), Some("SIGINT"));
        assert_eq!(name(libc::SIGTERM), Some("SIGTERM"));
        assert_eq!(name(libc::SIGQUIT), None);
    }
}
