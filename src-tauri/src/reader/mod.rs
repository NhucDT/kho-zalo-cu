//! Pluggable data-source adapters.
//!
//! Every supported desktop chat app implements [`ChatReader`]. The rest of the
//! app talks to sources only through this trait and the unified [`SourceInfo`]
//! model, so adding Telegram/Discord/WhatsApp later means adding one module
//! here — no changes to the command or UI layers.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::error::AppResult;

pub mod telegram;
pub mod zalo;

/// A detected (or detectable) data source on this machine.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    /// Stable id, e.g. "zalo".
    pub id: String,
    pub display_name: String,
    /// Absolute path to the data root, if found.
    pub root: Option<String>,
    pub installed: bool,
    /// Human-readable version string if it could be determined.
    pub version: Option<String>,
    /// Free-form key/value facts surfaced in the UI (e.g. db schema versions).
    pub details: Vec<(String, String)>,
}

// ---- Unified chat model (shared by all readers) ---------------------------

/// A person or group known to the source.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    /// Raw id (without the reader's type prefix).
    pub id: String,
    /// "direct" (person) or "group".
    pub kind: String,
    pub name: String,
    /// Remote avatar URL if known (not downloaded here).
    pub avatar_url: Option<String>,
}

/// A conversation the user has media/history for on this machine.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub kind: String,
    /// Resolved display name, or the raw id when it can't be resolved.
    pub name: String,
    pub avatar_url: Option<String>,
    pub image_count: u32,
    pub video_count: u32,
    pub voice_count: u32,
    pub file_count: u32,
    pub total_size: u64,
    /// Oldest media mtime (unix seconds) — with `last_activity` gives the span.
    #[serde(default)]
    pub first_activity: Option<u64>,
    /// Most recent media mtime (unix seconds) — approximates last activity.
    pub last_activity: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaKind {
    Image,
    Video,
    Voice,
    File,
    Sticker,
}

impl MediaKind {
    fn as_str(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Video => "video",
            MediaKind::Voice => "voice",
            MediaKind::File => "file",
            MediaKind::Sticker => "sticker",
        }
    }
}

/// One media item in a conversation timeline.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub path: String,
    pub file_name: String,
    pub kind: String,
    pub size: u64,
    /// mtime as unix seconds; used for chronological ordering.
    pub modified: Option<u64>,
    pub extension: Option<String>,
}

/// One page of a conversation's media, newest first.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaPage {
    pub items: Vec<MediaItem>,
    pub total: u32,
    pub offset: u32,
    pub limit: u32,
}

/// Classify a media file by the sub-folder it lives in and its extension.
/// This mirrors Zalo's ZaloDownloads layout but is generic enough to reuse.
///
/// `None` means "not media": the item never reaches a timeline. The smoke
/// example asserts nothing image- or video-shaped ever ends up here.
pub fn classify_media(path: &Path) -> Option<MediaKind> {
    let hint = path.to_string_lossy().to_ascii_lowercase().replace('\\', "/");
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());

    // Skip sidecar/metadata files.
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if name.starts_with('.') || name.ends_with(".rescache") {
            return None;
        }
    }

    // Never treat obvious config/metadata sidecars as media, even when they sit
    // inside a media sub-folder (Zalo drops JSON manifests next to files).
    if matches!(
        ext.as_deref(),
        Some("json" | "txt" | "log" | "xml" | "meta" | "module" | "zlog" | "zsys" | "ini")
    ) {
        return None;
    }

    if hint.contains("/sticker/") {
        return Some(MediaKind::Sticker);
    }
    if hint.contains("/voice/") {
        return Some(MediaKind::Voice);
    }
    if hint.contains("/video/") {
        return Some(MediaKind::Video);
    }

    match ext.as_deref() {
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "jxl" | "heic" | "avif") => {
            Some(MediaKind::Image)
        }
        Some("mp4" | "mov" | "mkv" | "webm" | "m4v") => Some(MediaKind::Video),
        Some("aac" | "m4a" | "amr" | "opus" | "mp3" | "wav" | "ogg") => Some(MediaKind::Voice),
        // Files stored under a picture/thumb folder but with no extension are
        // still images in Zalo's cache. The cache rule is deliberately narrow:
        // a bare `/cache/` would also match Chromium's `Cache/`, `Code Cache/`
        // and `GPUCache/`, which hold ~22k HTTP blobs that are not images.
        None if hint.contains("/picture/") || hint.contains("/zalodownloads/cache/") => {
            Some(MediaKind::Image)
        }
        // Attachments: *every* entry Zalo writes under `file/` is extensionless
        // (the name is a hash), so this has to match with and without one —
        // otherwise the "Tệp" filter is permanently empty.
        _ if hint.contains("/file/") => Some(MediaKind::File),
        _ => None,
    }
}

