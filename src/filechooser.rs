//! `org.freedesktop.impl.portal.FileChooser`, driving yazi in a terminal.
//!
//! Differences from xdg-desktop-portal-termfilechooser, which this replaces:
//!
//! * `SaveFiles` is implemented. termfilechooser omits it, so "save all
//!   attachments"-style flows fail outright.
//! * The picker is spawned as an argv vector, not a string handed to
//!   `system(3)`, so quotes and spaces in paths cannot break the command.
//! * Each request gets its own handoff file rather than a fixed
//!   `/tmp/termfilechooser.portal` that concurrent requests race over.
//! * Cancellation actually kills the picker.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use zbus::interface;
use zbus::zvariant::ObjectPath;
use zbus::Connection;

use xdpv::config::{self, Config};
use xdpv::proc::{self, Cancellable};
use xdpv::uri;
use xdpv::{RESPONSE_CANCELLED, RESPONSE_ERROR, RESPONSE_SUCCESS};

use crate::portal::{self, Options, Response};

pub struct FileChooser {
    cfg: Arc<Config>,
}

impl FileChooser {
    pub fn new(cfg: Arc<Config>) -> Self {
        Self { cfg }
    }

    /// Create the file the picker writes its answer into. `create_new` gives us
    /// uniqueness without a separate existence check.
    fn handoff_file() -> std::io::Result<PathBuf> {
        let dir = config::cache_dir();
        std::fs::create_dir_all(&dir)?;
        loop {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = dir.join(format!("chooser-{stamp}"));
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Run a picker template in a terminal and collect the paths it reports.
    ///
    /// `None` means the user cancelled (or the picker died); an empty `Vec` is
    /// impossible -- it is reported as cancellation too, since a chooser that
    /// selected nothing is a cancelled chooser.
    async fn run_picker(
        &self,
        template: &[String],
        title: &str,
        start: &OsStr,
        cancel: &Cancellable,
    ) -> Option<Vec<PathBuf>> {
        let out = match Self::handoff_file() {
            Ok(p) => p,
            Err(e) => {
                log_error!("filechooser: cannot create handoff file: {e}");
                return None;
            }
        };

        let mut argv = config::subst(&self.cfg.filechooser.terminal, &[("title", OsStr::new(title))]);
        argv.extend(config::subst(
            template,
            &[("out", out.as_os_str()), ("path", start)],
        ));

        let status = proc::status(&argv, cancel).await;
        let selection = std::fs::read(&out).unwrap_or_default();
        let _ = std::fs::remove_file(&out);

        match status {
            Ok(s) if !s.success() => log_debug!("filechooser: picker exited {s}"),
            Err(e) => {
                log_error!("filechooser: cannot run picker: {e}");
                return None;
            }
            _ => {}
        }

        if cancel.is_cancelled() {
            return None;
        }

        let paths: Vec<PathBuf> = selection
            .split(|&b| b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| PathBuf::from(OsString::from_vec(line.to_vec())))
            .collect();

        if paths.is_empty() {
            log_debug!("filechooser: nothing selected");
            return None;
        }
        Some(paths)
    }

    /// Where a save dialog should start, honouring `current_file` (re-saving an
    /// existing document) ahead of `current_folder`, then the configured default.
    fn save_dir(&self, options: &Options) -> PathBuf {
        if let Some(existing) = portal::opt_bytes(options, "current_file") {
            let path = uri::bytes_to_path(&existing);
            if let Some(parent) = path.parent() {
                if parent.is_dir() {
                    return parent.to_path_buf();
                }
            }
        }
        if let Some(folder) = portal::opt_bytes(options, "current_folder") {
            let path = uri::bytes_to_path(&folder);
            if path.is_dir() {
                return path;
            }
        }
        self.cfg.filechooser.default_dir.clone()
    }

    async fn open(&self, title: &str, options: &Options<'_>, cancel: &Cancellable) -> Response {
        let multiple = portal::opt_bool(options, "multiple").unwrap_or(false);
        let directory = portal::opt_bool(options, "directory").unwrap_or(false);

        let start = portal::opt_bytes(options, "current_folder")
            .map(|b| uri::bytes_to_path(&b).into_os_string())
            .unwrap_or_default();

        let template = if directory {
            &self.cfg.filechooser.picker_dir
        } else {
            &self.cfg.filechooser.picker_open
        };
        log_debug!("filechooser: open multiple={multiple} directory={directory}");

        let Some(mut paths) = self.run_picker(template, title, &start, cancel).await else {
            return portal::bare(RESPONSE_CANCELLED);
        };
        if !multiple {
            paths.truncate(1);
        }

        let uris: Vec<String> = paths
            .iter()
            .map(|p| uri::path_to_uri(&canonical(p)))
            .collect();
        log_info!("filechooser: selected {uris:?}");

        (
            RESPONSE_SUCCESS,
            portal::results([("uris", uris)]),
        )
    }

    async fn save_one(&self, title: &str, options: &Options<'_>, cancel: &Cancellable) -> Response {
        let dir = self.save_dir(options);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log_error!("filechooser: cannot create {}: {e}", dir.display());
            return portal::bare(RESPONSE_ERROR);
        }

        let name = portal::opt_string(options, "current_name")
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "untitled".to_owned());
        let placeholder = unique_path(&dir, OsStr::new(&name), &HashSet::new());

        // yazi has no save dialog, so we give the user something to act on:
        // an empty file at the proposed name that they can rename or move.
        if let Err(e) = std::fs::File::create(&placeholder) {
            log_error!("filechooser: cannot create {}: {e}", placeholder.display());
            return portal::bare(RESPONSE_ERROR);
        }
        log_debug!("filechooser: save placeholder {}", placeholder.display());

        let picked = self
            .run_picker(
                &self.cfg.filechooser.picker_save,
                title,
                placeholder.as_os_str(),
                cancel,
            )
            .await;

        let Some(paths) = picked else {
            remove_if_empty(&placeholder);
            return portal::bare(RESPONSE_CANCELLED);
        };
        let chosen = paths.into_iter().next().unwrap();

        // Renaming inside yazi moves the placeholder, so it is usually already
        // gone. If the user instead picked some other file, clean ours up --
        // but only while it is still empty, so we can never destroy real data.
        if chosen != placeholder {
            remove_if_empty(&placeholder);
        }

        let uri = uri::path_to_uri(&chosen);
        log_info!("filechooser: saving to {uri}");
        (RESPONSE_SUCCESS, portal::results([("uris", vec![uri])]))
    }

