//! Zalo Desktop adapter.
//!
//! Data root by OS:
//!   macOS   ~/Library/Application Support/ZaloData
//!   Windows %APPDATA%\ZaloData
//!   Linux   ~/.config/ZaloData  (unofficial)
//!
//! Version info comes from `config.json` (`major_version`, `db_version`), which
//! is plain JSON even though the message databases themselves are encrypted.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::{
    collect_media, ChatReader, Contact, Conversation, MediaItem, MediaPage,
};
use crate::error::AppResult;

pub struct ZaloReader;

impl ZaloReader {
    /// Root of the per-conversation media folders.
    fn media_dir(root: &Path) -> PathBuf {
        root.join("media")
    }

    /// The (unencrypted) key/value store holding the contact directory.
    /// macOS keeps it at `<root>/Database/...`; Zalo PC on Windows (when the
    /// data folder was moved, e.g. `F:\Zalo Data`) keeps it under `message\`.
    fn storage_db(root: &Path) -> PathBuf {
        let a = root.join("Database/_production/Storage.db");
        if a.exists() {
            return a;
        }
        root.join("message/Database/_production/Storage.db")
    }

    /// Windows Zalo PC layout: `media/<account>/ZaloDownloads/<kind>/<conv>[_group]/`.
    fn is_pc_layout(root: &Path) -> bool {
        let Ok(rd) = std::fs::read_dir(Self::media_dir(root)) else { return false };
        rd.flatten().any(|e| e.path().join("ZaloDownloads").is_dir())
    }

