//! INI configuration, in the same shape as the wlr/termfilechooser backends.
//!
//! Search order: `$XDG_CONFIG_HOME/xdg-desktop-portal-void/config`, then
//! `~/.config/...`, then `/etc/xdg/xdg-desktop-portal-void/config`. Missing
//! files are not an error -- every key has a working default.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::uri::expand_tilde;

#[derive(Debug, Clone)]
pub struct Config {
    pub filechooser: FileChooser,
    pub screenshot: Screenshot,
    pub access: Access,
    pub print: Print,
    /// Raw `[openuri]` rules: scheme / mimetype / extension / `default`
    /// mapped to an argv template containing `%u`.
    pub openuri: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct FileChooser {
    /// argv prefix that opens a terminal window running the rest of the argv.
    pub terminal: Vec<String>,
    pub picker_open: Vec<String>,
    pub picker_dir: Vec<String>,
    pub picker_save: Vec<String>,
    pub default_dir: PathBuf,
}

/// How to answer `org.freedesktop.impl.portal.Access` permission questions.
#[derive(Debug, Clone)]
pub enum AccessPolicy {
    Allow,
    Deny,
    /// Run this command; exit status zero grants.
    Prompt(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct Access {
    pub policy: AccessPolicy,
}

impl Default for Access {
    fn default() -> Self {
        // Granting by default is what makes the Screenshot portal usable on a
        // single-user desktop. Change to `deny` or a `prompt` if that is not
        // the right trade-off for you.
        Self { policy: AccessPolicy::Allow }
    }
}

#[derive(Debug, Clone)]
pub struct Print {
    /// Queue to use unconditionally. When set, no picker is shown at all --
    /// the right behaviour for a machine with one label printer.
    pub default_printer: Option<String>,
    /// argv for a dmenu-style chooser: candidates on stdin, selection on
    /// stdout. `%prompt%` is substituted.
    pub chooser: Vec<String>,
    pub lp: Vec<String>,
    pub lpstat: Vec<String>,
    /// How long a PreparePrint token stays usable.
    pub token_ttl_secs: u64,
}

impl Default for Print {
    fn default() -> Self {
        Self {
            default_printer: None,
            chooser: argv("rofi -dmenu -i -p %prompt%"),
            lp: argv("lp"),
            lpstat: argv("lpstat"),
            token_ttl_secs: 300,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Screenshot {
    pub grim: Vec<String>,
    pub slurp: Vec<String>,
    pub output_dir: PathBuf,
    pub max_age_days: u64,
}

fn argv(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

impl Default for FileChooser {
    fn default() -> Self {
        Self {
            terminal: argv("foot --app-id=xdpv-filechooser --title=%title% --"),
            picker_open: argv("yazi --chooser-file=%out% %path%"),
            picker_dir: argv("yazi --cwd-file=%out% %path%"),
            picker_save: argv("yazi --chooser-file=%out% %path%"),
            default_dir: default_download_dir(),
        }
    }
}

impl Default for Screenshot {
    fn default() -> Self {
        Self {
            grim: argv("grim"),
            slurp: argv("slurp"),
            output_dir: cache_dir(),
            max_age_days: 7,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            filechooser: FileChooser::default(),
            screenshot: Screenshot::default(),
            access: Access::default(),
            print: Print::default(),
            openuri: HashMap::new(),
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn config_home() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(".config"),
    }
}

pub fn cache_dir() -> PathBuf {
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(".cache"),
    };
    base.join("xdg-desktop-portal-void")
}

fn default_download_dir() -> PathBuf {
    let d = home().join("Downloads");
    if d.is_dir() {
        d
    } else {
        home()
    }
}

/// Candidate config paths, most specific first.
pub fn search_paths() -> Vec<PathBuf> {
    vec![
        config_home().join("xdg-desktop-portal-void/config"),
        PathBuf::from("/etc/xdg/xdg-desktop-portal-void/config"),
    ]
}

impl Config {
    /// Load from `explicit` if given, else the first existing search path.
    pub fn load(explicit: Option<&Path>) -> Self {
        let path = match explicit {
            Some(p) => Some(p.to_path_buf()),
            None => search_paths().into_iter().find(|p| p.is_file()),
        };
        let Some(path) = path else {
            log_debug!("config: no file found, using defaults");
            return Config::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                log_info!("config: loaded {}", path.display());
                Config::parse(&text)
            }
            Err(e) => {
                log_error!("config: cannot read {}: {e}", path.display());
                Config::default()
            }
        }
    }

    pub fn parse(text: &str) -> Self {
        let ini = parse_ini(text);
        let mut cfg = Config::default();

        if let Some(sec) = ini.get("filechooser") {
            let fc = &mut cfg.filechooser;
            if let Some(v) = sec.get("terminal") { fc.terminal = argv(v); }
            if let Some(v) = sec.get("picker_open") { fc.picker_open = argv(v); }
            if let Some(v) = sec.get("picker_dir") { fc.picker_dir = argv(v); }
            if let Some(v) = sec.get("picker_save") { fc.picker_save = argv(v); }
            if let Some(v) = sec.get("default_dir") { fc.default_dir = expand_tilde(v); }
        }

        if let Some(sec) = ini.get("screenshot") {
            let ss = &mut cfg.screenshot;
            if let Some(v) = sec.get("grim") { ss.grim = argv(v); }
            if let Some(v) = sec.get("slurp") { ss.slurp = argv(v); }
            if let Some(v) = sec.get("output_dir") { ss.output_dir = expand_tilde(v); }
            if let Some(v) = sec.get("max_age_days") {
                match v.parse() {
                    Ok(n) => ss.max_age_days = n,
                    Err(_) => log_warn!("config: max_age_days: not a number: {v}"),
                }
            }
        }

        if let Some(sec) = ini.get("access") {
            match sec.get("policy").map(String::as_str) {
                Some("allow") | None => {}
                Some("deny") => cfg.access.policy = AccessPolicy::Deny,
                Some("prompt") => match sec.get("prompt").map(|v| argv(v)) {
                    Some(cmd) if !cmd.is_empty() => cfg.access.policy = AccessPolicy::Prompt(cmd),
                    _ => log_error!("config: access policy=prompt needs a 'prompt' command; keeping allow"),
                },
                Some(other) => log_warn!("config: unknown access policy '{other}'; keeping allow"),
            }
        }

        if let Some(sec) = ini.get("print") {
            let pr = &mut cfg.print;
            if let Some(v) = sec.get("default_printer") {
                let v = v.trim();
                if !v.is_empty() {
                    pr.default_printer = Some(v.to_owned());
                }
            }
            if let Some(v) = sec.get("chooser") { pr.chooser = argv(v); }
            if let Some(v) = sec.get("lp") { pr.lp = argv(v); }
            if let Some(v) = sec.get("lpstat") { pr.lpstat = argv(v); }
            if let Some(v) = sec.get("token_ttl_secs") {
                match v.parse() {
                    Ok(n) => pr.token_ttl_secs = n,
                    Err(_) => log_warn!("config: token_ttl_secs: not a number: {v}"),
                }
            }
        }

        if let Some(sec) = ini.get("openuri") {
            for (k, v) in sec {
                let a = argv(v);
                if a.is_empty() {
                    log_warn!("config: openuri: empty command for {k}");
                    continue;
                }
                cfg.openuri.insert(k.to_ascii_lowercase(), a);
            }
        }

        cfg
    }

    /// Resolve a *specific* `[openuri]` rule for a URI, ignoring `default`.
    ///
    /// Match order: exact scheme, then (for `file:` URIs) `inode/directory` or
    /// the filename extension. Deliberately not wired to shared-mime-info:
    /// querying that needs GIO, and `gio open` would recurse straight back
    /// into this portal.
    pub fn openuri_exact(&self, uri: &str) -> Option<&Vec<String>> {
        let scheme = uri.split_once(':').map(|(s, _)| s.to_ascii_lowercase());

        if let Some(scheme) = &scheme {
            if let Some(cmd) = self.openuri.get(scheme.as_str()) {
                return Some(cmd);
            }
        }

        if scheme.as_deref() == Some("file") {
            if let Some(path) = crate::uri::uri_to_path(uri) {
                if path.is_dir() {
                    if let Some(cmd) = self.openuri.get("inode/directory") {
                        return Some(cmd);
                    }
                }
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if let Some(cmd) = self.openuri.get(&ext.to_ascii_lowercase()) {
                        return Some(cmd);
                    }
                }
            }
        }
        None
    }

    /// The catch-all rule, applied only once everything else has been tried.
    pub fn openuri_default(&self) -> Option<&Vec<String>> {
        self.openuri.get("default")
    }

    /// Resolve an `[openuri]` rule for a URI, falling back to `default`.
    /// This is what `xdpv-open` uses, where there is nothing else left to try.
    pub fn openuri_rule(&self, uri: &str) -> Option<&Vec<String>> {
        self.openuri_exact(uri).or_else(|| self.openuri_default())
    }

    /// Resolve an `[openuri]` rule by content type, used by the AppChooser
    /// backend when xdg-desktop-portal tells us the mimetype directly.
    pub fn openuri_rule_for_type(&self, content_type: &str) -> Option<&Vec<String>> {
        self.openuri.get(&content_type.to_ascii_lowercase())
    }
}

/// Parse `key = value` under `[section]` headers. `#` and `;` start comments.
fn parse_ini(text: &str) -> HashMap<String, HashMap<String, String>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut section = String::new();

    for (n, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        match line.split_once('=') {
            Some((k, v)) => {
                out.entry(section.clone())
                    .or_default()
                    .insert(k.trim().to_owned(), v.trim().to_owned());
            }
            None => log_warn!("config: line {}: not a key=value pair: {line}", n + 1),
        }
    }
    out
}

/// Strip a trailing comment. A `#` or `;` only starts a comment at the start of
/// a line or after whitespace, so URLs and `#` in commands survive.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut prev_ws = true;
    for (i, &b) in bytes.iter().enumerate() {
        if (b == b'#' || b == b';') && prev_ws {
            return &line[..i];
        }
        prev_ws = b.is_ascii_whitespace();
    }
    line
}

/// Substitute `%name%` placeholders through an argv template.
///
/// Works on raw bytes and yields `OsString`s, so a starting directory that is
/// not valid UTF-8 reaches the picker unmangled.
///
/// A token consisting *solely* of a placeholder whose value is empty is dropped
/// rather than passed as an empty argument -- `yazi --cwd-file=X ""` would
/// otherwise ask yazi to open a file named "".
pub fn subst(template: &[String], vars: &[(&str, &OsStr)]) -> Vec<OsString> {
    let mut out = Vec::with_capacity(template.len());

    'token: for tok in template {
        let mut bytes = tok.as_bytes().to_vec();
        for (name, value) in vars {
            let ph = format!("%{name}%").into_bytes();
            if !contains(&bytes, &ph) {
                continue;
            }
            if bytes == ph && value.is_empty() {
                continue 'token;
            }
            bytes = replace(&bytes, &ph, value.as_bytes());
        }
        out.push(OsString::from_vec(bytes));
    }
    out
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn replace(haystack: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

/// Substitute a URI into an `[openuri]` command template.
///
/// Accepts the desktop-entry spelling `%u` / `%U` rather than the `%name%`
/// form used elsewhere, because these lines are the same thing people write in
/// a `.desktop` `Exec=` key. A template with no placeholder at all gets the URI
/// appended, so `https = firefox` does the obvious thing.
pub fn subst_uri(template: &[String], value: &OsStr) -> Vec<OsString> {
    let mut out = Vec::with_capacity(template.len() + 1);
    let mut substituted = false;

    for tok in template {
        let mut bytes = tok.as_bytes().to_vec();
        for ph in [b"%u".as_slice(), b"%U".as_slice()] {
            if contains(&bytes, ph) {
                bytes = replace(&bytes, ph, value.as_bytes());
                substituted = true;
            }
        }
        out.push(OsString::from_vec(bytes));
    }

    if !substituted {
        out.push(value.to_os_string());
    }
    out
}

/// Build an argv vector from string-ish literals.
pub fn osv<I, S>(items: I) -> Vec<OsString>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    items.into_iter().map(Into::into).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_comments() {
        let cfg = Config::parse(
            "# leading comment\n\
             [filechooser]\n\
             default_dir = /tmp   ; trailing comment\n\
             [openuri]\n\
             https = qutebrowser %u\n",
        );
        assert_eq!(cfg.filechooser.default_dir, PathBuf::from("/tmp"));
        assert_eq!(cfg.openuri["https"], vec!["qutebrowser", "%u"]);
    }

    #[test]
    fn hash_inside_a_value_survives() {
        let cfg = Config::parse("[openuri]\ndefault = foo --frag=a#b\n");
        assert_eq!(cfg.openuri["default"], vec!["foo", "--frag=a#b"]);
    }

    #[test]
    fn subst_drops_lone_empty_placeholder() {
        let t = argv("yazi --chooser-file=%out% %path%");
        assert_eq!(
            subst(&t, &[("out", OsStr::new("/tmp/o")), ("path", OsStr::new(""))]),
            osv(["yazi", "--chooser-file=/tmp/o"])
        );
        assert_eq!(
            subst(&t, &[("out", OsStr::new("/tmp/o")), ("path", OsStr::new("/home/j"))]),
            osv(["yazi", "--chooser-file=/tmp/o", "/home/j"])
        );
    }

    #[test]
    fn subst_preserves_non_utf8_paths() {
        let weird = OsString::from_vec(b"/home/j/\xff\xfename".to_vec());
        let got = subst(&argv("yazi %path%"), &[("path", weird.as_os_str())]);
        assert_eq!(got[1], weird);
    }

    #[test]
    fn subst_uri_handles_both_spellings() {
        let u = OsStr::new("https://example.com/a b");
        assert_eq!(
            subst_uri(&argv("browser --new-tab %u"), u),
            osv(["browser", "--new-tab", "https://example.com/a b"])
        );
        // No placeholder: append.
        assert_eq!(
            subst_uri(&argv("browser"), u),
            osv(["browser", "https://example.com/a b"])
        );
    }

    #[test]
    fn parses_access_policy() {
        assert!(matches!(Config::parse("").access.policy, AccessPolicy::Allow));
        assert!(matches!(
            Config::parse("[access]\npolicy = deny\n").access.policy,
            AccessPolicy::Deny
        ));
        let cfg = Config::parse("[access]\npolicy = prompt\nprompt = rofi -dmenu -p %title%\n");
        match cfg.access.policy {
            AccessPolicy::Prompt(cmd) => assert_eq!(cmd[0], "rofi"),
            other => panic!("expected Prompt, got {other:?}"),
        }
        // policy=prompt with no command must not silently become a denial.
        assert!(matches!(
            Config::parse("[access]\npolicy = prompt\n").access.policy,
            AccessPolicy::Allow
        ));
    }

    #[test]
    fn default_rule_is_a_last_resort_not_an_exact_match() {
        let cfg = Config::parse("[openuri]\ndefault = fallback %u\n");
        assert!(cfg.openuri_exact("https://x/").is_none());
        assert!(cfg.openuri_default().is_some());
    }

    #[test]
    fn openuri_falls_back_to_default() {
        let cfg = Config::parse("[openuri]\nhttps = browser %u\ndefault = fallback %u\n");
        assert_eq!(cfg.openuri_rule("https://x/").unwrap()[0], "browser");
        assert_eq!(cfg.openuri_rule("magnet:?xt=y").unwrap()[0], "fallback");
    }
}
