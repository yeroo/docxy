// Added for docxy (#2325): an activation token handed over by another process.

//! An activation token handed over by another process, kept for the next
//! activation. A single-instance app receives a second launch's activation on
//! a bus thread and calls [`set_activation_token`] there. Then it calls
//! `Window::activate_window()` on the main thread, which uses the token (the
//! backends take it with [`take_activation_token`]).

use std::sync::{Mutex, PoisonError};

/// The token handed over last and not used yet.
static HANDED: Mutex<Option<String>> = Mutex::new(None);

/// Keep `token`, which another process handed over, for the next activation.
/// It is used once, by whichever comes first:
///
/// - the next `PlatformWindow::activate` (`Window::activate_window()`). On
///   Wayland, the window is activated with this token through
///   `xdg_activation_v1` instead of a token requested on the spot (which the
///   compositor refuses without a recent input serial). On X11, a startup id
///   ending in `_TIME<n>` gives `_NET_ACTIVE_WINDOW` the timestamp `n` instead
///   of `CurrentTime`, then a `_NET_STARTUP_INFO` `remove:` message ends the
///   launcher's busy feedback.
/// - the next new window: on Wayland, the next toplevel window (`PopUp`
///   included) once the process's own `XDG_ACTIVATION_TOKEN` has been used. On
///   X11, the next window the window manager manages (`Normal`, `Floating` or
///   `Dialog`, never the override-redirect `PopUp`), taken once the window
///   is made. It gets the token as `_NET_STARTUP_ID` before it is mapped,
///   and the `remove:` message only after the map: a sequence removed
///   before it is no longer there for the window manager to match.
///
/// Callable from any thread: it only stores the token. A second call before
/// the token is used replaces it (the newest launch wins). An empty `token`
/// stores nothing. Without a token, activation is gpui's own.
///
/// Which token to pass: `org.freedesktop.Application.Activate` and `Open`
/// carry it in `platform_data`, as `activation-token` (Wayland) or
/// `desktop-startup-id` (X11). `gpui::guess_compositor()` tells which backend
/// runs. GIO launchers on Wayland often put the same token under both keys,
/// so under Wayland pass `activation-token` first, else `desktop-startup-id`.
pub fn set_activation_token(token: String) {
    if token.is_empty() {
        return;
    }
    *HANDED.lock().unwrap_or_else(PoisonError::into_inner) = Some(token);
}

/// The handed token, taken: a second call gives `None` until another is set.
#[cfg(any(feature = "wayland", feature = "x11", test))]
pub(crate) fn take_activation_token() -> Option<String> {
    HANDED.lock().unwrap_or_else(PoisonError::into_inner).take()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test only: the store is process-wide, and tests run in parallel.
    #[test]
    fn a_token_is_kept_until_taken_once_and_the_newest_wins() {
        let _ = take_activation_token();
        assert_eq!(take_activation_token(), None);

        set_activation_token("first".into());
        assert_eq!(take_activation_token().as_deref(), Some("first"));
        assert_eq!(take_activation_token(), None, "used once");

        set_activation_token("older".into());
        set_activation_token("newer".into());
        assert_eq!(take_activation_token().as_deref(), Some("newer"));

        set_activation_token(String::new());
        assert_eq!(
            take_activation_token(),
            None,
            "an empty token stores nothing"
        );

        set_activation_token("kept".into());
        set_activation_token(String::new());
        assert_eq!(
            take_activation_token().as_deref(),
            Some("kept"),
            "an empty token leaves the stored one"
        );

        // A thread that panicked holding the lock leaves it poisoned; the
        // store goes on working.
        let _ = std::thread::spawn(|| {
            let _held = HANDED.lock().unwrap_or_else(PoisonError::into_inner);
            panic!("poison the store");
        })
        .join();
        assert!(HANDED.is_poisoned());
        set_activation_token("after poison".into());
        assert_eq!(take_activation_token().as_deref(), Some("after poison"));
    }
}
