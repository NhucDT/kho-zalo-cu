//! Kho Zalo cũ: trạng thái từng cuộc trò chuyện (giữ / đã lưu / đã bỏ / đã xóa),
//! tên tự đặt, bộ nhớ đệm danh sách, và dọn thư mục `_cho-xoa`.
//!
//! Trạng thái lưu cạnh kho (`<root>\_kho-zalo-cu.json`) để không mất khi cài lại app.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::reader::Conversation;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    /// "" (chưa xử lý), "giu", "luu", "bo", "daxoa"
    #[serde(default)]
    pub status: String,
    /// Tên do người dùng đặt (nhóm không có tên).
    #[serde(default)]
    pub name: String,
}

fn marks_path(root: &Path) -> PathBuf {
    root.join("_kho-zalo-cu.json")
}

pub fn load_marks(root: &Path) -> HashMap<String, Mark> {
    std::fs::read(marks_path(root))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_marks(root: &Path, marks: &HashMap<String, Mark>) -> AppResult<()> {
    let tmp = root.join("_kho-zalo-cu.json.tmp");
    let data = serde_json::to_vec_pretty(marks).map_err(|e| crate::error::AppError::Io(e.to_string()))?;
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, marks_path(root))?;
    Ok(())
}

pub fn set_status(root: &Path, id: &str, status: &str) -> AppResult<()> {
    let mut m = load_marks(root);
    m.entry(id.to_string()).or_default().status = status.to_string();
    save_marks(root, &m)
}

pub fn set_name(root: &Path, id: &str, name: &str) -> AppResult<()> {
    let mut m = load_marks(root);
    m.entry(id.to_string()).or_default().name = name.trim().to_string();
    save_marks(root, &m)
}

// ---- Bộ nhớ đệm danh sách --------------------------------------------------

fn cache_file(cache_root: &Path, root: &Path) -> PathBuf {
    let key: String = root
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    cache_root.join(format!("ds-{key}.json"))
}

pub fn read_cache(cache_root: &Path, root: &Path) -> Option<Vec<Conversation>> {
    let b = std::fs::read(cache_file(cache_root, root)).ok()?;
    serde_json::from_slice(&b).ok()
}

pub fn write_cache(cache_root: &Path, root: &Path, list: &[Conversation]) {
    let _ = std::fs::create_dir_all(cache_root);
    if let Ok(b) = serde_json::to_vec(list) {
        let _ = std::fs::write(cache_file(cache_root, root), b);
    }
}

// ---- Thư mục chờ xóa --------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashInfo {
    pub files: u64,
    pub bytes: u64,
    pub path: String,
}

pub fn trash_info(root: &Path) -> TrashInfo {
    let dir = root.join("_cho-xoa");
    let (mut files, mut bytes) = (0u64, 0u64);
    for e in walkdir::WalkDir::new(&dir).follow_links(false).into_iter().flatten() {
        if e.file_type().is_file() {
            files += 1;
            bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    TrashInfo { files, bytes, path: dir.to_string_lossy().into_owned() }
}

/// Xóa hẳn thư mục `_cho-xoa` (không qua Thùng rác) và chuyển các mục "bo"
/// sang "daxoa". Trả về số byte đã giải phóng.
pub fn empty_trash(root: &Path) -> AppResult<TrashInfo> {
    let info = trash_info(root);
    let dir = root.join("_cho-xoa");
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir)?;
    }
    let mut m = load_marks(root);
    for v in m.values_mut() {
        if v.status == "bo" {
            v.status = "daxoa".into();
        }
    }
    save_marks(root, &m)?;
    Ok(info)
}