    async fn save_many(&self, title: &str, options: &Options<'_>, cancel: &Cancellable) -> Response {
        let Some(names) = portal::opt_byte_arrays(options, "files") else {
            log_error!("filechooser: SaveFiles called without a 'files' option");
            return portal::bare(RESPONSE_ERROR);
        };

        let start = portal::opt_bytes(options, "current_folder")
            .map(|b| uri::bytes_to_path(&b))
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| self.cfg.filechooser.default_dir.clone());

        let picked = self
            .run_picker(
                &self.cfg.filechooser.picker_dir,
                title,
                start.as_os_str(),
                cancel,
            )
            .await;

        let Some(paths) = picked else {
            return portal::bare(RESPONSE_CANCELLED);
        };
        let dir = paths.into_iter().next().unwrap();
        if !dir.is_dir() {
            log_error!("filechooser: {} is not a directory", dir.display());
            return portal::bare(RESPONSE_ERROR);
        }

        // Names must come back in the order they were given, with collisions
        // resolved both against the filesystem and against each other.
        let mut taken = HashSet::new();
        let mut uris = Vec::with_capacity(names.len());
        for raw in &names {
            let name = uri::bytes_to_path(raw);
            let Some(base) = name.file_name() else {
                log_error!("filechooser: SaveFiles given a nameless entry");
                return portal::bare(RESPONSE_ERROR);
            };
            let path = unique_path(&dir, base, &taken);
            taken.insert(path.clone());
            uris.push(uri::path_to_uri(&path));
        }

