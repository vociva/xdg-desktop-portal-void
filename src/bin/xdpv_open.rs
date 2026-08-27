//! `xdpv-open` -- resolve a URI to a command via the `[openuri]` config section
//! and exec it.
//!
//! This is both the target of the shipped `xdpv-open.desktop` entry (so
//! xdg-desktop-portal's OpenURI has something to launch) and a usable
//! standalone replacement for `xdg-open` on a system without xdg-utils.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::process::Command;

use xdpv::config::{self, Config};

const USAGE: &str = "\
Usage: xdpv-open URI

Opens URI with the command configured for its scheme in the [openuri] section
of the xdg-desktop-portal-void config.

  -h, --help      Show this message
  -V, --version   Show the version
  -n, --dry-run   Print the command that would run, and exit
";

fn main() {
    let mut dry_run = false;
    let mut target: Option<String> = None;

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return;
            }
            "-V" | "--version" => {
                println!("xdpv-open {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-n" | "--dry-run" => dry_run = true,
            other if target.is_none() => target = Some(other.to_owned()),
            other => die(&format!("unexpected extra argument: {other}")),
        }
    }

    // Log to stderr by default here: unlike the daemon, this is run
    // interactively and a silent failure would be baffling.
    xdpv::log::set_level(xdpv::log::WARN);

    let Some(uri) = target else {
        eprint!("{USAGE}");
        std::process::exit(2);
    };

    let cfg = Config::load(None);
    let Some(template) = cfg.openuri_rule(&uri) else {
        die(&format!(
            "no [openuri] rule matches {uri}\n\
             Add one to {} -- for example:\n\n    [openuri]\n    https = firefox %u\n",
            config::search_paths()[0].display()
        ));
    };

    let argv = config::subst_uri(template, OsStr::new(&uri));
    if argv.is_empty() {
        die("the matching [openuri] rule is empty");
    }

    if dry_run {
        println!("{argv:?}");
        return;
    }

    // exec rather than spawn: the launched application replaces us, so the
    // caller's process tracking and activation token stay attached to it.
    let err = Command::new(&argv[0]).args(&argv[1..]).exec();
    die(&format!("cannot run {:?}: {err}", argv[0]));
}

fn die(msg: &str) -> ! {
    eprintln!("xdpv-open: {msg}");
    std::process::exit(1);
}
