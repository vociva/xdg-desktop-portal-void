//! `org.freedesktop.impl.portal.Print`.
//!
//! xdg-desktop-portal-gtk drives this with `GtkPrintUnixDialog` and
//! `GtkPrintJob`, which means a GTK dependency and a real print backend. Here
//! the queue is chosen with a dmenu-style picker (rofi by default) and the job
//! is handed to `lp`, keeping the same shell-out shape as grim/slurp.
//!
//! Two calls, and the token is what links them: `PreparePrint` asks the user
//! what they want and hands back a token; a later `Print` carrying that token
//! must not ask again. `Print` without a token has to prompt itself.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zbus::interface;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::Connection;

use xdpv::config::{self, osv, Config};
use xdpv::proc::{self, Cancellable};
use xdpv::uri;
use xdpv::{RESPONSE_CANCELLED, RESPONSE_ERROR, RESPONSE_SUCCESS};

use crate::portal::{self, Options, Response};

/// Print settings as they travel over the wire: every documented key is `s`.
type Settings = BTreeMap<String, String>;

struct Job {
    settings: Settings,
    page_setup: Settings,
    created: Instant,
}

pub struct Print {
    cfg: Arc<Config>,
    jobs: Mutex<HashMap<u32, Job>>,
}

impl Print {
    pub fn new(cfg: Arc<Config>) -> Self {
        Self { cfg, jobs: Mutex::new(HashMap::new()) }
    }

    fn ttl(&self) -> Duration {
        Duration::from_secs(self.cfg.print.token_ttl_secs)
    }

