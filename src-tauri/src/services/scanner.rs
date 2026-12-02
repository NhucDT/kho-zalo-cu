//! Filesystem scanning: single-level listing (for lazy tree expansion),
//! bounded recursive trees, and aggregate statistics.
//!
//! All functions are synchronous and meant to be called from within
//! `tauri::async_runtime::spawn_blocking` so they never block the UI thread.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use walkdir::WalkDir;

use super::classify::classify;
use crate::error::AppResult;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    /// Modification time as seconds since the Unix epoch, if available.
    pub modified: Option<u64>,
    pub category: String,
    pub extension: Option<String>,
}

impl FileEntry {
    fn from_path(path: &Path) -> AppResult<Self> {
        let meta = std::fs::symlink_metadata(path)?;
        let is_symlink = meta.file_type().is_symlink();
        // Follow the link for directory/size semantics but report the flag.
        let target_meta = std::fs::metadata(path).ok();
        let is_dir = target_meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);

        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());

        Ok(FileEntry {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            path: path.to_string_lossy().into_owned(),
            is_dir,
            is_symlink,
            size: if is_dir {
                0
            } else {
                target_meta.as_ref().map(|m| m.len()).unwrap_or(0)
            },
            modified,
            category: classify(path, is_dir).as_str().to_string(),
            extension: path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase()),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeNode {
    #[serde(flatten)]
    pub entry: FileEntry,
    pub children: Vec<TreeNode>,
    /// True when recursion stopped here because the depth limit was reached.
    pub truncated: bool,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryStat {
    pub count: u64,
    pub size: u64,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStats {
    pub root: String,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_size: u64,
    /// category name -> {count, size}
    pub by_category: BTreeMap<String, CategoryStat>,
}

/// List the immediate children of a directory (dirs first, then alphabetical).
/// This is the primitive the UI uses for lazy tree expansion.
pub fn list_dir(dir: &Path) -> AppResult<Vec<FileEntry>> {
    let mut entries = Vec::new();
    for dent in std::fs::read_dir(dir)? {
        let dent = match dent {
            Ok(d) => d,
            Err(_) => continue, // skip entries we cannot stat
        };
        if let Ok(entry) = FileEntry::from_path(&dent.path()) {
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()),
    });
    Ok(entries)
}

/// Build a recursive tree up to `max_depth` levels (0 = only the root node).
pub fn scan_tree(root: &Path, max_depth: usize) -> AppResult<TreeNode> {
    build_node(root, 0, max_depth)
}

fn build_node(path: &Path, depth: usize, max_depth: usize) -> AppResult<TreeNode> {
    let entry = FileEntry::from_path(path)?;
    let mut children = Vec::new();
    let mut truncated = false;

    if entry.is_dir && !entry.is_symlink {
        if depth >= max_depth {
            // There is more below, but we stop to keep responses lazy/bounded.
            if std::fs::read_dir(path).map(|mut r| r.next().is_some()).unwrap_or(false) {
                truncated = true;
            }
        } else {
            for child in list_dir(path)? {
                if let Ok(node) = build_node(Path::new(&child.path), depth + 1, max_depth) {
                    children.push(node);
                }
            }
        }
    }

    Ok(TreeNode { entry, children, truncated })
}

/// Walk the whole tree and aggregate counts/sizes per category. Symlinks are
/// not followed to avoid cycles and to keep the numbers about on-disk data.
pub fn stats(root: &Path) -> AppResult<ScanStats> {
    let mut stats = ScanStats {
        root: root.to_string_lossy().into_owned(),
        ..Default::default()
    };

    for dent in WalkDir::new(root).follow_links(false).into_iter().filter_map(|e| e.ok()) {
        let path = dent.path();
        let ft = dent.file_type();
        if ft.is_dir() {
            stats.total_dirs += 1;
            continue;
        }
        if ft.is_symlink() {
            continue;
        }
        let size = dent.metadata().map(|m| m.len()).unwrap_or(0);
        let category = classify(path, false);
        stats.total_files += 1;
        stats.total_size += size;
        let bucket = stats
            .by_category
            .entry(category.as_str().to_string())
            .or_default();
        bucket.count += 1;
        bucket.size += size;
    }

    Ok(stats)
}