fn mtime_secs(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// The item's type label. Zalo names videos, voice notes and attachments after
/// numeric ids or hashes with **no extension at all**, so when the name has
/// nothing to offer we read the file's signature instead — that's what lets an
/// attachment tile say "PDF" rather than nothing.
fn extension_of(path: &Path) -> Option<String> {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        return Some(ext.to_ascii_lowercase());
    }
    match crate::services::sniff::ext(path) {
        // Unrecognized: better to show no label than a meaningless one.
        "bin" => None,
        ext => Some(ext.to_string()),
    }
}

/// Walk a single conversation's media directory and collect classified items.
/// Symlinks are not followed. Sticker items are excluded from timelines by the
/// caller when appropriate.
pub(crate) fn collect_media(conv_dir: &Path) -> AppResult<Vec<MediaItem>> {
    let mut items = Vec::new();
    for entry in walkdir::WalkDir::new(conv_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(kind) = classify_media(path) else {
            continue;
        };
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        items.push(MediaItem {
            path: path.to_string_lossy().into_owned(),
            file_name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            kind: kind.as_str().to_string(),
            size,
            modified: mtime_secs(path),
            extension: extension_of(path),
        });
    }
    Ok(items)
}

pub trait ChatReader: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;

    /// Candidate data-root locations for the current OS, most-likely first.
    fn candidate_roots(&self) -> Vec<PathBuf>;

    /// Best-effort version detection from files under `root`.
    fn detect_version(&self, root: &Path) -> Option<String>;

    /// Extra facts to display for a detected root.
    fn details(&self, _root: &Path) -> Vec<(String, String)> {
        Vec::new()
    }

    // ---- Chat model (default: unsupported / empty) ------------------------

    /// The contact directory (people + groups) known to this source.
    fn load_contacts(&self, _root: &Path) -> AppResult<Vec<Contact>> {
        Ok(Vec::new())
    }

    /// Conversations that have local media/history, newest activity first.
    fn list_conversations(&self, _root: &Path) -> AppResult<Vec<Conversation>> {
        Ok(Vec::new())
    }

    /// A page of a conversation's media timeline (newest first). `kinds` filters
    /// by media kind; empty means "all except stickers".
    fn conversation_media(
        &self,
        _root: &Path,
        _conversation_id: &str,
        _kinds: &[String],
        _offset: u32,
        _limit: u32,
    ) -> AppResult<MediaPage> {
        Ok(MediaPage {
            items: Vec::new(),
            total: 0,
            offset: 0,
            limit: 0,
        })
    }

    /// Every media item of a conversation (metadata only, newest first), for
    /// client-side filtering by kind and time period. Media bytes are still
    /// fetched lazily/individually via the `media://` scheme.
    fn conversation_all_media(
        &self,
        _root: &Path,
        _conversation_id: &str,
        _kinds: &[String],
    ) -> AppResult<Vec<MediaItem>> {
        Ok(Vec::new())
    }

    /// Locate the source and build its [`SourceInfo`].
    fn detect(&self) -> SourceInfo {
        let root = self
            .candidate_roots()
            .into_iter()
            .find(|p| p.is_dir());

        match &root {
            Some(path) => SourceInfo {
                id: self.id().to_string(),
                display_name: self.display_name().to_string(),
                root: Some(path.to_string_lossy().into_owned()),
                installed: true,
                version: self.detect_version(path),
                details: self.details(path),
            },
            None => SourceInfo {
                id: self.id().to_string(),
                display_name: self.display_name().to_string(),
                root: None,
                installed: false,
                version: None,
                details: Vec::new(),
            },
        }
    }
}