    /// Store settings against a fresh token, dropping any that have expired.
    fn remember(&self, settings: Settings, page_setup: Settings) -> u32 {
        let mut jobs = self.jobs.lock().unwrap();
        let ttl = self.ttl();
        jobs.retain(|_, j| j.created.elapsed() < ttl);

        // Tokens are opaque to the caller; a counter would let one app guess
        // another's, so derive from the clock and check for collisions.
        let mut token = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1);
        while token == 0 || jobs.contains_key(&token) {
            token = token.wrapping_add(1);
        }
        jobs.insert(token, Job { settings, page_setup, created: Instant::now() });
        log_debug!("print: remembered token {token} ({} live)", jobs.len());
        token
    }

    /// Consume a token. Returns `None` if unknown or expired, in which case the
    /// caller must fall back to prompting.
    fn recall(&self, token: u32) -> Option<(Settings, Settings)> {
        let mut jobs = self.jobs.lock().unwrap();
        let ttl = self.ttl();
        jobs.retain(|_, j| j.created.elapsed() < ttl);
        jobs.remove(&token).map(|j| (j.settings, j.page_setup))
    }

    /// Queues known to CUPS, via `lpstat -e`.
    async fn printers(&self, cancel: &Cancellable) -> Vec<String> {
        let mut argv = osv(self.cfg.print.lpstat.clone());
        argv.push(OsString::from("-e"));
        match proc::output_string(&argv, cancel).await {
            Some(out) => out.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect(),
            None => Vec::new(),
        }
    }

    /// The system default queue, via `lpstat -d`.
    async fn default_printer(&self, cancel: &Cancellable) -> Option<String> {
        let mut argv = osv(self.cfg.print.lpstat.clone());
        argv.push(OsString::from("-d"));
        let out = proc::output_string(&argv, cancel).await?;
        // "system default destination: name", or "no system default destination"
        out.rsplit_once(": ").map(|(_, name)| name.trim().to_owned()).filter(|n| !n.is_empty())
    }

    /// Offer `candidates` through the configured dmenu-style chooser.
    async fn choose(&self, prompt: &str, candidates: &[String], cancel: &Cancellable) -> Option<String> {
        let argv = config::subst(&self.cfg.print.chooser, &[("prompt", OsStr::new(prompt))]);
        if argv.is_empty() {
            log_error!("print: no chooser configured");
            return None;
        }
        let stdin = candidates.join("\n").into_bytes();
        match proc::output(&argv, cancel, Some(&stdin)).await {
            Ok(out) if out.status.success() => {
                let pick = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if pick.is_empty() { None } else { Some(pick) }
            }
            Ok(_) => {
                log_debug!("print: chooser dismissed");
                None
            }
            Err(e) => {
                log_error!("print: cannot run chooser: {e}");
                None
            }
        }
    }

    /// Decide the queue and copy count, prompting only when we must.
    ///
    /// A configured `default_printer` short-circuits everything: on a machine
    /// with one label queue, being asked every time is the wrong behaviour.
    async fn ask(&self, settings: &mut Settings, cancel: &Cancellable) -> Result<(), u32> {
        if let Some(fixed) = &self.cfg.print.default_printer {
            log_debug!("print: using configured default_printer '{fixed}'");
            settings.insert("printer".to_owned(), fixed.clone());
            return Ok(());
        }

        let printers = self.printers(cancel).await;
        if printers.is_empty() {
            log_error!(
                "print: no queues reported by lpstat -- is cupsd running? \
                 Set [print] default_printer to bypass discovery."
            );
            return Err(RESPONSE_ERROR);
        }

        // One queue is not a choice worth interrupting for.
        let printer = if printers.len() == 1 {
            printers[0].clone()
        } else {
            let mut ordered = printers.clone();
            // Float the system default, then whatever the app asked for, to the top.
            for preferred in [self.default_printer(cancel).await, settings.get("printer").cloned()] {
                if let Some(p) = preferred {
                    if let Some(i) = ordered.iter().position(|c| *c == p) {
                        let hit = ordered.remove(i);
                        ordered.insert(0, hit);
                    }
                }
            }
            match self.choose("Printer", &ordered, cancel).await {
                Some(p) => p,
                None => return Err(RESPONSE_CANCELLED),
            }
        };
        settings.insert("printer".to_owned(), printer);

        let current = settings.get("n-copies").map(String::as_str).unwrap_or("1");
        let choices: Vec<String> = std::iter::once(current.to_owned())
            .chain((1..=10).map(|n| n.to_string()))
            .collect();
        let mut seen = Vec::new();
        for c in choices {
            if !seen.contains(&c) {
                seen.push(c);
            }
        }
        match self.choose("Copies", &seen, cancel).await {
            // The chooser allows free text, so validate rather than trust it.
            Some(n) if n.parse::<u32>().map(|v| v > 0).unwrap_or(false) => {
                settings.insert("n-copies".to_owned(), n);
            }
            Some(other) => {
                log_warn!("print: ignoring non-numeric copy count '{other}'");
            }
            None => return Err(RESPONSE_CANCELLED),
        }
        Ok(())
    }

    /// Write the document the caller handed us to a file we control.
    fn spool(fd: std::os::fd::OwnedFd) -> std::io::Result<std::path::PathBuf> {
        let dir = config::cache_dir().join("print");
        std::fs::create_dir_all(&dir)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!("job-{stamp}"));

        let mut src = std::fs::File::from(fd);
        let mut dst = std::fs::File::create(&path)?;
        std::io::copy(&mut src, &mut dst)?;
        dst.flush()?;
        Ok(path)
    }

    async fn submit(&self, path: &std::path::Path, settings: &Settings, cancel: &Cancellable) -> Response {
        // Print-to-file: the caller wants bytes on disk, not a queue.
        if let Some(target) = settings.get("output-uri").filter(|u| !u.is_empty()) {
            return self.write_to_file(path, target, settings);
        }

        let Some(printer) = settings.get("printer").filter(|p| !p.is_empty()) else {
            log_error!("print: no printer selected");
            return portal::bare(RESPONSE_ERROR);
        };

        let mut argv = osv(self.cfg.print.lp.clone());
        argv.push(OsString::from("-d"));
        argv.push(OsString::from(printer));
        for arg in lp_args(settings) {
            argv.push(OsString::from(arg));
        }
        argv.push(OsString::from("--"));
        argv.push(path.to_path_buf().into_os_string());

        match proc::output(&argv, cancel, None).await {
            Ok(out) if out.status.success() => {
                let id = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                log_info!("print: submitted to '{printer}' ({id})");
                let _ = std::fs::remove_file(path);
                portal::bare(RESPONSE_SUCCESS)
            }
            Ok(out) => {
                log_error!("print: lp exited {}: {}", out.status, String::from_utf8_lossy(&out.stdout));
                let _ = std::fs::remove_file(path);
                portal::bare(RESPONSE_ERROR)
            }
            Err(e) => {
                log_error!("print: cannot run lp: {e}");
                let _ = std::fs::remove_file(path);
                portal::bare(RESPONSE_ERROR)
            }
        }
    }

    /// Honour `output-uri`, the "Print to File" path.
    fn write_to_file(&self, spooled: &std::path::Path, target: &str, settings: &Settings) -> Response {
        let Some(dest) = uri::uri_to_path(target) else {
            log_error!("print: output-uri is not a local file: {target}");
            return portal::bare(RESPONSE_ERROR);
        };

        // We only ever receive what the application rendered. Converting
        // between formats is its job, not ours, so say so rather than
        // silently writing a PDF under a .ps name.
        if let Some(fmt) = settings.get("output-file-format") {
            if !fmt.eq_ignore_ascii_case("pdf") {
                log_warn!(
                    "print: application asked for output-file-format '{fmt}'; \
                     writing its document through unconverted"
                );
            }
        }

        if let Some(parent) = dest.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                log_error!("print: cannot create {}: {e}", parent.display());
                return portal::bare(RESPONSE_ERROR);
            }
        }
        match std::fs::rename(spooled, &dest) {
            Ok(()) => {}
            // rename fails across filesystems; fall back to a copy.
            Err(_) => {
                if let Err(e) = std::fs::copy(spooled, &dest) {
                    log_error!("print: cannot write {}: {e}", dest.display());
                    return portal::bare(RESPONSE_ERROR);
                }
                let _ = std::fs::remove_file(spooled);
            }
        }
        log_info!("print: wrote {}", dest.display());
        portal::bare(RESPONSE_SUCCESS)
    }
}

