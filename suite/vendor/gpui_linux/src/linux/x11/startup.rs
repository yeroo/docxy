// Added for docxy (#2325): activation with a startup id handed over by another process.

//! An X11 window activated with a startup id that another process handed over
//! (`crate::linux::set_activation_token`). The id's `_TIME<n>` is the time of
//! the launch the user made, which `_NET_ACTIVE_WINDOW` carries so that a
//! window manager with focus-stealing prevention lets the window come to the
//! front. A new window carries the id as `_NET_STARTUP_ID`, set before the
//! window is mapped: the window manager reads it on the MapRequest and matches
//! it to the launch's live startup sequence. Then a `_NET_STARTUP_INFO`
//! `remove:` message ends that sequence and the launcher's busy feedback (the
//! freedesktop startup-notification spec): after `_NET_ACTIVE_WINDOW` for a
//! running window, and only after the map for a new one (as GTK does), since a
//! sequence removed first is no longer there for the window manager to match.

use x11rb::{
    connection::Connection,
    errors::ConnectionError,
    protocol::xproto::{self, ClientMessageEvent, ConnectionExt as _, EventMask},
    wrapper::ConnectionExt as _,
};

use super::XcbAtoms;

/// The bytes of one `_NET_STARTUP_INFO` client message.
const CHUNK: usize = 20;

/// The X server time in a startup id ending in `_TIME<n>`: the last `_TIME`
/// in it, followed only by ASCII decimal digits up to the end. Stricter than
/// GTK's `strtoul`: no sign, no hex or octal prefix, nothing after the digits.
/// `None` when there is none, or when it is not a `u32`.
pub(super) fn startup_id_timestamp(id: &str) -> Option<u32> {
    let digits = &id[id.rfind("_TIME")? + "_TIME".len()..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The `remove:` message for `id`, as the 20-byte chunks of the client
/// messages that carry it: the text, then a NUL that ends it, then zeros up
/// to the end of the last chunk. The id is quoted, with `"` and `\` escaped.
pub(super) fn startup_remove_chunks(id: &str) -> Vec<[u8; CHUNK]> {
    let mut message = b"remove: ID=\"".to_vec();
    for byte in id.bytes() {
        if byte == b'"' || byte == b'\\' {
            message.push(b'\\');
        }
        message.push(byte);
    }
    message.extend_from_slice(b"\"\0");
    message
        .chunks(CHUNK)
        .map(|piece| {
            let mut chunk = [0; CHUNK];
            chunk[..piece.len()].copy_from_slice(piece);
            chunk
        })
        .collect()
}

/// The requests that activate `window`: `_NET_ACTIVE_WINDOW` to the root,
/// from an application (source 1), at the time of the handed startup id
/// `token` when it has one, else `CurrentTime` (gpui's own request). With a
/// token, then the `remove:` that ends its launch feedback.
pub(super) fn send_activation<C: Connection>(
    conn: &C,
    root: xproto::Window,
    window: xproto::Window,
    atoms: &XcbAtoms,
    token: Option<&str>,
) -> Result<(), ConnectionError> {
    let time = token
        .and_then(startup_id_timestamp)
        .unwrap_or(x11rb::CURRENT_TIME);
    let data = [1, time, 0, 0, 0];
    let message = ClientMessageEvent::new(32, window, atoms._NET_ACTIVE_WINDOW, data);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        message,
    )?;
    if let Some(token) = token {
        send_startup_remove(conn, root, window, atoms, token)?;
    }
    Ok(())
}

/// A new, not yet mapped `window` launched with the handed startup id
/// `token`: `_NET_STARTUP_ID`, which the window manager reads when the window
/// is mapped. The `remove:` comes after the map (`send_startup_remove`).
pub(super) fn set_startup_id<C: Connection>(
    conn: &C,
    window: xproto::Window,
    atoms: &XcbAtoms,
    token: &str,
) -> Result<(), ConnectionError> {
    conn.change_property8(
        xproto::PropMode::REPLACE,
        window,
        atoms._NET_STARTUP_ID,
        atoms.UTF8_STRING,
        token.as_bytes(),
    )?;
    Ok(())
}

/// `remove: ID=<token>` as `_NET_STARTUP_INFO_BEGIN`, then
/// `_NET_STARTUP_INFO` client messages to the root.
pub(super) fn send_startup_remove<C: Connection>(
    conn: &C,
    root: xproto::Window,
    window: xproto::Window,
    atoms: &XcbAtoms,
    token: &str,
) -> Result<(), ConnectionError> {
    for (n, chunk) in startup_remove_chunks(token).into_iter().enumerate() {
        let kind = if n == 0 {
            atoms._NET_STARTUP_INFO_BEGIN
        } else {
            atoms._NET_STARTUP_INFO
        };
        let message = ClientMessageEvent::new(8, window, kind, chunk);
        conn.send_event(false, root, EventMask::PROPERTY_CHANGE, message)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
