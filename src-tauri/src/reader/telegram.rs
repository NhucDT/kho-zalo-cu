//! Telegram Desktop adapter (macOS App Store build, `ru.keepcoder.Telegram`).
//!
//! Data root by variant:
//!   App Store:  ~/Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram/appstore
//!   tdesktop:   ~/Library/Application Support/Telegram Desktop/tdata  (media encrypted)
//!
//! Unlike Zalo, Telegram does NOT group media per conversation and exposes no
//! plaintext contact directory — the chat↔media mapping and names live inside
//! the encrypted Postbox database (`account-<id>/postbox/db/db_sqlite`, which has
//! a SQLite header but encrypted pages). What IS readable is the flat media pool
//! at `account-<id>/postbox/media/`, where downloaded photos/videos/voice are
//! stored unencrypted, named by cloud-file id.
//!
//! So each account is surfaced as a single **merged media library** (one
//! synthetic conversation), which the shared timeline + year/month filter then
//! renders exactly like a Zalo conversation.

use std::io::Read;
use std::path::{Path, PathBuf};

use super::{Contact, Conversation, MediaItem, MediaKind, MediaPage};
use crate::error::AppResult;

pub struct TelegramReader;

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

impl TelegramReader {
    /// `(account_id, account_dir)` for every account under the root that has a
    /// readable media pool. Account folders are named `account-<numericId>`.
    fn accounts(root: &Path) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(root) else {
            return out;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_prefix("account-") else {
                continue;
            };
            if !id.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let dir = entry.path();
            if dir.join("postbox/media").is_dir() {
                out.push((id.to_string(), dir));
            }
        }
        // Stable order for consistent conversation numbering.
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn media_dir(account_dir: &Path) -> PathBuf {
        account_dir.join("postbox/media")
    }

    /// Scan an account's flat media pool, classifying each *complete* file by
    /// its magic bytes (filenames are extensionless). Incomplete downloads
    /// (`*_partial*`) and sidecars (`*.meta`) are skipped.
    fn scan_media(account_dir: &Path) -> AppResult<Vec<MediaItem>> {
        let dir = Self::media_dir(account_dir);
        let mut items = Vec::new();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(items);
        };
        for entry in entries.flatten() {
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if !ft.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || name.ends_with(".meta")
                || name.contains("_partial")
            {
                continue;
            }
            let path = entry.path();
            let Some(kind) = detect_kind(&path) else {
                continue; // stickers (.tgs), app-icon caches, unknown blobs
            };
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if size == 0 {
                continue;
            }
            items.push(MediaItem {
                path: path.to_string_lossy().into_owned(),
                file_name: name,
                kind: kind.as_str().to_string(),
                size,
                modified: super::mtime_secs(&path),
                extension: None,
            });
        }
        items.sort_by(|a, b| b.modified.cmp(&a.modified));
        Ok(items)
    }

    /// Media for one account id, filtered by kind (empty = all) and sorted.
    fn media_items(root: &Path, account_id: &str, kinds: &[String]) -> AppResult<Vec<MediaItem>> {
        if account_id.is_empty() || !account_id.chars().all(|c| c.is_ascii_digit()) {
            return Ok(Vec::new());
        }
        let Some((_, dir)) = Self::accounts(root).into_iter().find(|(id, _)| id == account_id) else {
            return Ok(Vec::new());
        };
        let mut items = Self::scan_media(&dir)?;
        if !kinds.is_empty() {
            items.retain(|it| kinds.iter().any(|k| k == &it.kind));
        }
        Ok(items)
    }
}