        log_info!("filechooser: saving {} files into {}", uris.len(), dir.display());
        (RESPONSE_SUCCESS, portal::results([("uris", uris)]))
    }
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    async fn open_file(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        title: &str,
        options: Options<'_>,
    ) -> Response {
        log_debug!("filechooser: OpenFile from '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;
        let response = self.open(title, &options, &cancel).await;
        portal::end(conn, &handle).await;
        response
    }

    async fn save_file(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        title: &str,
        options: Options<'_>,
    ) -> Response {
        log_debug!("filechooser: SaveFile from '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;
        let response = self.save_one(title, &options, &cancel).await;
        portal::end(conn, &handle).await;
        response
    }

    async fn save_files(
        &self,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        title: &str,
        options: Options<'_>,
    ) -> Response {
        log_debug!("filechooser: SaveFiles from '{app_id}'");
        let cancel = portal::begin(conn, &handle).await;
        let response = self.save_many(title, &options, &cancel).await;
        portal::end(conn, &handle).await;
        response
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        3
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Delete a placeholder only while it is still empty.
fn remove_if_empty(path: &Path) {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() == 0 => {
            let _ = std::fs::remove_file(path);
        }
        _ => {}
    }
}

/// Split a filename into stem and extension, both as raw bytes. A leading dot
/// belongs to the stem, so `.bashrc` keeps its name instead of becoming `(1)`.
fn split_name(name: &OsStr) -> (Vec<u8>, Vec<u8>) {
    let bytes = name.as_bytes();
    match bytes.iter().rposition(|&b| b == b'.').filter(|&i| i > 0) {
        Some(i) => (bytes[..i].to_vec(), bytes[i..].to_vec()),
        None => (bytes.to_vec(), Vec::new()),
    }
}

/// `dir/name`, or `dir/name (N).ext` if that is taken on disk or already
/// allocated to an earlier file in the same batch.
fn unique_path(dir: &Path, name: &OsStr, taken: &HashSet<PathBuf>) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() && !taken.contains(&candidate) {
        return candidate;
    }

    let (stem, ext) = split_name(name);
    for n in 1u32.. {
        let mut buf = stem.clone();
        buf.extend_from_slice(format!(" ({n})").as_bytes());
        buf.extend_from_slice(&ext);
        let candidate = dir.join(OsString::from_vec(buf));
        if !candidate.exists() && !taken.contains(&candidate) {
            return candidate;
        }
    }
    unreachable!("u32 range is not exhaustible in practice")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names() {
        assert_eq!(split_name(OsStr::new("report.pdf")), (b"report".to_vec(), b".pdf".to_vec()));
        assert_eq!(split_name(OsStr::new("archive.tar.gz")), (b"archive.tar".to_vec(), b".gz".to_vec()));
        assert_eq!(split_name(OsStr::new("README")), (b"README".to_vec(), Vec::new()));
        assert_eq!(split_name(OsStr::new(".bashrc")), (b".bashrc".to_vec(), Vec::new()));
    }

    #[test]
    fn uniquifies_within_a_batch() {
        let dir = Path::new("/nonexistent-dir-for-tests");
        let mut taken = HashSet::new();

        let a = unique_path(dir, OsStr::new("note.txt"), &taken);
        assert_eq!(a, dir.join("note.txt"));
        taken.insert(a);

        let b = unique_path(dir, OsStr::new("note.txt"), &taken);
        assert_eq!(b, dir.join("note (1).txt"));
        taken.insert(b);

        let c = unique_path(dir, OsStr::new("note.txt"), &taken);
        assert_eq!(c, dir.join("note (2).txt"));
    }

    #[test]
    fn uniquifies_extensionless_names() {
        let dir = Path::new("/nonexistent-dir-for-tests");
        let taken = HashSet::from([dir.join("Makefile")]);
        assert_eq!(
            unique_path(dir, OsStr::new("Makefile"), &taken),
            dir.join("Makefile (1)")
        );
    }
}
