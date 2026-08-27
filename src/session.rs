//! Recovering Wayland session variables when D-Bus activates us blind.
//!
//! A backend started by dbus-daemon inherits the bus's *activation
//! environment*, not the compositor's. Unless the session ran
//! `dbus-update-activation-environment`, that environment has no
//! `WAYLAND_DISPLAY` and no `SWAYSOCK` -- so `foot` cannot open a window,
//! `grim` cannot capture, and the failure is silent and baffling.
//!
//! Rather than require setup on every new machine, look the sockets up in
//! `$XDG_RUNTIME_DIR` ourselves. Anything already set in the environment is
//! left alone, so an explicitly configured session always wins.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Find the Wayland display socket, e.g. `wayland-1`.
///
/// Sockets are named `wayland-N` with a sibling `wayland-N.lock`. Lowest N
/// wins, which is the first compositor to have started.
pub fn find_wayland_display(runtime_dir: &Path) -> Option<OsString> {
    let mut found: Vec<(u32, OsString)> = std::fs::read_dir(runtime_dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let text = name.to_str()?;
            let n: u32 = text.strip_prefix("wayland-")?.parse().ok()?;
            Some((n, name))
        })
        .collect();
    found.sort_by_key(|(n, _)| *n);
    found.into_iter().next().map(|(_, name)| name)
}

/// Find sway's IPC socket, e.g. `sway-ipc.1000.9396.sock`.
/// If several exist (a stale one from a crashed session), the newest wins.
pub fn find_swaysock(runtime_dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(runtime_dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let text = name.to_str()?;
            if !text.starts_with("sway-ipc.") || !text.ends_with(".sock") {
                return None;
            }
            let mtime = entry.metadata().ok()?.modified().ok()?;
            Some((mtime, entry.path()))
        })
        .collect();
    found.sort_by_key(|(t, _)| *t);
    found.pop().map(|(_, path)| path)
}

/// Fill in `WAYLAND_DISPLAY` and `SWAYSOCK` if the bus handed us neither.
pub fn ensure() {
    let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
        log_warn!("session: XDG_RUNTIME_DIR is unset; cannot locate the compositor");
        return;
    };
    let runtime_dir = PathBuf::from(runtime_dir);

    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        match find_wayland_display(&runtime_dir) {
            Some(display) => {
                log_info!("session: WAYLAND_DISPLAY was unset, using {display:?}");
                std::env::set_var("WAYLAND_DISPLAY", display);
            }
            None => log_error!(
                "session: no wayland socket in {}; the file chooser and \
                 screenshots will not work",
                runtime_dir.display()
            ),
        }
    }

    if std::env::var_os("SWAYSOCK").is_none() {
        if let Some(sock) = find_swaysock(&runtime_dir) {
            log_info!("session: SWAYSOCK was unset, using {}", sock.display());
            std::env::set_var("SWAYSOCK", sock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xdpv-session-test-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn picks_the_lowest_numbered_wayland_socket() {
        let dir = scratch("wayland");
        for f in ["wayland-2", "wayland-2.lock", "wayland-1", "wayland-1.lock", "bus"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        assert_eq!(find_wayland_display(&dir).unwrap(), OsString::from("wayland-1"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ignores_lock_files_and_unrelated_entries() {
        let dir = scratch("locks");
        for f in ["wayland-0.lock", "pulse", "sway-ipc.1000.5.sock"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        assert!(find_wayland_display(&dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_the_sway_socket() {
        let dir = scratch("sway");
        std::fs::write(dir.join("sway-ipc.1000.9396.sock"), b"").unwrap();
        std::fs::write(dir.join("wayland-1"), b"").unwrap();
        assert_eq!(
            find_swaysock(&dir).unwrap(),
            dir.join("sway-ipc.1000.9396.sock")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_sway_socket_is_not_an_error() {
        let dir = scratch("nosway");
        std::fs::write(dir.join("wayland-1"), b"").unwrap();
        assert!(find_swaysock(&dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