impl super::ChatReader for TelegramReader {
    fn id(&self) -> &'static str {
        "telegram"
    }

    fn display_name(&self) -> &'static str {
        "Telegram Desktop"
    }

    fn candidate_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(h) = home() {
            // App Store build (what stores a readable media pool).
            roots.push(h.join(
                "Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram/appstore",
            ));
            // Cross-platform tdesktop (media there is encrypted; listed so the
            // app can still detect an install even if it can't read media).
            roots.push(h.join("Library/Application Support/Telegram Desktop/tdata"));
        }
        roots
    }

    fn detect_version(&self, _root: &Path) -> Option<String> {
        None
    }

    fn details(&self, root: &Path) -> Vec<(String, String)> {
        // Cheap facts only (this runs in the source picker). No magic sniffing.
        let accounts = Self::accounts(root);
        let mut details = vec![("Số tài khoản".into(), accounts.len().to_string())];
        let raw: usize = accounts
            .iter()
            .filter_map(|(_, dir)| std::fs::read_dir(Self::media_dir(dir)).ok())
            .map(|rd| rd.count())
            .sum();
        if raw > 0 {
            details.push(("Kho media (thô)".into(), format!("~{raw} tệp")));
        }
        details.push((
            "Lưu ý".into(),
            "CSDL tin nhắn được mã hóa; chỉ đọc được media đã tải".into(),
        ));
        details
    }

    fn load_contacts(&self, _root: &Path) -> AppResult<Vec<Contact>> {
        // Contact names live in the encrypted Postbox — not available.
        Ok(Vec::new())
    }

    fn list_conversations(&self, root: &Path) -> AppResult<Vec<Conversation>> {
        let accounts = Self::accounts(root);
        let multi = accounts.len() > 1;
        let mut conversations = Vec::new();

        for (id, dir) in accounts {
            let items = Self::scan_media(&dir)?;
            if items.is_empty() {
                continue;
            }
            let (mut images, mut videos, mut voices) = (0u32, 0u32, 0u32);
            let mut total_size = 0u64;
            let mut last_activity = None;
            for it in &items {
                match it.kind.as_str() {
                    "image" => images += 1,
                    "video" => videos += 1,
                    "voice" => voices += 1,
                    _ => {}
                }
                total_size += it.size;
                last_activity = last_activity.max(it.modified);
            }

            let name = if multi {
                // Disambiguate by the last 6 digits of the account id.
                let tail = id.chars().rev().take(6).collect::<String>().chars().rev().collect::<String>();
                format!("Thư viện Telegram · …{tail}")
            } else {
                "Thư viện Telegram".to_string()
            };

            conversations.push(Conversation {
                id,
                kind: "library".to_string(),
                name,
                avatar_url: None,
                image_count: images,
                video_count: videos,
                voice_count: voices,
                file_count: 0,
                total_size,
                first_activity: None,
                last_activity,
            });
        }

        conversations.sort_by(|a, b| b.last_activity.cmp(&a.last_activity));
        Ok(conversations)
    }

    fn conversation_media(
        &self,
        root: &Path,
        conversation_id: &str,
        kinds: &[String],
        offset: u32,
        limit: u32,
    ) -> AppResult<MediaPage> {
        let items = Self::media_items(root, conversation_id, kinds)?;
        let total = items.len() as u32;
        let start = (offset as usize).min(items.len());
        let end = (start + limit as usize).min(items.len());
        Ok(MediaPage {
            items: items[start..end].to_vec(),
            total,
            offset,
            limit,
        })
    }

    fn conversation_all_media(
        &self,
        root: &Path,
        conversation_id: &str,
        kinds: &[String],
    ) -> AppResult<Vec<MediaItem>> {
        Self::media_items(root, conversation_id, kinds)
    }
}

/// Classify a Telegram media file by magic bytes. Returns `None` for anything
/// that isn't a viewable photo/video/voice (lottie stickers, icon caches, etc.),
/// so the merged library stays a clean photo/video/audio gallery.
fn detect_kind(path: &Path) -> Option<MediaKind> {
    let mut head = [0u8; 12];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let head = &head[..n];

    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return Some(MediaKind::Video);
    }
    match head {
        [0xff, 0xd8, 0xff, ..] => return Some(MediaKind::Image), // JPEG
        [0x89, b'P', b'N', b'G', ..] => return Some(MediaKind::Image),
        [b'G', b'I', b'F', b'8', ..] => return Some(MediaKind::Image),
        [b'O', b'g', b'g', b'S', ..] => return Some(MediaKind::Voice), // ogg/opus voice
        _ => {}
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" {
        match &head[8..12] {
            b"WEBP" => return Some(MediaKind::Image),
            b"AVI " => return Some(MediaKind::Video),
            _ => {}
        }
    }
    None
}
