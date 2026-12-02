//! Application state and the read-only path guard.
//!
//! The single most important security invariant of this app: every path that
//! reaches a filesystem/database/media command must resolve to a location
//! *inside* the currently selected source's root (e.g. ZaloData, or Telegram's
//! group container). This enforces "least privilege" — the frontend cannot ask
//! the backend to read arbitrary files on disk.
//!
//! Exactly one source is active at a time. Selecting a source *replaces* the
//! current one, so switching from Zalo to Telegram both re-points the read guard
//! and lets `active_source` resolve the right reader.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::error::{AppError, AppResult};

#[derive(Clone)]
pub struct CurrentSource {
    pub id: String,
    /// Canonicalized data root; the only directory reads are allowed under.
    pub root: PathBuf,
}

#[derive(Default)]
pub struct AppState {
    current: Mutex<Option<CurrentSource>>,
    /// Extra read-only roots (the live Zalo data folders) — readable, never written.
    extras: Mutex<Vec<PathBuf>>,
}

impl AppState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Make `id`/`root` the active source, replacing any previous selection.
    pub fn set_current(&self, id: String, root: PathBuf) {
        let canonical = root.canonicalize().unwrap_or(root);
        *self.current.lock().unwrap() = Some(CurrentSource { id, root: canonical });
    }

    /// Replace the extra read-only roots.
    pub fn set_extras(&self, roots: Vec<PathBuf>) {
        *self.extras.lock().unwrap() =
            roots.into_iter().map(|r| r.canonicalize().unwrap_or(r)).collect();
    }

    /// The active source, if one has been selected.
    pub fn current(&self) -> Option<CurrentSource> {
        self.current.lock().unwrap().clone()
    }

    /// Roots currently readable (0 or 1) — used by the `allowed_roots` command.
    pub fn allowed_roots(&self) -> Vec<PathBuf> {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| vec![c.root.clone()])
            .unwrap_or_default()
    }

    /// Validate a caller-supplied path and return its canonical form.
    ///
    /// Rejects anything that does not resolve inside the active source root.
    /// Symlinks are resolved via `canonicalize`, so a symlink pointing outside
    /// the root cannot be used to escape the sandbox.
    pub fn ensure_allowed(&self, path: impl AsRef<Path>) -> AppResult<PathBuf> {
        let raw = path.as_ref();
        let canonical = raw
            .canonicalize()
            .map_err(|_| AppError::NotFound(raw.display().to_string()))?;

        let guard = self.current.lock().unwrap();
        let Some(current) = guard.as_ref() else {
            return Err(AppError::NoSource);
        };
        if canonical.starts_with(&current.root)
            || self.extras.lock().unwrap().iter().any(|r| canonical.starts_with(r))
        {
            Ok(canonical)
        } else {
            Err(AppError::AccessDenied(raw.display().to_string()))
        }
    }
}
