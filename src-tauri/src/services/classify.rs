//! Classify a file into a coarse category from its path and extension.
//!
//! Categories drive filtering and iconography in the UI. Classification is a
//! best-effort heuristic layered on top of the (undocumented, version-specific)
//! Zalo layout, so it favours path hints first, then falls back to extension.

use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Database,
    Cache,
    Avatar,
    Sticker,
    Download,
    Log,
    Image,
    Video,
    Audio,
    Json,
    Config,
    Binary,
    Other,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Database => "database",
            Category::Cache => "cache",
            Category::Avatar => "avatar",
            Category::Sticker => "sticker",
            Category::Download => "download",
            Category::Log => "log",
            Category::Image => "image",
            Category::Video => "video",
            Category::Audio => "audio",
            Category::Json => "json",
            Category::Config => "config",
            Category::Binary => "binary",
            Category::Other => "other",
        }
    }
}

fn ext_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

/// Lower-cased path string for substring hints ("sticker", "cache", ...).
fn path_hint(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

pub fn classify(path: &Path, is_dir: bool) -> Category {
    let hint = path_hint(path);

    // Path-based hints (strongest signal for Zalo's directory naming).
    if hint.contains("sticker") {
        return Category::Sticker;
    }
    if hint.contains("avatar") {
        return Category::Avatar;
    }
    if hint.contains("zalodownloads") || hint.contains("/downloads") {
        return Category::Download;
    }
    if hint.contains("cache") {
        return Category::Cache;
    }
    if hint.contains("/logs") || hint.ends_with("/logs") {
        return Category::Log;
    }

    if is_dir {
        return Category::Other;
    }

    let ext = ext_of(path);
    match ext.as_deref() {
        Some("db" | "sqlite" | "sqlite3" | "db3" | "ldb") => Category::Database,
        Some("log" | "zlog") => Category::Log,
        Some("json") => Category::Json,
        Some("xml" | "plist" | "ini" | "conf" | "cfg" | "meta") => Category::Config,
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "tiff" | "svg") => {
            Category::Image
        }
        Some("mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v") => Category::Video,
        Some("mp3" | "aac" | "wav" | "ogg" | "m4a" | "amr" | "opus") => Category::Audio,
        Some("bin" | "dat" | "zsys" | "zbin" | "zip" | "gz" | "module") => Category::Binary,
        _ => Category::Other,
    }
}
