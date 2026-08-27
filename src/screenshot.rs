//! `org.freedesktop.impl.portal.Screenshot`, version 3.
//!
//! Same grim/slurp pipeline as xdg-desktop-portal-wlr, but implementing the v3
//! `target` option (Screen / Window / Area / ActiveWindow) via sway's tree, and
//! writing to a unique file per request instead of a fixed `/tmp/out.png` that
//! concurrent callers would clobber.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use zbus::interface;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::Connection;

use xdpv::config::{osv, Config};
use xdpv::proc::{self, Cancellable};
use xdpv::{sway, uri, RESPONSE_CANCELLED, RESPONSE_ERROR, RESPONSE_SUCCESS};

use crate::portal::{self, Options, Response};

pub const TARGET_SCREEN: u32 = 1;
pub const TARGET_WINDOW: u32 = 2;
pub const TARGET_AREA: u32 = 4;
pub const TARGET_ACTIVE_WINDOW: u32 = 8;

pub struct Screenshot {
    cfg: Arc<Config>,
    targets: u32,
}

impl Screenshot {
    pub fn new(cfg: Arc<Config>) -> Self {
        // Only advertise what we can actually deliver. Window and ActiveWindow
        // need sway's IPC for geometry; Area needs slurp.
        let mut targets = TARGET_SCREEN;
        if proc::have(&cfg.screenshot.slurp[0]) {
            targets |= TARGET_AREA;
            if sway::available() {
                targets |= TARGET_WINDOW;
            }
        }
        if sway::available() {
            targets |= TARGET_ACTIVE_WINDOW;
        }
        log_info!("screenshot: available targets = {targets}");
        Self { cfg, targets }
    }