/// All readers known to the app. Extend this list to support more sources.
pub fn registry() -> Vec<Box<dyn ChatReader>> {
    vec![
        Box::new(zalo::ZaloReader),
    ]
}

/// Look up a reader by id.
pub fn reader_by_id(id: &str) -> Option<Box<dyn ChatReader>> {
    registry().into_iter().find(|r| r.id() == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(path: &str) -> Option<&'static str> {
        classify_media(Path::new(path)).map(|k| k.as_str())
    }

    /// Real shapes taken from a live ZaloData directory.
    #[test]
    fn classifies_zalo_layout() {
        let base = "/Z/media/136434132300481446/ZaloDownloads";
        // Extensionless, classified by the folder they sit in.
        assert_eq!(kind(&format!("{base}/video/7141084732855")), Some("video"));
        assert_eq!(kind(&format!("{base}/voice/7551848820311")), Some("voice"));
        assert_eq!(kind(&format!("{base}/picture/275/z62807.jxl")), Some("image"));
        assert_eq!(kind(&format!("{base}/Cache/82ee6d39.jpg")), Some("image"));
        assert_eq!(kind(&format!("{base}/Cache/group/2e09de30f4547f69")), Some("image"));
        assert_eq!(kind("/Z/media/136/sticker/11978/0dc097.png"), Some("sticker"));
    }

    /// Every entry Zalo writes under `file/` is a bare hash with no extension.
    /// Dropping those left the "Tệp" filter permanently empty.
    #[test]
    fn extensionless_attachments_are_files() {
        let base = "/Z/media/136/ZaloDownloads/file";
        assert_eq!(kind(&format!("{base}/6ba6df3411753bb1f9b2ba6fa81963d6")), Some("file"));
        assert_eq!(kind(&format!("{base}/report.pdf")), Some("file"));
        // fileThumb/ is a *preview* folder, not an attachment folder.
        assert_eq!(kind("/Z/media/136/ZaloDownloads/fileThumb/09b40b19.jpg"), Some("image"));
    }

    /// Chromium's own caches sit next to the media tree and hold ~22k HTTP
    /// blobs. A loose `/cache/` rule would have shown them all as broken tiles.
    #[test]
    fn chromium_caches_are_not_pictures() {
        assert_eq!(kind("/Z/Cache/Cache_Data/476ccb14a70cd8f3_0"), None);
        assert_eq!(kind("/Z/Code Cache/js/1a2b3c"), None);
        assert_eq!(kind("/Z/GPUCache/data_1"), None);
    }

    #[test]
    fn skips_sidecars_and_manifests() {
        let base = "/Z/media/136/ZaloDownloads";
        assert_eq!(kind(&format!("{base}/video/.rescache")), None);
        assert_eq!(kind(&format!("{base}/picture/.DS_Store")), None);
        assert_eq!(kind(&format!("{base}/picture/manifest.json")), None);
        assert_eq!(kind("/Z/media/timeonapp.txt"), None);
        // Nothing recognizable and not in a media folder.
        assert_eq!(kind("/Z/media/temp/ed51029bd961107cd20603a1b9dac861"), None);
    }

    #[test]
    fn extension_comes_from_the_name_or_the_bytes() {
        let dir = std::env::temp_dir().join("myzalo_reader_ext");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let named = dir.join("photo.JPG");
        std::fs::write(&named, b"whatever").unwrap();
        assert_eq!(extension_of(&named).as_deref(), Some("jpg"));

        // Extensionless attachment: the label has to come from the signature.
        let pdf = dir.join("6ba6df3411753bb1f9b2ba6fa81963d6");
        std::fs::write(&pdf, b"%PDF-1.7 ...").unwrap();
        assert_eq!(extension_of(&pdf).as_deref(), Some("pdf"));

        let mystery = dir.join("deadbeef");
        std::fs::write(&mystery, b"no signature here").unwrap();
        assert_eq!(extension_of(&mystery), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
