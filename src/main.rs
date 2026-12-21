//! xdg-desktop-portal-void: a small portal backend for Void Linux on wlroots.
//!
//! Serves Screenshot (grim/slurp), FileChooser (yazi in a terminal) and
//! AppChooser (config-driven, feeding the `xdpv-open` helper) on
//! `org.freedesktop.impl.portal.desktop.void`.

#[macro_use]
extern crate xdpv;

mod access;
mod appchooser;
mod filechooser;
mod portal;
mod print;
mod screenshot;

use std::path::PathBuf;
use std::sync::Arc;

use xdpv::config::Config;

const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.void";
const OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";

const USAGE: &str = "\
Usage: xdg-desktop-portal-void [OPTIONS]

  -l, --loglevel LEVEL   QUIET, ERROR, WARN, INFO, DEBUG or TRACE (default: ERROR)
  -c, --config PATH      Configuration file to use
  -h, --help             Show this message
  -V, --version          Show the version
";

struct Args {
    level: u8,
    config: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args { level: xdpv::log::ERROR, config: None };
    let mut it = std::env::args().skip(1);

    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("xdg-desktop-portal-void {}", xdpv::VERSION);
                std::process::exit(0);
            }
            "-l" | "--loglevel" => {
                let v = it.next().ok_or("--loglevel needs an argument")?;
                args.level = xdpv::log::parse_level(&v).ok_or(format!("unknown log level: {v}"))?;
            }
            "-c" | "--config" => {
                let v = it.next().ok_or("--config needs an argument")?;
                args.config = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(args)
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    xdpv::log::set_level(args.level);

    // Before anything spawns a thread, and before we try to run foot or grim:
    // D-Bus activation gives us the bus's environment, not the compositor's.
    xdpv::session::ensure();

    if let Err(e) = futures_lite::future::block_on(serve(args.config)) {
        log_error!("fatal: {e}");
        std::process::exit(1);
    }
}

async fn serve(config: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = Arc::new(Config::load(config.as_deref()));
    log_debug!("config: {cfg:?}");

    let screenshot = screenshot::Screenshot::new(cfg.clone());
    screenshot.prune();

    // Holding the connection keeps the name owned; dropping it would release it.
    let _conn = zbus::connection::Builder::session()?
        .name(BUS_NAME)?
        .serve_at(OBJECT_PATH, screenshot)?
        .serve_at(OBJECT_PATH, filechooser::FileChooser::new(cfg.clone()))?
        .serve_at(OBJECT_PATH, appchooser::AppChooser::new(cfg.clone()))?
        .serve_at(OBJECT_PATH, access::Access::new(cfg.clone()))?
        .serve_at(OBJECT_PATH, print::Print::new(cfg.clone()))?
        .build()
        .await?;

    log_info!("serving {BUS_NAME} at {OBJECT_PATH}");
    std::future::pending::<()>().await;
    Ok(())
}
