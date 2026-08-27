//! Child-process helpers with cancellation.
//!
//! Everything is built as an argv vector and spawned directly -- never handed
//! to a shell. The termfilechooser backend interpolates untrusted paths into a
//! string passed to `system(3)`, which breaks (or worse) on any filename
//! containing a quote, `$` or backtick.

use std::ffi::OsString;
use std::io;
use std::process::{ExitStatus, Output, Stdio};
use std::sync::{Arc, Mutex};

use async_process::Command;
use futures_lite::io::AsyncWriteExt;

/// A cancellation handle shared between a portal request and the child process
/// serving it. `Request.Close()` flips this and kills the child.
#[derive(Clone, Default)]
pub struct Cancellable {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Default)]
struct Inner {
    cancelled: bool,
    pid: Option<u32>,
}

impl Cancellable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.lock().unwrap().cancelled
    }

    /// Mark cancelled and terminate whatever child is currently running.
    pub fn cancel(&self) {
        let pid = {
            let mut inner = self.inner.lock().unwrap();
            inner.cancelled = true;
            inner.pid.take()
        };
        if let Some(pid) = pid {
            log_debug!("proc: cancelling pid {pid}");
            terminate(pid);
        }
    }

    /// Record a running child. Returns `false` if cancellation already
    /// happened, in which case the caller must kill the child it just spawned.
    fn attach(&self, pid: u32) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.cancelled {
            return false;
        }
        inner.pid = Some(pid);
        true
    }

    fn detach(&self) {
        self.inner.lock().unwrap().pid = None;
    }
}

fn terminate(pid: u32) {
    // SAFETY: kill(2) with a pid we spawned; a stale pid at worst returns ESRCH.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

fn build(argv: &[OsString]) -> io::Result<Command> {
    let (exe, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let mut cmd = Command::new(exe);
    cmd.args(args);
    Ok(cmd)
}

/// Run to completion with stdio inherited, returning the exit status.
pub async fn status(argv: &[OsString], cancel: &Cancellable) -> io::Result<ExitStatus> {
    log_trace!("proc: exec {argv:?}");
    let mut child = build(argv)?.stdin(Stdio::null()).spawn()?;

    if !cancel.attach(child.id()) {
        let _ = child.kill();
    }
    let result = child.status().await;
    cancel.detach();
    result
}

/// Run to completion capturing stdout, optionally feeding `stdin_data` in.
pub async fn output(
    argv: &[OsString],
    cancel: &Cancellable,
    stdin_data: Option<&[u8]>,
) -> io::Result<Output> {
    log_trace!("proc: exec {argv:?}");
    let mut cmd = build(argv)?;
    cmd.stdout(Stdio::piped());
    cmd.stdin(if stdin_data.is_some() { Stdio::piped() } else { Stdio::null() });

    let mut child = cmd.spawn()?;

    if !cancel.attach(child.id()) {
        let _ = child.kill();
    }

    if let Some(data) = stdin_data {
        if let Some(mut sink) = child.stdin.take() {
            // A picker that exits before reading everything gives us EPIPE;
            // that is a normal outcome, not a failure of this call.
            if let Err(e) = sink.write_all(data).await {
                log_debug!("proc: writing stdin: {e}");
            }
            let _ = sink.close().await;
        }
    }

    let result = child.output().await;
    cancel.detach();
    result
}

/// Run capturing stdout and return it as a trimmed `String`, or `None` if the
/// command failed or was cancelled. Used for the pickers, where a non-zero exit
/// means "user pressed Escape".
pub async fn output_string(argv: &[OsString], cancel: &Cancellable) -> Option<String> {
    match output(argv, cancel, None).await {
        Ok(out) if out.status.success() => {
            Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        }
        Ok(out) => {
            log_debug!("proc: {:?} exited {}", argv[0], out.status);
            None
        }
        Err(e) => {
            log_error!("proc: {:?} failed to run: {e}", argv[0]);
            None
        }
    }
}

/// Is this executable on `PATH`? Used to decide which screenshot targets to
/// advertise, so we never claim a capability we cannot deliver.
pub fn have(exe: &str) -> bool {
    if exe.contains('/') {
        return std::path::Path::new(exe).is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(exe).is_file())
}