/// Translate the settings vardict into `lp -o` arguments.
///
/// Only keys CUPS can actually express are mapped; the rest ride along in the
/// settings dict untouched so the calling application still sees them.
pub fn lp_args(s: &Settings) -> Vec<String> {
    fn opt(out: &mut Vec<String>, k: &str, v: &str) {
        out.push("-o".to_owned());
        out.push(format!("{k}={v}"));
    }

    let mut out = Vec::new();
    let get = |k: &str| s.get(k).map(String::as_str).filter(|v| !v.is_empty());

    if let Some(n) = get("n-copies") {
        if n.parse::<u32>().map(|v| v > 0).unwrap_or(false) {
            out.push("-n".to_owned());
            out.push(n.to_owned());
        }
    }

    // IPP orientation-requested: 3 portrait, 4 landscape, 5 reverse-landscape,
    // 6 reverse-portrait.
    if let Some(v) = get("orientation") {
        let code = match v {
            "portrait" => Some("3"),
            "landscape" => Some("4"),
            "reverse_landscape" => Some("5"),
            "reverse_portrait" => Some("6"),
            _ => None,
        };
        if let Some(code) = code {
            opt(&mut out, "orientation-requested", code);
        }
    }

    if let Some(v) = get("duplex") {
        let sides = match v {
            "simplex" => Some("one-sided"),
            "horizontal" => Some("two-sided-long-edge"),
            "vertical" => Some("two-sided-short-edge"),
            _ => None,
        };
        if let Some(sides) = sides {
            opt(&mut out, "sides", sides);
        }
    }

    if let Some(v) = get("use-color") {
        opt(&mut out, "print-color-mode", if is_true(v) { "color" } else { "monochrome" });
    }

    if let Some(v) = get("quality") {
        let q = match v {
            "draft" | "low" => Some("3"),
            "normal" => Some("4"),
            "high" => Some("5"),
            _ => None,
        };
        if let Some(q) = q {
            opt(&mut out, "print-quality", q);
        }
    }

    // paper-format carries a PWG name like "iso_a4_210x297mm"; media-type is a
    // stock name. CUPS takes either through `media`.
    if let Some(v) = get("media-type").or_else(|| get("paper-format")) {
        opt(&mut out, "media", v);
    }

    if get("print-pages") == Some("ranges") {
        if let Some(r) = get("page-ranges") {
            if let Some(cups) = page_ranges_to_cups(r) {
                opt(&mut out, "page-ranges", &cups);
            }
        }
    }

    if let Some(v) = get("page-set") {
        match v {
            "even" | "odd" => opt(&mut out, "page-set", &v.to_owned()),
            _ => {}
        }
    }

    if let Some(v) = get("collate") {
        opt(&mut out, "collate", if is_true(v) { "true" } else { "false" });
    }
    if let Some(v) = get("reverse") {
        if is_true(v) {
            opt(&mut out, "outputorder", "reverse");
        }
    }
    if let Some(v) = get("number-up") {
        if v.parse::<u32>().map(|n| n > 1).unwrap_or(false) {
            opt(&mut out, "number-up", v);
        }
    }
    if let Some(v) = get("output-bin") {
        opt(&mut out, "output-bin", v);
    }

    // resolution wins over the split axes when both are present.
    if let Some(v) = get("resolution") {
        if v.parse::<u32>().is_ok() {
            opt(&mut out, "Resolution", &format!("{v}dpi"));
        }
    } else if let (Some(x), Some(y)) = (get("resolution-x"), get("resolution-y")) {
        if x.parse::<u32>().is_ok() && y.parse::<u32>().is_ok() {
            opt(&mut out, "Resolution", &format!("{x}x{y}dpi"));
        }
    }

    out
}

