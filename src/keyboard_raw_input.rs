//! Cross-platform keyboard Raw Input helpers.
//!
//! On Windows, [`crate::Listen`] and [`crate::Grab`] rely on low-level hooks.
//! Windows does not call a process's `WH_KEYBOARD_LL` hook while a window owned
//! by that process is in the foreground and the process has keyboard Raw Input
//! registered. Another library or framework in the same process can create
//! that registration; the listener and grabber still report that they started
//! successfully.
//!
//! Use [`keyboard_raw_input_conflict`] to inspect the current process's
//! registrations, or opt in to temporarily removing them:
//!
//! ```no_run
//! let _guard = raw_input::KeyboardRawInputGuard::release()
//!     .expect("release keyboard Raw Input");
//!
//! // Keep `_guard` alive while keyboard hooks need to work.
//! // Keyboard Raw Input is restored when it is dropped.
//! ```
//!
//! On non-Windows platforms these functions compile to no-ops:
//! [`keyboard_raw_input_conflict`] returns `Ok(None)`, and
//! [`KeyboardRawInputGuard::release`] returns a guard whose restore and drop do
//! nothing. This lets cross-platform code call the API without conditional
//! compilation.
//!
//! Call [`KeyboardRawInputGuard::restore`] to restore before the guard goes out
//! of scope and receive restoration errors. If it is not called, dropping the
//! guard remains the fallback and reports restoration errors with
//! `log::error!`. Startup warnings use `log::warn!`; install a logger to see
//! them.
//!
//! On Windows, the guard only removes keyboard registrations. While it is
//! active, other components in the process do not receive device-level keyboard
//! events. Registering keyboard Raw Input again before the guard is dropped
//! makes the conflict recur. Raw Input is read-only and cannot be used to
//! intercept input.

use std::fmt;

#[cfg(target_os = "windows")]
use crate::platform::windows::raw_input as imp;

#[cfg(not(target_os = "windows"))]
mod imp {
    //! No-op implementation: these functions make no OS calls on non-Windows
    //! platforms. They exist only to keep the public API cross-platform.

    use super::{KeyboardRawInputConflict, RawInputError};

    pub(crate) fn query_keyboard_raw_input_conflict()
    -> Result<Option<KeyboardRawInputConflict>, RawInputError> {
        Ok(None)
    }

    pub(crate) struct Guard;

    impl Guard {
        pub(crate) fn release() -> Result<Self, RawInputError> {
            Ok(Self)
        }

        pub(crate) fn restore(&mut self) -> Result<(), RawInputError> {
            Ok(())
        }
    }
}

/// A keyboard Raw Input registration owned by the current process.
///
/// This is only produced on Windows. Other platforms always report no conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardRawInputConflict {
    /// The raw value of the target window handle.
    pub hwnd: usize,
    /// The target window class name, when it can be read.
    pub class_name: Option<String>,
}

impl fmt::Display for KeyboardRawInputConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.class_name {
            Some(class_name) => write!(
                f,
                "keyboard Raw Input is registered (hwnd=0x{:X}, class=\"{}\")",
                self.hwnd, class_name
            ),
            None => write!(
                f,
                "keyboard Raw Input is registered (hwnd=0x{:X}, class unavailable)",
                self.hwnd
            ),
        }
    }
}

/// Errors returned while inspecting or changing Raw Input registrations.
///
/// Errors are only produced on Windows. Other platforms always return `Ok`.
#[derive(Debug)]
#[non_exhaustive]
pub enum RawInputError {
    /// The registered Raw Input devices could not be queried.
    QueryFailed(String),
    /// A Raw Input registration change failed.
    RegisterFailed(String),
    /// A captured keyboard Raw Input registration could not be restored.
    RestoreFailed {
        /// The raw value of the target window handle.
        hwnd: usize,
        /// Why the registration could not be restored.
        message: String,
    },
}

