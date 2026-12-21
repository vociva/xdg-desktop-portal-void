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

/// Version string reported by `-V` on both binaries.
///
/// CI stamps the date-based release version in through `XDPV_VERSION` so a
/// downloaded binary can say exactly which release it came from. A plain local
/// `cargo build` falls back to the (deliberately static) manifest version.
pub const VERSION: &str = match option_env!("XDPV_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