fn is_true(v: &str) -> bool {
    matches!(v, "true" | "True" | "TRUE" | "1" | "yes")
}

/// GTK serialises page ranges zero-based (`"0-3"` is pages one to four); CUPS
/// `page-ranges` is one-based. Shifting is the difference between printing the
/// right pages and printing the wrong ones, so it is done explicitly here.
pub fn page_ranges_to_cups(ranges: &str) -> Option<String> {
    let mut parts = Vec::new();
    for chunk in ranges.split(',') {
        let chunk = chunk.trim();
        if chunk.is_empty() {
            continue;
        }
        match chunk.split_once('-') {
            Some((a, b)) => {
                let a: u32 = a.trim().parse().ok()?;
                let b: u32 = b.trim().parse().ok()?;
                parts.push(if a == b {
                    format!("{}", a + 1)
                } else {
                    format!("{}-{}", a + 1, b + 1)
                });
            }
            None => {
                let n: u32 = chunk.parse().ok()?;
                parts.push(format!("{}", n + 1));
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(","))
    }
}

/// Read an `a{sv}` of strings into a plain map, ignoring non-string values.
fn to_settings(options: &Options<'_>) -> Settings {
    let mut out = Settings::new();
    for key in options.keys() {
        if let Some(v) = portal::opt_string(options, key) {
            out.insert(key.clone(), v);
        }
    }
    out
}

fn to_vardict(settings: &Settings) -> HashMap<String, OwnedValue> {
    let mut out = HashMap::new();
    for (k, v) in settings {
        if let Ok(v) = OwnedValue::try_from(Value::from(v.clone())) {
            out.insert(k.clone(), v);
        }
    }
    out
}

#[interface(name = "org.freedesktop.impl.portal.Print")]
impl Print {
    #[allow(clippy::too_many_arguments)]
    async fn prepare_print(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        title: &str,
        settings: Options<'_>,
        page_setup: Options<'_>,
        _options: Options<'_>,
    ) -> Response {
        log_debug!("print: PreparePrint '{title}' from '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;

        let mut settings = to_settings(&settings);
        let page_setup = to_settings(&page_setup);
        let outcome = self.ask(&mut settings, &cancel).await;
        portal::end(conn, &handle).await;

        if let Err(code) = outcome {
            return (code, HashMap::new());
        }

        let token = self.remember(settings.clone(), page_setup.clone());
        let mut results = HashMap::new();
        if let Ok(v) = OwnedValue::try_from(Value::from(to_vardict(&settings))) {
            results.insert("settings".to_owned(), v);
        }
        // Note the hyphen: the argument is `page_setup`, the result key is
        // `page-setup`. Getting this wrong loses the user's paper size.
        if let Ok(v) = OwnedValue::try_from(Value::from(to_vardict(&page_setup))) {
            results.insert("page-setup".to_owned(), v);
        }
        if let Some(v) = portal::result_value(token) {
            results.insert("token".to_owned(), v);
        }
        (RESPONSE_SUCCESS, results)
    }

    #[allow(clippy::too_many_arguments)]
    async fn print(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        title: &str,
        fd: zbus::zvariant::OwnedFd,
        options: Options<'_>,
    ) -> Response {
        log_debug!("print: Print '{title}' from '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;

        // Spool first: the caller may close the fd as soon as we return, and a
        // prompt can sit open for as long as the user likes.
        let spooled = match Self::spool(fd.into()) {
            Ok(path) => path,
            Err(e) => {
                log_error!("print: cannot spool the document: {e}");
                portal::end(conn, &handle).await;
                return portal::bare(RESPONSE_ERROR);
            }
        };

        let settings = match portal::opt_u32(&options, "token").and_then(|t| self.recall(t)) {
            Some((settings, _page_setup)) => {
                log_debug!("print: token accepted, not prompting");
                settings
            }
            None => {
                // No token, or it expired: this call has to ask.
                let mut settings = Settings::new();
                if let Err(code) = self.ask(&mut settings, &cancel).await {
                    let _ = std::fs::remove_file(&spooled);
                    portal::end(conn, &handle).await;
                    return portal::bare(code);
                }
                settings
            }
        };

        let response = self.submit(&spooled, &settings, &cancel).await;
        portal::end(conn, &handle).await;
        response
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(pairs: &[(&str, &str)]) -> Settings {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn maps_copies_and_colour() {
        let args = lp_args(&s(&[("n-copies", "3"), ("use-color", "false")]));
        assert_eq!(args, vec!["-n", "3", "-o", "print-color-mode=monochrome"]);
    }

    #[test]
    fn maps_orientation_and_duplex() {
        let args = lp_args(&s(&[("orientation", "landscape"), ("duplex", "vertical")]));
        assert!(args.windows(2).any(|w| w == ["-o", "orientation-requested=4"]));
        assert!(args.windows(2).any(|w| w == ["-o", "sides=two-sided-short-edge"]));
    }

    #[test]
    fn page_ranges_shift_to_one_based() {
        assert_eq!(page_ranges_to_cups("0-3").unwrap(), "1-4");
        assert_eq!(page_ranges_to_cups("0-0,4-4").unwrap(), "1,5");
        assert_eq!(page_ranges_to_cups("2").unwrap(), "3");
        assert_eq!(page_ranges_to_cups("1-2,5-7").unwrap(), "2-3,6-8");
        assert!(page_ranges_to_cups("").is_none());
        assert!(page_ranges_to_cups("bogus").is_none());
    }

    #[test]
    fn page_ranges_only_apply_when_print_pages_says_so() {
        // print-pages defaults to "all"; a stale page-ranges must not leak.
        let args = lp_args(&s(&[("page-ranges", "0-3")]));
        assert!(!args.iter().any(|a| a.starts_with("page-ranges")));
        let args = lp_args(&s(&[("print-pages", "ranges"), ("page-ranges", "0-3")]));
        assert!(args.windows(2).any(|w| w == ["-o", "page-ranges=1-4"]));
    }

    #[test]
    fn ignores_values_cups_cannot_express() {
        let args = lp_args(&s(&[
            ("orientation", "sideways"),
            ("duplex", "diagonal"),
            ("n-copies", "0"),
            ("number-up", "1"),
            ("resolution", "not-a-number"),
        ]));
        assert!(args.is_empty(), "got {args:?}");
    }

    #[test]
    fn resolution_prefers_the_combined_key() {
        assert!(lp_args(&s(&[("resolution", "300"), ("resolution-x", "1"), ("resolution-y", "2")]))
            .windows(2)
            .any(|w| w == ["-o", "Resolution=300dpi"]));
        assert!(lp_args(&s(&[("resolution-x", "203"), ("resolution-y", "406")]))
            .windows(2)
            .any(|w| w == ["-o", "Resolution=203x406dpi"]));
    }
}
