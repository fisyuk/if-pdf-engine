//! The priority class of a thread. The engine keeps no thread pool: a call spawns its workers
//! and joins them before it returns. A thread starts at the system's default class, not at its
//! creator's (macOS: a thread of `pthread_create()` without a QoS attribute gets
//! `QOS_CLASS_DEFAULT`, the SDK header `sys/qos.h`; `std::thread` workers measured so). So each
//! spawn site takes [`ThreadClass::current`] on the calling thread and the worker calls
//! [`ThreadClass::apply`] first. Only a class below the default carries over: a host lowers the
//! engine's threads by calling from a lower-class thread; a caller at the default class or above
//! it (the command line's main thread among them) leaves its workers at the default, as before.
//! The output does not depend on it, only the scheduling does.

/// The priority class of a thread: on macOS its QoS class, on other platforms nothing (a
/// [`ThreadClass::apply`] there changes nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadClass(u32);

impl ThreadClass {
    /// The class of the calling thread, as the system reports it.
    pub fn current() -> ThreadClass {
        #[cfg(target_os = "macos")]
        {
            ThreadClass(crate::sys::thread_class())
        }
        #[cfg(not(target_os = "macos"))]
        {
            ThreadClass(0)
        }
    }

    /// Give the calling thread this class when it is below the system default: the first call of
    /// an engine worker, with the class the spawning call took by [`ThreadClass::current`]. On
    /// macOS the classes below `QOS_CLASS_DEFAULT` are `QOS_CLASS_UTILITY` and
    /// `QOS_CLASS_BACKGROUND` (the order of the classes: the SDK header `sys/qos.h`); for them
    /// `pthread_set_qos_class_self_np` with the relative priority 0 (`pthread/qos.h`). A class at
    /// the default or above it (`QOS_CLASS_DEFAULT`, `QOS_CLASS_USER_INITIATED`,
    /// `QOS_CLASS_USER_INTERACTIVE`), an unspecified one, a refusal of the system and other
    /// platforms leave the thread as it is: a new worker stays at `QOS_CLASS_DEFAULT`, so an
    /// engine worker never runs above the default class.
    pub fn apply(self) {
        #[cfg(target_os = "macos")]
        if self.0 == crate::sys::UTILITY || self.0 == crate::sys::BACKGROUND {
            crate::sys::set_thread_class(self.0);
        }
    }

    /// Test hook: the macOS class `QOS_CLASS_UTILITY`, below the default; on other platforms the
    /// class [`ThreadClass::current`] gives there.
    #[doc(hidden)]
    pub fn utility() -> ThreadClass {
        #[cfg(target_os = "macos")]
        {
            ThreadClass(crate::sys::UTILITY)
        }
        #[cfg(not(target_os = "macos"))]
        {
            ThreadClass(0)
        }
    }

    /// Test hook: the macOS class `QOS_CLASS_USER_INTERACTIVE`, above the default.
    #[doc(hidden)]
    pub fn user_interactive() -> ThreadClass {
        #[cfg(target_os = "macos")]
        {
            ThreadClass(crate::sys::USER_INTERACTIVE)
        }
        #[cfg(not(target_os = "macos"))]
        {
            ThreadClass(0)
        }
    }

    /// Test hook: the macOS class `QOS_CLASS_DEFAULT`, the class a new thread starts at.
    #[doc(hidden)]
    pub fn default_class() -> ThreadClass {
        #[cfg(target_os = "macos")]
        {
            ThreadClass(crate::sys::DEFAULT)
        }
        #[cfg(not(target_os = "macos"))]
        {
            ThreadClass(0)
        }
    }

    /// Test hook: give the calling thread this class without the limit of [`ThreadClass::apply`],
    /// for a test's caller above the default.
    #[doc(hidden)]
    pub fn set_unlimited(self) {
        #[cfg(target_os = "macos")]
        crate::sys::set_thread_class(self.0);
    }
}
