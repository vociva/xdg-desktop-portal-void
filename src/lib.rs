//! Shared guts of the `xdg-desktop-portal-void` daemon and the `xdpv-open` helper.

#[macro_use]
pub mod log;

pub mod config;
pub mod proc;
pub mod session;
pub mod sway;
pub mod uri;

/// Response codes used by every `org.freedesktop.impl.portal.*` method.
///
/// Note that a user pressing Escape is `CANCELLED`, *not* a D-Bus error. The C
/// reference backends return `-1` here, which makes xdg-desktop-portal log a
/// spurious failure for what is an ordinary outcome.
pub const RESPONSE_SUCCESS: u32 = 0;
pub const RESPONSE_CANCELLED: u32 = 1;
pub const RESPONSE_ERROR: u32 = 2;
