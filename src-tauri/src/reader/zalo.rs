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

    /// Thư mục con (tính từ `ZaloDownloads`) của một cuộc trò chuyện: 4 loại
    /// chính + bộ đệm ảnh `Cache\<id>` (nhóm thì là `Cache\g<id>`).
    fn conv_rel_dirs(conv: &str) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Self::PC_KINDS.iter().map(|k| Path::new(k).join(conv)).collect();
        let cache = match conv.strip_suffix("_group") {
            Some(raw) => format!("g{raw}"),
            None => conv.to_string(),
        };
        v.push(Path::new("Cache").join(cache));
        v
    }

    /// Tên thư mục trong `Cache` → tên cuộc trò chuyện (`g123` → `123_group`).
    fn cache_conv_name(name: &str) -> Option<String> {
        let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        match name.strip_prefix('g') {
            Some(raw) if digits(raw) => Some(format!("{raw}_group")),
            _ if digits(name) => Some(name.to_string()),
            _ => None,
        }
    }

    /// (loại, tên cuộc trò chuyện, thư mục) của mọi cuộc trò chuyện dưới một `ZaloDownloads`.
    fn conv_dirs_under(zd: &Path) -> Vec<(&'static str, String, PathBuf)> {
        let mut out = Vec::new();
        for kind in Self::PC_KINDS {
            let Ok(rd) = std::fs::read_dir(zd.join(kind)) else { continue };
            for e in rd.flatten() {
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    out.push((kind, e.file_name().to_string_lossy().into_owned(), e.path()));
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(zd.join("Cache")) {
            for e in rd.flatten() {
                if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                if let Some(conv) = Self::cache_conv_name(&e.file_name().to_string_lossy()) {
                    out.push(("picture", conv, e.path()));
                }
            }
        }
        out
    }

    /// Id các cuộc trò chuyện có thư mục dưới `base` (`media` hoặc `_cho-xoa`).
    pub fn ids_under(base: &Path) -> std::collections::HashSet<String> {
        let mut ids = std::collections::HashSet::new();
        let Ok(accts) = std::fs::read_dir(base) else { return ids };
        for acct in accts.flatten() {
            let a = acct.file_name().to_string_lossy().into_owned();
            let zd = acct.path().join("ZaloDownloads");
            if zd.is_dir() && a.chars().all(|c| c.is_ascii_digit()) {
                for (_, conv, _) in Self::conv_dirs_under(&zd) {
                    ids.insert(format!("{a}-{conv}"));
                }
            }
        }
        ids
    }

    /// All folders belonging to one PC-layout conversation id `<account>-<conv>`.
    fn pc_conv_dirs(root: &Path, id: &str) -> Vec<PathBuf> {
        let Some((acct, conv)) = id.split_once('-') else { return Vec::new() };
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok(acct) || !ok(conv) {
            return Vec::new();
        }
        let base = Self::media_dir(root).join(acct).join("ZaloDownloads");
        Self::conv_rel_dirs(conv).into_iter().map(|r| base.join(r)).filter(|p| p.is_dir()).collect()
    }

    /// Như `pc_conv_dirs` nhưng tìm trong thư mục chờ xóa — để xem lại mục đã Bỏ.
    fn trash_conv_dirs(root: &Path, id: &str) -> Vec<PathBuf> {
        let Some((acct, conv)) = id.split_once('-') else { return Vec::new() };
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok(acct) || !ok(conv) {
            return Vec::new();
        }
        let base = root.join("_cho-xoa").join(acct).join("ZaloDownloads");
        Self::conv_rel_dirs(conv).into_iter().map(|r| base.join(r)).filter(|p| p.is_dir()).collect()
    }

    fn pc_list(root: &Path) -> AppResult<Vec<Conversation>> {
        let contacts = Self::contact_map(root);

        // (account, kind, conv folder) — every leaf to walk.
        let mut jobs: Vec<(String, &'static str, String, PathBuf)> = Vec::new();
        // Cả thư mục chờ xóa, để mục đã Bỏ vẫn hiện trong danh sách "Đã bỏ".
        for base in [Self::media_dir(root), root.join("_cho-xoa")] {
            let Ok(accts) = std::fs::read_dir(&base) else { continue };
            for acct in accts.flatten() {
                let acct_name = acct.file_name().to_string_lossy().into_owned();
                let zd = acct.path().join("ZaloDownloads");
                if !zd.is_dir() || !acct_name.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                for (kind, conv, dir) in Self::conv_dirs_under(&zd) {
                    jobs.push((acct_name.clone(), kind, conv, dir));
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
                        for (acct, kind, conv, dir) in part {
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
            let contact = contacts.get(&format!("{}{raw}", if is_group { "g:" } else { "u:" }));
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
        for sub in Self::conv_rel_dirs(conv) {
            let rel = Path::new(acct).join("ZaloDownloads").join(sub);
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
        // Kho trước (tên lúc đó), rồi Zalo đang dùng (bổ sung tên còn thiếu, nhất là nhóm).
        Self::read_names(&Self::storage_db(root), &mut map);
        for live in Self::live_roots(root) {
            Self::read_names(&Self::storage_db(&live), &mut map);
        }
        map
    }

    fn read_names(db: &Path, map: &mut HashMap<String, Contact>) {
        if !db.exists() {
            return;
        }
        let Ok(conn) = Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return;
        };
        let Ok(mut stmt) = conn.prepare("SELECT key, val FROM 'info-cache'") else {
            return;
        };
        let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else {
            return;
        };
        for (key, val) in rows.flatten() {
            // "0_<id>" = người. Nhóm: "1_<id>", hoặc id mang tiền tố "g". Các khóa
            // khác bỏ qua để nhóm không bị gán nhầm tên người.
            let Some((prefix, rest)) = key.split_once('_') else { continue };
            let (kind, raw) = match (prefix, rest.strip_prefix('g')) {
                (_, Some(g)) => ("group", g),
                ("0", None) => ("direct", rest),
                ("1", None) => ("group", rest),
                _ => continue,
            };
            if raw.is_empty() || !raw.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let id = format!("{}{raw}", if kind == "group" { "g:" } else { "u:" });
            if map.contains_key(&id) {
                continue;
            }
            let Ok(parsed) = serde_json::from_str::<Value>(&val) else { continue };
            let name = ["zName", "name", "displayName", "dName"]
                .iter()
                .find_map(|k| parsed.get(*k).and_then(|v| v.as_str()))
                .filter(|n| !n.trim().is_empty());
            let Some(name) = name else { continue };
            let avatar_url = parsed
                .get("avatar")
                .and_then(|v| v.as_str())
                .filter(|s| s.starts_with("http"))
                .map(|s| s.to_string());
            map.insert(id, Contact { id: raw.to_string(), kind: kind.to_string(), name: name.to_string(), avatar_url });
        }
    }

    /// Thư mục dữ liệu của Zalo PC đang dùng (khác kho), chỉ để đọc.
    pub fn live_roots(kho: &Path) -> Vec<PathBuf> {
        let kho_c = kho.canonicalize().unwrap_or_else(|_| kho.to_path_buf());
        let mut cands: Vec<PathBuf> = Vec::new();
        if let Some(p) = std::env::var_os("KHOZALO_LIVE") {
            cands.push(PathBuf::from(p));
        }
        for var in ["APPDATA", "LOCALAPPDATA"] {
            if let Some(v) = std::env::var_os(var) {
                cands.push(PathBuf::from(&v).join("ZaloData"));
            }
        }
        let mut out: Vec<PathBuf> = Vec::new();
        for c in cands {
            let Ok(cc) = c.canonicalize() else { continue };
            if cc != kho_c && cc.join("media").is_dir() && !out.contains(&cc) {
                out.push(cc);
            }
        }
        out
    }

    /// Chép thêm ảnh/video/tệp mới từ Zalo đang dùng sang kho. Chỉ chép thêm:
    /// không xóa, không ghi gì vào thư mục Zalo. Bỏ qua cuộc trò chuyện đã Bỏ.
    pub fn sync(kho: &Path, skip: &std::collections::HashSet<String>) -> SyncSummary {
        let mut sum = SyncSummary::default();
        let now = std::time::SystemTime::now();
        for live in Self::live_roots(kho) {
            sum.sources.push(live.to_string_lossy().into_owned());
            if !Self::is_pc_layout(&live) {
                sum.notes.push(format!("Không nhận ra cấu trúc: {} [{}]", live.display(), describe(&live.join("media"), 2)));
                continue;
            }
            let Ok(accts) = std::fs::read_dir(Self::media_dir(&live)) else { continue };
            for acct in accts.flatten() {
                let acct_name = acct.file_name().to_string_lossy().into_owned();
                let zd = acct.path().join("ZaloDownloads");
                if !zd.is_dir() {
                    continue;
                }
                {
                    for (_, conv_name, conv_path) in Self::conv_dirs_under(&zd) {
                        if skip.contains(&format!("{acct_name}-{conv_name}")) {
                            continue;
                        }
                        let Ok(sub) = conv_path.strip_prefix(&zd) else { continue };
                        let dest_dir = Self::media_dir(kho).join(&acct_name).join("ZaloDownloads").join(sub);
                        for e in walkdir::WalkDir::new(&conv_path).follow_links(false).into_iter().flatten() {
                            if !e.file_type().is_file() {
                                continue;
                            }
                            let Ok(md) = e.metadata() else { continue };
                            // Tệp vừa ghi (đang tải dở) thì để lần sau.
                            if let Ok(m) = md.modified() {
                                if now.duration_since(m).map(|d| d.as_secs() < 120).unwrap_or(true) {
                                    continue;
                                }
                            }
                            let Ok(rel) = e.path().strip_prefix(&conv_path) else { continue };
                            let dest = dest_dir.join(rel);
                            if let Ok(dm) = std::fs::metadata(&dest) {
                                if dm.len() == md.len() {
                                    sum.skipped += 1;
                                    continue;
                                }
                            }
                            match copy_keep_time(e.path(), &dest, &md) {
                                Ok(()) => {
                                    sum.copied += 1;
                                    sum.bytes += md.len();
                                }
                                Err(err) => {
                                    sum.failed += 1;
                                    if sum.notes.len() < 5 {
                                        sum.notes.push(format!("{}: {err}", e.path().display()));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        sum
    }

    /// "Lục sâu": các thư mục Zalo không hiện ra (bộ đệm, ảnh thu nhỏ, tệp tạm…)
    /// trong kho và trong Zalo đang dùng. Mỗi thư mục là một mục giả.
    pub fn deep_list(kho: &Path) -> Vec<Conversation> {
        let mut out = Vec::new();
        let mut roots = vec![kho.to_path_buf()];
        roots.extend(Self::live_roots(kho));
        for (ri, root) in roots.iter().enumerate() {
            let label = if ri == 0 { "Kho" } else { "Zalo đang dùng" };
            let Ok(top) = std::fs::read_dir(Self::media_dir(root)) else { continue };
            for ent in top.flatten() {
                if !ent.path().is_dir() {
                    continue;
                }
                let n1 = ent.file_name().to_string_lossy().into_owned();
                let zd = ent.path().join("ZaloDownloads");
                let mut dirs: Vec<(String, PathBuf)> = Vec::new();
                if zd.is_dir() {
                    if let Ok(rd) = std::fs::read_dir(&zd) {
                        for sub in rd.flatten() {
                            let n2 = sub.file_name().to_string_lossy().into_owned();
                            if sub.path().is_dir() && n2 != "Cache" && !Self::PC_KINDS.contains(&n2.as_str()) {
                                dirs.push((format!("{n1}/ZaloDownloads/{n2}"), sub.path()));
                            }
                        }
                    }
                } else if n1 != "sticker" {
                    dirs.push((n1.clone(), ent.path()));
                }
                for (rel, dir) in dirs {
                    let (mut files, mut size, mut first, mut last) = (0u32, 0u64, None::<u64>, None::<u64>);
                    for e in walkdir::WalkDir::new(&dir).follow_links(false).into_iter().flatten() {
                        if !e.file_type().is_file() {
                            continue;
                        }
                        let Ok(md) = e.metadata() else { continue };
                        files += 1;
                        size += md.len();
                        let t = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
                        last = last.max(t);
                        first = match (first, t) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) };
                    }
                    if files == 0 {
                        continue;
                    }
                    let short = rel.rsplit('/').next().unwrap_or(&rel).to_string();
                    out.push(Conversation {
                        id: format!("sau|{ri}|{rel}"),
                        kind: "deep".into(),
                        name: format!("{label} · {short}"),
                        avatar_url: None,
                        image_count: 0,
                        video_count: 0,
                        voice_count: 0,
                        file_count: files,
                        total_size: size,
                        first_activity: first,
                        last_activity: last,
                    });
                }
            }
        }
        out.sort_by(|a, b| b.total_size.cmp(&a.total_size));
        out
    }

    /// Nội dung một thư mục "lục sâu": nhận dạng theo nội dung tệp, không theo tên.
    fn deep_media(kho: &Path, id: &str, kinds: &[String]) -> AppResult<Vec<MediaItem>> {
        let mut parts = id.splitn(3, '|');
        let (_, ri, rel) = (parts.next(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let mut roots = vec![kho.to_path_buf()];
        roots.extend(Self::live_roots(kho));
        let Some(root) = ri.parse::<usize>().ok().and_then(|i| roots.get(i)) else { return Ok(Vec::new()) };
        if rel.is_empty() || rel.split('/').any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.contains(['\\', ':'])) {
            return Ok(Vec::new());
        }
        let dir = rel.split('/').fold(Self::media_dir(root), |p, seg| p.join(seg));
        // Lấy danh sách trước (rẻ), rồi chỉ mở 3000 tệp mới nhất để nhận dạng.
        let mut all: Vec<(PathBuf, u64, Option<u64>)> = Vec::new();
        for e in walkdir::WalkDir::new(&dir).follow_links(false).into_iter().flatten() {
            if !e.file_type().is_file() {
                continue;
            }
            let Ok(md) = e.metadata() else { continue };
            if md.len() < 512 {
                continue;
            }
            let t = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
            all.push((e.into_path(), md.len(), t));
        }
        all.sort_by(|a, b| b.2.cmp(&a.2));
        all.truncate(3000);
        let mut items = Vec::new();
        for (path, size, modified) in all {
            let mime = crate::services::sniff::mime(&path);
            let kind = if mime.starts_with("image/") {
                "image"
            } else if mime.starts_with("video/") {
                "video"
            } else if mime.starts_with("audio/") {
                "voice"
            } else {
                "file"
            };
            if !kinds.is_empty() && !kinds.iter().any(|k| k == kind) {
                continue;
            }
            let ext = crate::services::sniff::ext(&path);
            items.push(MediaItem {
                file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                path: path.to_string_lossy().into_owned(),
                kind: kind.to_string(),
                size,
                modified,
                extension: if ext == "bin" { None } else { Some(ext.to_string()) },
            });
        }
        items.sort_by(|a, b| b.modified.cmp(&a.modified));
        Ok(items)
    }
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSummary {
    pub copied: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub failed: u64,
    pub sources: Vec<String>,
    pub notes: Vec<String>,
}

fn copy_keep_time(src: &Path, dest: &Path, md: &std::fs::Metadata) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".dangchep");
    let tmp = PathBuf::from(tmp);
    std::fs::copy(src, &tmp)?;
    if let Ok(m) = md.modified() {
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&tmp) {
            let _ = f.set_modified(m);
        }
    }
    std::fs::rename(&tmp, dest)
}

/// Tên thư mục con tới `depth` cấp — để ghi nhật ký khi gặp cấu trúc lạ.
fn describe(dir: &Path, depth: usize) -> String {
    let mut names = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten().take(12) {
            let n = e.file_name().to_string_lossy().into_owned();
            if depth > 1 && e.path().is_dir() {
                names.push(format!("{n}({})", describe(&e.path(), depth - 1)));
            } else {
                names.push(n);
            }
        }
    }
    names.join(",")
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
        if conversation_id.starts_with("sau|") {
            return Self::deep_media(root, conversation_id, kinds);
        }
        if Self::is_pc_layout(root) {
            let mut items = Vec::new();
            let mut dirs = Self::pc_conv_dirs(root, conversation_id);
            dirs.extend(Self::trash_conv_dirs(root, conversation_id));
            for d in dirs {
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
        // Mục đã Bỏ vẫn nằm trong danh sách và vẫn xem lại được.
        assert_eq!(ZaloReader.list_conversations(&root).unwrap().len(), 2);
        assert_eq!(ZaloReader.conversation_all_media(&root, "1507-5751_group", &[]).unwrap().len(), 2);
        assert_eq!(ZaloReader::restore(&root, "1507-5751_group").unwrap(), 2);
        assert!(root.join("media/1507/ZaloDownloads/picture/5751_group/a.jpg").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn sync_copies_only_new_and_deep_lists_hidden() {
        let base = std::env::temp_dir().join(format!("khozalo-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let kho = base.join("kho");
        let live = base.join("live");
        let jpg = [0xFFu8, 0xD8, 0xFF, 0xE0].repeat(300);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &jpg).unwrap();
            std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_modified(old).unwrap();
        };
        put(kho.join("media/15/ZaloDownloads/picture/77/a.jpg"));
        put(live.join("media/15/ZaloDownloads/picture/77/a.jpg"));
        put(live.join("media/15/ZaloDownloads/picture/77/b.jpg"));
        put(live.join("media/15/ZaloDownloads/picture/99_group/c.jpg"));
        put(live.join("media/15/ZaloDownloads/richThumb/x"));
        put(live.join("media/15/ZaloDownloads/Cache/g99/hidden"));
        put(live.join("media/15/ZaloDownloads/Cache/77/cached"));
        std::env::set_var("KHOZALO_LIVE", &live);

        let mut skip = std::collections::HashSet::new();
        skip.insert("15-99_group".to_string());
        let s = ZaloReader::sync(&kho, &skip);
        assert_eq!((s.copied, s.skipped, s.failed), (2, 1, 0), "{s:?}");
        assert!(kho.join("media/15/ZaloDownloads/Cache/77/cached").exists());
        assert_eq!(ZaloReader.conversation_all_media(&kho, "15-77", &[]).unwrap().len(), 3);
        assert!(ZaloReader::ids_under(&live.join("media")).contains("15-99_group"));
        assert!(kho.join("media/15/ZaloDownloads/picture/77/b.jpg").exists());
        assert!(!kho.join("media/15/ZaloDownloads/picture/99_group").exists());
        assert_eq!(ZaloReader::sync(&kho, &skip).copied, 0);

        let deep = ZaloReader::deep_list(&kho);
        let d = deep.iter().find(|c| c.id == "sau|1|15/ZaloDownloads/richThumb").expect("thumb listed");
        let items = ZaloReader.conversation_all_media(&kho, &d.id, &[]).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, "image");
        assert!(ZaloReader.conversation_all_media(&kho, "sau|1|../..", &[]).unwrap().is_empty());
        std::env::remove_var("KHOZALO_LIVE");
        let _ = std::fs::remove_dir_all(&base);
    }
}
