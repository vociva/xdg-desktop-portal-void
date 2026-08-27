//! Minimal leveled logger writing to stderr, mirroring the reference portals'
//! `-l LEVEL` interface so `xdg-desktop-portal-void -l TRACE` behaves as expected.

use std::sync::atomic::{AtomicU8, Ordering};

pub const QUIET: u8 = 0;
pub const ERROR: u8 = 1;
pub const WARN: u8 = 2;
pub const INFO: u8 = 3;
pub const DEBUG: u8 = 4;
pub const TRACE: u8 = 5;

static LEVEL: AtomicU8 = AtomicU8::new(ERROR);

pub fn set_level(level: u8) {
    LEVEL.store(level, Ordering::Relaxed);
}

pub fn level() -> u8 {
    LEVEL.load(Ordering::Relaxed)
}

/// Parse a level name as accepted on the command line. Returns `None` for
/// anything unrecognised so the caller can complain with a usage message.
pub fn parse_level(name: &str) -> Option<u8> {
    match name.to_ascii_uppercase().as_str() {
        "QUIET" => Some(QUIET),
        "ERROR" => Some(ERROR),
        "WARN" => Some(WARN),
        "INFO" => Some(INFO),
        "DEBUG" => Some(DEBUG),
        "TRACE" => Some(TRACE),
        _ => None,
    }
}

pub fn label(level: u8) -> &'static str {
    match level {
        ERROR => "ERROR",
        WARN => "WARN",
        INFO => "INFO",
        DEBUG => "DEBUG",
        _ => "TRACE",
    }
}

#[macro_export]
macro_rules! logprint {
    ($level:expr, $($arg:tt)*) => {{
        let lvl: u8 = $level;
        if lvl <= $crate::log::level() {
            eprintln!("[{}] {}", $crate::log::label(lvl), format_args!($($arg)*));
        }
    }};
}

#[macro_export]
macro_rules! log_error { ($($a:tt)*) => { $crate::logprint!($crate::log::ERROR, $($a)*) } }
#[macro_export]
macro_rules! log_warn  { ($($a:tt)*) => { $crate::logprint!($crate::log::WARN,  $($a)*) } }
#[macro_export]
macro_rules! log_info  { ($($a:tt)*) => { $crate::logprint!($crate::log::INFO,  $($a)*) } }
#[macro_export]
macro_rules! log_debug { ($($a:tt)*) => { $crate::logprint!($crate::log::DEBUG, $($a)*) } }
#[macro_export]
macro_rules! log_trace { ($($a:tt)*) => { $crate::logprint!($crate::log::TRACE, $($a)*) } }