    /// Sub-folders of `ZaloDownloads` that hold real media (thumbnails/caches skipped).
    const PC_KINDS: [&'static str; 4] = ["picture", "video", "file", "voice"];

    /// All folders belonging to one PC-layout conversation id `<account>-<conv>`.
    fn pc_conv_dirs(root: &Path, id: &str) -> Vec<PathBuf> {
        let Some((acct, conv)) = id.split_once('-') else { return Vec::new() };
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok(acct) || !ok(conv) {
            return Vec::new();
        }
        let base = Self::media_dir(root).join(acct).join("ZaloDownloads");
        Self::PC_KINDS
            .iter()
            .map(|k| base.join(k).join(conv))
            .filter(|p| p.is_dir())
            .collect()
    }

    fn pc_list(root: &Path) -> AppResult<Vec<Conversation>> {
        let contacts = Self::contact_map(root);

        // (account, kind, conv folder) — every leaf to walk.
        let mut jobs: Vec<(String, &'static str, PathBuf)> = Vec::new();
        for acct in std::fs::read_dir(Self::media_dir(root))?.flatten() {
            let acct_name = acct.file_name().to_string_lossy().into_owned();
            let zd = acct.path().join("ZaloDownloads");
            if !zd.is_dir() || !acct_name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            for kind in Self::PC_KINDS {
                let Ok(rd) = std::fs::read_dir(zd.join(kind)) else { continue };
                for conv in rd.flatten() {
                    if conv.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        jobs.push((acct_name.clone(), kind, conv.path()));
                    }
                }
            }
        }

        #[derive(Default, Clone)]
        struct Acc {
            images: u32,
            videos: u32,
            voices: u32,
            files: u32,
            size: u64,
            first: Option<u64>,
            last: Option<u64>,
        }

        // Fast walk: the kind comes from the folder (picture/video/file/voice),
        // size and mtime from directory metadata — no file is opened. Spread
        // over a few threads; the disk is the bottleneck, not the CPU.
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
        let chunk = jobs.len().div_ceil(threads.max(1)).max(1);
        let partials: Vec<HashMap<String, Acc>> = std::thread::scope(|sc| {
            let handles: Vec<_> = jobs
                .chunks(chunk)
                .map(|part| {
                    sc.spawn(move || {
                        let mut map: HashMap<String, Acc> = HashMap::new();
                        for (acct, kind, dir) in part {
                            let conv = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let acc = map.entry(format!("{acct}-{conv}")).or_default();
                            for e in walkdir::WalkDir::new(dir).follow_links(false).into_iter().flatten() {
                                if !e.file_type().is_file() {
                                    continue;
                                }
                                let name = e.file_name().to_string_lossy();
                                if name.starts_with('.') {
                                    continue;
                                }
                                let Ok(md) = e.metadata() else { continue };
                                acc.size += md.len();
                                let t = md
                                    .modified()
                                    .ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs());
                                acc.last = acc.last.max(t);
                                acc.first = match (acc.first, t) {
                                    (Some(a), Some(b)) => Some(a.min(b)),
                                    (a, b) => a.or(b),
                                };
                                match *kind {
                                    "picture" => acc.images += 1,
                                    "video" => acc.videos += 1,
                                    "voice" => acc.voices += 1,
                                    _ => acc.files += 1,
                                }
                            }
                        }
                        map
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });

        let mut merged: HashMap<String, Acc> = HashMap::new();
        for part in partials {
            for (id, a) in part {
                let m = merged.entry(id).or_default();
                m.images += a.images;
                m.videos += a.videos;
                m.voices += a.voices;
                m.files += a.files;
                m.size += a.size;
                m.last = m.last.max(a.last);
                m.first = match (m.first, a.first) {
                    (Some(x), Some(y)) => Some(x.min(y)),
                    (x, y) => x.or(y),
                };
            }
        }

        let mut out = Vec::new();
        for (id, a) in merged {
            if a.size == 0 && a.images + a.videos + a.voices + a.files == 0 {
                continue;
            }
            let conv = id.split_once('-').map(|(_, c)| c).unwrap_or(&id);
            let is_group = conv.ends_with("_group");
            let raw = conv.trim_end_matches("_group");
            let contact = contacts.get(raw);
            let name = contact.map(|c| c.name.clone()).unwrap_or_else(|| {
                if is_group { format!("Nhóm {raw}") } else { format!("Người {raw}") }
            });
            out.push(Conversation {
                id: id.clone(),
                kind: if is_group { "group".into() } else { "direct".into() },
                name,
                avatar_url: contact.and_then(|c| c.avatar_url.clone()),
                image_count: a.images,
                video_count: a.videos,
                voice_count: a.voices,
                file_count: a.files,
                total_size: a.size,
                first_activity: a.first,
                last_activity: a.last,
            });
        }
        // Biggest first: what matters for cleaning up the disk.
        out.sort_by(|a, b| b.total_size.cmp(&a.total_size));
        Ok(out)
    }

    /// Move a conversation's folders back out of `_cho-xoa` (undo of discard).
    pub fn restore(root: &Path, id: &str) -> AppResult<u32> {
        let Some((acct, conv)) = id.split_once('-') else { return Ok(0) };
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok(acct) || !ok(conv) {
            return Ok(0);
        }
        let mut moved = 0;
        for k in Self::PC_KINDS {
            let rel = Path::new(acct).join("ZaloDownloads").join(k).join(conv);
            let src = root.join("_cho-xoa").join(&rel);
            if src.is_dir() {
                let dest = Self::media_dir(root).join(&rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&src, &dest)?;
                moved += 1;
            }
        }
        Ok(moved)
    }

    /// Move every folder of a conversation into `<root>\_cho-xoa\...` (same
    /// drive, so it is an instant rename). Nothing is deleted.
    pub fn discard(root: &Path, id: &str) -> AppResult<u32> {
        let mut moved = 0;
        let media = Self::media_dir(root);
        for d in Self::pc_conv_dirs(root, id) {
            let rel = d.strip_prefix(&media).map_err(|e| crate::error::AppError::Io(e.to_string()))?;
            let dest = root.join("_cho-xoa").join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::rename(&d, &dest)?;
            moved += 1;
        }
        Ok(moved)
    }

    /// Load the `info-cache` table into an id -> (name, avatar, kind) map.
    ///
    /// Keys look like `0_<userId>` (person) or `1_<groupId>` (group); the value
    /// is JSON `{ "zName": "...", "avatar": "https://..." }`. The message
    /// databases are encrypted, but this cache is plain SQLite.
    fn contact_map(root: &Path) -> HashMap<String, Contact> {
        let mut map = HashMap::new();
        let db = Self::storage_db(root);
        if !db.exists() {
            return map;
        }
        let Ok(conn) = Connection::open_with_flags(
            &db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return map;
        };
        let Ok(mut stmt) = conn.prepare("SELECT key, val FROM 'info-cache'") else {
            return map;
        };
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        });
        let Ok(rows) = rows else {
            return map;
        };
        for row in rows.flatten() {
            let (key, val) = row;
            let (kind, id) = match key.split_once('_') {
                Some(("0", id)) => ("direct", id.to_string()),
                Some(("1", id)) => ("group", id.to_string()),
                Some((p, id)) if p.chars().all(|c| c.is_ascii_digit()) => ("group", id.to_string()),
                Some((p, id)) if p.starts_with('g') => ("group", id.to_string()),
                _ => continue,
            };
            // Keep the first (person) entry if an id appears under several prefixes.
            if map.contains_key(&id) {
                continue;
            }
            let parsed: Value = match serde_json::from_str(&val) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let name = parsed
                .get("zName")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            let avatar_url = parsed
                .get("avatar")
                .and_then(|v| v.as_str())
                .filter(|s| s.starts_with("http"))
                .map(|s| s.to_string());
            map.insert(
                id.clone(),
                Contact {
                    id,
                    kind: kind.to_string(),
                    name,
                    avatar_url,
                },
            );
        }
        map
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

impl ChatReader for ZaloReader {
    fn id(&self) -> &'static str {
        "zalo"
    }

    fn display_name(&self) -> &'static str {
        "Zalo Desktop"
    }

    fn candidate_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();

        #[cfg(target_os = "macos")]
        if let Some(h) = home() {
            roots.push(h.join("Library/Application Support/ZaloData"));
        }

        // Explicit override, then an old data folder moved to another drive
        // (e.g. `F:\Zalo Data`), then the default location.
        if let Some(p) = std::env::var_os("KHOZALO_ROOT") {
            roots.push(PathBuf::from(p));
        }

        #[cfg(target_os = "windows")]
        {
            for d in b'C'..=b'Z' {
                for name in ["Zalo Data", "ZaloData"] {
                    roots.push(PathBuf::from(format!("{}:\\{}", d as char, name)));
                }
            }
            if let Some(appdata) = std::env::var_os("APPDATA") {
                roots.push(PathBuf::from(appdata).join("ZaloData"));
            }
        }

        #[cfg(target_os = "linux")]
        if let Some(h) = home() {
            roots.push(h.join(".config/ZaloData"));
        }

        roots
    }

    fn detect_version(&self, root: &Path) -> Option<String> {
        let config = read_config(root)?;
        let major = config.get("major_version").and_then(|v| v.as_i64());
        let build = config.get("current_bu_ver").and_then(|v| v.as_i64());
        match (major, build) {
            (Some(m), Some(b)) => Some(format!("v{m} (build {b})")),
            (Some(m), None) => Some(format!("v{m}")),
            _ => None,
        }
    }

    fn details(&self, root: &Path) -> Vec<(String, String)> {
        let mut details = Vec::new();
        let Some(config) = read_config(root) else {
            return details;
        };

        if let Some(ts) = config.get("zalo_installed").and_then(|v| v.as_i64()) {
            details.push(("Installed".into(), format_epoch_ms(ts)));
        }

        // db_version is a JSON string containing an array of {name, version}.
        if let Some(dbv) = config.get("db_version").and_then(|v| v.as_str()) {
            if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(dbv) {
                let summary: Vec<String> = items
                    .iter()
                    .filter_map(|it| {
                        let name = it.get("name")?.as_str()?;
                        let ver = it.get("version")?.as_i64()?;
                        Some(format!("{name} v{ver}"))
                    })
                    .collect();
                if !summary.is_empty() {
                    details.push(("DB schemas".into(), summary.join(", ")));
                }
            }
        }

        details
    }

    fn load_contacts(&self, root: &Path) -> AppResult<Vec<Contact>> {
        let mut contacts: Vec<Contact> = Self::contact_map(root).into_values().collect();
        contacts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(contacts)
    }

    fn list_conversations(&self, root: &Path) -> AppResult<Vec<Conversation>> {
        if Self::is_pc_layout(root) {
            return Self::pc_list(root);
        }
        let media_dir = Self::media_dir(root);
        if !media_dir.is_dir() {
            return Ok(Vec::new());
        }
        let contacts = Self::contact_map(root);

        // Conversation folders are named by numeric conversation id. Non-numeric
        // folders (temp, update, qos, action, ...) are Zalo internals, skipped.
        let mut conversations = Vec::new();
        for entry in std::fs::read_dir(&media_dir)? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !path.is_dir() || !name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }

            let items = collect_media(&path)?;
            if items.is_empty() {
                continue;
            }

            let (mut images, mut videos, mut voices, mut files) = (0, 0, 0, 0);
            let mut total_size = 0u64;
            let mut last_activity = None;
            for it in &items {
                match it.kind.as_str() {
                    "image" => images += 1,
                    "video" => videos += 1,
                    "voice" => voices += 1,
                    "file" => files += 1,
                    _ => {}
                }
                total_size += it.size;
                last_activity = last_activity.max(it.modified);
            }

            let contact = contacts.get(&name);
            conversations.push(Conversation {
                id: name.clone(),
                kind: contact.map(|c| c.kind.clone()).unwrap_or_else(|| "unknown".into()),
                name: contact.map(|c| c.name.clone()).unwrap_or(name),
                avatar_url: contact.and_then(|c| c.avatar_url.clone()),
                image_count: images,
                video_count: videos,
                voice_count: voices,
                file_count: files,
                total_size,
                first_activity: None,
                last_activity,
            });
        }