impl fmt::Display for RawInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueryFailed(message) => {
                write!(f, "failed to query registered Raw Input devices: {message}")
            }
            Self::RegisterFailed(message) => {
                write!(f, "failed to change Raw Input registrations: {message}")
            }
            Self::RestoreFailed { hwnd, message } => {
                write!(
                    f,
                    "failed to restore keyboard Raw Input for hwnd=0x{hwnd:X}: {message}"
                )
            }
        }
    }
}

impl std::error::Error for RawInputError {}

/// Returns the keyboard Raw Input registration owned by this process, if any.
///
/// Windows disables low-level keyboard hooks for a process while a window owned
/// by that process has keyboard Raw Input registered and is in the foreground.
/// This function only reports whether such a registration exists; it does not
/// check which window is currently in the foreground.
///
/// # Platform behavior
///
/// - **Windows:** queries the process's registered Raw Input devices and can
///   return [`RawInputError`].
/// - **macOS, Linux, and other platforms:** performs no system calls and always
///   returns `Ok(None)` immediately.
pub fn keyboard_raw_input_conflict() -> Result<Option<KeyboardRawInputConflict>, RawInputError> {
    imp::query_keyboard_raw_input_conflict()
}

/// Temporarily removes keyboard Raw Input registrations for the current process.
///
/// On Windows, the registrations are restored when [`restore`](Self::restore)
/// is called or when the guard is dropped. The guard only affects keyboard
/// registrations; mouse registrations are left untouched.
///
/// # Platform behavior
///
/// - **Windows:** releasing captures keyboard registrations and removes them;
///   restoring or dropping restores the captured registrations.
/// - **macOS, Linux, and other platforms:** releasing, restoring, and dropping
///   perform no system calls and have no effect.
///
/// # Side effects on Windows
///
/// While the guard is alive, components in the same process will not receive
/// device-level keyboard events. Registering keyboard Raw Input again before
/// the guard is restored makes the conflict reappear.
#[must_use = "dropping the guard immediately restores keyboard Raw Input"]
pub struct KeyboardRawInputGuard {
    inner: Option<imp::Guard>,
}

impl KeyboardRawInputGuard {
    /// Removes keyboard Raw Input registrations and returns a guard that restores
    /// them when explicitly restored or dropped.
    ///
    /// This is a no-op when no keyboard registration exists. Releasing an already
    /// released registration is therefore safe and idempotent.
    ///
    /// # Platform behavior
    ///
    /// - **Windows:** removes keyboard Raw Input registrations and restores them
    ///   when the returned guard is restored or dropped.
    /// - **macOS, Linux, and other platforms:** performs no system calls and
    ///   returns a guard whose restore and drop have no effect.
    pub fn release() -> Result<Self, RawInputError> {
        imp::Guard::release().map(|inner| Self { inner: Some(inner) })
    }

    /// Restores the captured keyboard Raw Input registrations immediately.
    ///
    /// This consumes the guard, so its destructor will not restore the same
    /// registrations again. Prefer this method when the caller needs to observe
    /// restoration errors. If it is not called, dropping the guard remains the
    /// fallback and reports restoration errors with `log::error!` instead of
    /// returning them.
    ///
    /// # Platform behavior
    ///
    /// - **Windows:** restores keyboard Raw Input registrations and returns
    ///   [`RawInputError::RestoreFailed`] if a target window no longer exists or
    ///   the registration cannot be restored.
    /// - **macOS, Linux, and other platforms:** performs no system calls and
    ///   returns `Ok(())`.
    pub fn restore(mut self) -> Result<(), RawInputError> {
        match self.inner.take() {
            Some(mut inner) => inner.restore(),
            None => Ok(()),
        }
    }
}

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    use super::*;

    #[test]
    fn conflict_query_is_a_noop() {
        assert_eq!(keyboard_raw_input_conflict().expect("query"), None);
    }

    #[test]
    fn guard_is_a_noop_and_idempotent() {
        let first = KeyboardRawInputGuard::release().expect("first release");
        let second = KeyboardRawInputGuard::release().expect("second release");

        drop(second);
        drop(first);
    }

    #[test]
    fn explicit_restore_is_a_noop() {
        let guard = KeyboardRawInputGuard::release().expect("release");

        guard.restore().expect("restore");
    }
}
