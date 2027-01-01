//! Cooperative cancel of a run: the shared flag [`Cancel`] the caller sets and the engine polls,
//! and on Unix the end of a command-line run by SIGINT or SIGTERM ([`cancel_on_signals`],
//! [`end_by_signal`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The cancel flag of a run, shared by its clones.
///
/// The caller keeps a clone and calls [`Cancel::cancel`] from any thread; the engine polls
/// [`Cancel::is_cancelled`] (one atomic load, no lock, allocation or clock) and stops the run with
/// the error `render.cancelled`. A deadline is the caller's own timer setting the flag.
///
/// Equality: any two flags are equal. The flag is a handle, not a setting, so the derived
/// equality of a structure holding one ([`crate::Resources`], the render options) compares its
/// settings only.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A new unset flag.
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// Sets the flag and returns at once; callable from any thread. A set flag stays set.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether the flag is set: one atomic load.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// The shared flag itself (for the signal handler, which keeps a leaked clone).
    #[cfg(unix)]
    pub(crate) fn shared(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

/// Any two flags are equal: see [`Cancel`].
impl PartialEq for Cancel {
    fn eq(&self, _other: &Cancel) -> bool {
        true
    }
}

impl Eq for Cancel {}

/// The signal handlers installed by [`cancel_on_signals`]; dropping it restores the previous
/// actions of the signals it installed.
#[derive(Debug)]
#[must_use = "dropping `Interrupts` restores the previous signal actions at once"]
pub struct Interrupts {
    #[cfg(unix)]
    _installed: crate::unix::Installed,
}

impl Interrupts {
    /// The number of the signal that set the flag since the install; `None` if none did (always
    /// `None` on Windows).
    pub fn received(&self) -> Option<i32> {
        #[cfg(unix)]
        {
            crate::unix::received()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// Unix: installs one handler for SIGINT and SIGTERM (`sigaction`, `sa_mask` holding both,
/// `SA_RESETHAND | SA_RESTART`) that sets `cancel` and records the signal for
/// [`Interrupts::received`]. The handler touches only lock-free atomics, as POSIX.1-2024, 2.4.3
/// allows in a handler: a static pointer to a clone of the flag leaked for the life of the
/// process, the flag and the signal number. It then sets the other installed signal to its
/// default action (`sigaction` is async-signal-safe, same clause), so any second signal ends the
/// process at once. With `SA_RESTART` a blocking call in foreign code is restarted instead of
/// failing with `EINTR`.
///
/// A signal whose action is "ignore" at the call keeps it: Ghostscript 10.08 started with SIGINT
/// ignored runs to the end on SIGINT. Only one install at a time is meant; the command line makes
/// it around a raster run, and in a `pdfwrite` or `txtwrite` run with the first new file.
///
///
/// Windows and other platforms: nothing is installed.
pub fn cancel_on_signals(cancel: &Cancel) -> Interrupts {
    #[cfg(unix)]
    {
        Interrupts {
            _installed: crate::unix::install(cancel),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cancel;
        Interrupts {}
    }
}

/// Ends the process by the signal `signal`, as an end by its default action: Unix restores the
/// default action, unblocks the signal and raises it again, so the parent sees the status it
/// sees from a process the signal killed (a shell reports a status greater than 128, POSIX.1-2017,
/// Shell 2.8.2). Where the signal does not end the process, and on other platforms, the process
/// exits with `128 + signal`.
pub fn end_by_signal(signal: i32) -> ! {
    #[cfg(unix)]
    crate::unix::raise_default(signal);
    std::process::exit(128_i32.saturating_add(signal))
}