        // Newest activity first.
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
        let items = Self::sorted_media(root, conversation_id, kinds)?;
        let total = items.len() as u32;
        let start = (offset as usize).min(items.len());
        let end = (start + limit as usize).min(items.len());
        let page = items[start..end].to_vec();
        Ok(MediaPage { items: page, total, offset, limit })
    }

    fn conversation_all_media(
        &self,
        root: &Path,
        conversation_id: &str,
        kinds: &[String],
    ) -> AppResult<Vec<MediaItem>> {
        Self::sorted_media(root, conversation_id, kinds)
    }
}

impl ZaloReader {
    /// Collect a conversation's media, filtered by kind and sorted newest-first.
    /// Shared by the paged and "load all" entry points. Items carry mtime, which
    /// the frontend buckets into year/month for the time filter.
    fn sorted_media(
        root: &Path,
        conversation_id: &str,
        kinds: &[String],
    ) -> AppResult<Vec<MediaItem>> {
        if Self::is_pc_layout(root) {
            let mut items = Vec::new();
            for d in Self::pc_conv_dirs(root, conversation_id) {
                items.extend(collect_media(&d)?.into_iter().filter(|it| {
                    if it.kind == "sticker" && !kinds.iter().any(|k| k == "sticker") {
                        return false;
                    }
                    kinds.is_empty() || kinds.iter().any(|k| k == &it.kind)
                }));
            }
            items.sort_by(|a, b| b.modified.cmp(&a.modified));
            return Ok(items);
        }
        // Reject anything that isn't a plain numeric id (defense in depth: this
        // becomes a path segment).
        if conversation_id.is_empty() || !conversation_id.chars().all(|c| c.is_ascii_digit()) {
            return Ok(Vec::new());
        }
        let conv_dir = Self::media_dir(root).join(conversation_id);
        if !conv_dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut items: Vec<MediaItem> = collect_media(&conv_dir)?
            .into_iter()
            .filter(|it| {
                // Stickers are excluded from the timeline unless explicitly asked.
                if it.kind == "sticker" && !kinds.iter().any(|k| k == "sticker") {
                    return false;
                }
                kinds.is_empty() || kinds.iter().any(|k| k == &it.kind)
            })
            .collect();

        // Newest first by mtime.
        items.sort_by(|a, b| b.modified.cmp(&a.modified));
        Ok(items)
    }
}