    /// Delete screenshots we handed out more than `max_age_days` ago. xdp gives
    /// the URI straight to the requesting app, so the file has to outlive the
    /// call; nothing else will ever clean it up.
    pub fn prune(&self) {
        let dir = &self.cfg.screenshot.output_dir;
        let max_age = std::time::Duration::from_secs(self.cfg.screenshot.max_age_days * 86_400);
        if max_age.is_zero() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| t.elapsed().map(|age| age > max_age).unwrap_or(false))
                .unwrap_or(false);
            if stale {
                log_debug!("screenshot: pruning {}", entry.path().display());
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    fn output_path(&self) -> std::io::Result<PathBuf> {
        let dir = &self.cfg.screenshot.output_dir;
        std::fs::create_dir_all(dir)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Ok(dir.join(format!("screenshot-{stamp}.png")))
    }

    /// Resolve the requested target to a `grim -g` geometry string, or `None`
    /// for a full-screen grab. `Err(code)` means we have an answer already.
    async fn geometry(&self, target: u32, cancel: &Cancellable) -> Result<Option<String>, u32> {
        match target {
            TARGET_SCREEN => Ok(None),

            TARGET_AREA => match self.run_slurp(&[], cancel).await {
                Some(g) => Ok(Some(g)),
                None => Err(RESPONSE_CANCELLED),
            },

            TARGET_ACTIVE_WINDOW => match sway::focused_window(cancel).await {
                Some(r) => Ok(Some(r.geometry())),
                None => {
                    log_error!("screenshot: no focused window reported by sway");
                    Err(RESPONSE_ERROR)
                }
            },

            TARGET_WINDOW => {
                let windows = sway::windows(cancel).await;
                if windows.is_empty() {
                    log_error!("screenshot: sway reported no visible windows");
                    return Err(RESPONSE_ERROR);
                }
                // Constrain slurp to snap to real window rectangles.
                let restrict: Vec<String> = windows.iter().map(|r| r.geometry()).collect();
                match self.run_slurp(&restrict, cancel).await {
                    Some(g) => Ok(Some(g)),
                    None => Err(RESPONSE_CANCELLED),
                }
            }

            other => {
                log_error!("screenshot: unsupported target {other}");
                Err(RESPONSE_ERROR)
            }
        }
    }

    /// Run slurp, optionally restricted to a set of rectangles fed on stdin.
    /// A non-zero exit means the user pressed Escape, which is a cancellation
    /// rather than an error.
    async fn run_slurp(&self, restrict: &[String], cancel: &Cancellable) -> Option<String> {
        let mut argv = osv(self.cfg.screenshot.slurp.clone());
        let stdin = if restrict.is_empty() {
            None
        } else {
            argv.push(OsString::from("-r"));
            Some(restrict.join("\n").into_bytes())
        };

        match proc::output(&argv, cancel, stdin.as_deref()).await {
            Ok(out) if out.status.success() => {
                let geom = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if geom.is_empty() {
                    None
                } else {
                    Some(geom)
                }
            }
            Ok(_) => {
                log_debug!("screenshot: selection cancelled");
                None
            }
            Err(e) => {
                log_error!("screenshot: cannot run slurp: {e}");
                None
            }
        }
    }

    async fn capture(&self, options: &Options<'_>, cancel: &Cancellable) -> Response {
        let interactive = portal::opt_bool(options, "interactive").unwrap_or(false);
        // Absent `target` means preserve the pre-v3 behaviour: interactive
        // callers get a drag selection, everyone else gets the whole screen.
        let target = portal::opt_u32(options, "target")
            .unwrap_or(if interactive { TARGET_AREA } else { TARGET_SCREEN });
        log_debug!("screenshot: target={target} interactive={interactive}");

        let geometry = match self.geometry(target, cancel).await {
            Ok(g) => g,
            Err(code) => return portal::bare(code),
        };

        let path = match self.output_path() {
            Ok(p) => p,
            Err(e) => {
                log_error!("screenshot: cannot create output directory: {e}");
                return portal::bare(RESPONSE_ERROR);
            }
        };

        let mut argv = osv(self.cfg.screenshot.grim.clone());
        if let Some(g) = &geometry {
            argv.push(OsString::from("-g"));
            argv.push(OsString::from(g));
        }
        argv.push(OsString::from("--"));
        argv.push(path.clone().into_os_string());

        match proc::status(&argv, cancel).await {
            Ok(s) if s.success() => {}
            Ok(s) => {
                log_error!("screenshot: grim exited {s}");
                let _ = std::fs::remove_file(&path);
                return portal::bare(if cancel.is_cancelled() {
                    RESPONSE_CANCELLED
                } else {
                    RESPONSE_ERROR
                });
            }
            Err(e) => {
                log_error!("screenshot: cannot run grim: {e}");
                return portal::bare(RESPONSE_ERROR);
            }
        }

        let uri = uri::path_to_uri(&path);
        log_info!("screenshot: wrote {uri}");
        (RESPONSE_SUCCESS, portal::results([("uri", uri)]))
    }

    async fn pick(&self, cancel: &Cancellable) -> Response {
        // slurp -p returns a 1x1 region at the clicked point.
        let mut argv = osv(self.cfg.screenshot.slurp.clone());
        argv.push(OsString::from("-p"));
        let Some(point) = proc::output_string(&argv, cancel).await else {
            return portal::bare(RESPONSE_CANCELLED);
        };
        if point.is_empty() {
            return portal::bare(RESPONSE_CANCELLED);
        }

        // Scale 1 so one output pixel is one image pixel regardless of HiDPI.
        let mut argv = osv(self.cfg.screenshot.grim.clone());
        argv.extend(osv(["-g", point.as_str(), "-t", "ppm", "-s", "1", "-"]));

        let out = match proc::output(&argv, cancel, None).await {
            Ok(out) if out.status.success() => out.stdout,
            Ok(s) => {
                log_error!("pickcolor: grim exited {}", s.status);
                return portal::bare(RESPONSE_ERROR);
            }
            Err(e) => {
                log_error!("pickcolor: cannot run grim: {e}");
                return portal::bare(RESPONSE_ERROR);
            }
        };

        let Some([r, g, b]) = parse_ppm_pixel(&out) else {
            log_error!("pickcolor: grim did not return a 1x1 P6 image");
            return portal::bare(RESPONSE_ERROR);
        };

        log_debug!("pickcolor: {r} {g} {b}");
        let color = Value::from((r, g, b));
        match OwnedValue::try_from(color) {
            Ok(v) => (
                RESPONSE_SUCCESS,
                std::collections::HashMap::from([("color".to_owned(), v)]),
            ),
            Err(e) => {
                log_error!("pickcolor: cannot build result: {e}");
                portal::bare(RESPONSE_ERROR)
            }
        }
    }
}

/// Read one whitespace-separated PPM header token, skipping `#` comments.
fn ppm_token(data: &[u8], pos: &mut usize) -> Option<String> {
    loop {
        while *pos < data.len() && data[*pos].is_ascii_whitespace() {
            *pos += 1;
        }
        if *pos < data.len() && data[*pos] == b'#' {
            while *pos < data.len() && data[*pos] != b'\n' {
                *pos += 1;
            }
            continue;
        }
        break;
    }
    let start = *pos;
    while *pos < data.len() && !data[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
    if *pos == start {
        return None;
    }
    String::from_utf8(data[start..*pos].to_vec()).ok()
}

/// Parse the single pixel of a binary PPM (`P6`) image, returning RGB in the
/// [0,1] range the portal expects.
fn parse_ppm_pixel(data: &[u8]) -> Option<[f64; 3]> {
    let mut pos = 0usize;

    if ppm_token(data, &mut pos)? != "P6" {
        return None;
    }
    let width: u32 = ppm_token(data, &mut pos)?.parse().ok()?;
    let height: u32 = ppm_token(data, &mut pos)?.parse().ok()?;
    let max: u32 = ppm_token(data, &mut pos)?.parse().ok()?;
    if width != 1 || height != 1 || max == 0 || max > 255 {
        return None;
    }

    // Exactly one whitespace byte separates the header from the raster.
    let raster = data.get(pos + 1..pos + 4)?;
    let max = f64::from(max);
    Some([
        f64::from(raster[0]) / max,
        f64::from(raster[1]) / max,
        f64::from(raster[2]) / max,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_grim_pixel() {
        let px = parse_ppm_pixel(b"P6\n1 1\n255\n\xff\x80\x00").unwrap();
        assert_eq!(px[0], 1.0);
        assert!((px[1] - 128.0 / 255.0).abs() < 1e-12);
        assert_eq!(px[2], 0.0);
    }

    #[test]
    fn tolerates_comments_and_spacing() {
        let px = parse_ppm_pixel(b"P6 # grim\n 1  1\n255 \x00\x00\xff").unwrap();
        assert_eq!(px, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn rejects_wrong_size_or_format() {
        assert!(parse_ppm_pixel(b"P3\n1 1\n255\n\xff\xff\xff").is_none());
        assert!(parse_ppm_pixel(b"P6\n2 1\n255\n\xff\xff\xff\x00\x00\x00").is_none());
        assert!(parse_ppm_pixel(b"P6\n1 1\n255\n\xff").is_none());
    }
}

#[interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    async fn screenshot(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        options: Options<'_>,
    ) -> Response {
        log_debug!("screenshot: request from '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;
        let response = self.capture(&options, &cancel).await;
        portal::end(conn, &handle).await;
        response
    }

    #[zbus(name = "PickColor")]
    async fn pick_color(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        _options: Options<'_>,
    ) -> Response {
        log_debug!("pickcolor: request from '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;
        let response = self.pick(&cancel).await;
        portal::end(conn, &handle).await;
        response
    }

    #[zbus(property, name = "AvailableTargets")]
    fn available_targets(&self) -> u32 {
        self.targets
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        3
    }
}
