//! `cancel_on_signals` keeps an inherited "ignore" of SIGINT, as Ghostscript 10.08 does, and
//! the drop restores the actions. The only test of this file: signal actions are per process.
//!
#![cfg(unix)]
#![allow(unsafe_code)]

fn action(signal: libc::c_int) -> libc::sighandler_t {
    // SAFETY: a zeroed `sigaction` is valid; the call writes into the live local.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        assert_eq!(libc::sigaction(signal, std::ptr::null(), &mut old), 0);
        old.sa_sigaction
    }
}

#[test]
fn inherited_ignore() {
    // SAFETY: `signal` with `SIG_IGN` or `SIG_DFL` installs no code.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
    }
    let cancel = ifpdf_host::Cancel::new();
    let interrupts = ifpdf_host::cancel_on_signals(&cancel);
    // SAFETY: SIGINT is ignored, so raising it runs no code.
    assert_eq!(unsafe { libc::raise(libc::SIGINT) }, 0);
    assert!(!cancel.is_cancelled());
    assert_eq!(interrupts.received(), None);
    assert_eq!(action(libc::SIGINT), libc::SIG_IGN);
    // SIGTERM, at its default action, is installed, and the drop restores the default.
    assert_ne!(action(libc::SIGTERM), libc::SIG_DFL);
    drop(interrupts);
    assert_eq!(action(libc::SIGINT), libc::SIG_IGN);
    assert_eq!(action(libc::SIGTERM), libc::SIG_DFL);
}