fn read_config(root: &Path) -> Option<Value> {
    let path = root.join("config.json");
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn format_epoch_ms(ms: i64) -> String {
    // Avoid pulling a date crate: report seconds since epoch plainly.
    let secs = ms / 1000;
    format!("{secs} (unix seconds)")
}

#[cfg(test)]
mod pc_tests {
    use super::*;

    #[test]
    fn pc_layout_lists_and_discards() {
        let root = std::env::temp_dir().join(format!("khozalo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("media/1507/ZaloDownloads/picture/5751_group");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("a.jpg"), [0xFFu8, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0]).unwrap();
        let v = root.join("media/1507/ZaloDownloads/video/5751_group");
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(v.join("123"), b"\0\0\0\x18ftypmp42\0\0\0\0").unwrap();
        let q = root.join("media/1507/ZaloDownloads/picture/888");
        std::fs::create_dir_all(&q).unwrap();
        std::fs::write(q.join("b.jpg"), [0xFFu8, 0xD8, 0xFF, 0xE0, 0, 0]).unwrap();

        assert!(ZaloReader::is_pc_layout(&root));
        let list = ZaloReader.list_conversations(&root).unwrap();
        assert_eq!(list.len(), 2, "{list:?}");
        let g = list.iter().find(|c| c.id == "1507-5751_group").unwrap();
        assert_eq!(g.kind, "group");
        let media = ZaloReader.conversation_all_media(&root, "1507-5751_group", &[]).unwrap();
        assert_eq!(media.len(), 2, "{media:?}");
        assert!(ZaloReader.conversation_all_media(&root, "1507-..\\x", &[]).unwrap().is_empty());

        assert_eq!(ZaloReader::discard(&root, "1507-5751_group").unwrap(), 2);
        assert!(root.join("_cho-xoa/1507/ZaloDownloads/picture/5751_group/a.jpg").exists());
        assert_eq!(ZaloReader.list_conversations(&root).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
