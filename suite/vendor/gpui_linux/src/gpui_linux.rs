// Modified for docxy (#1966): `wayland_clipboard` made public; the handed
// activation token (#2325).

#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

pub use linux::current_platform;
/// An activation token handed over by another process (#2325).
pub use linux::set_activation_token;
/// RTF/HTML beside a copy's text on the Wayland selection (#1966).
#[cfg(feature = "wayland")]
pub use linux::wayland_clipboard;
