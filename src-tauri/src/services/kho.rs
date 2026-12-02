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
    cache_root.join(format!("ds-{}-{key}.json", env!("CARGO_PKG_VERSION")))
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

// ---- Chép từ Zalo đang dùng, nhắc xuất dữ liệu, lịch chạy hằng ngày ---------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    /// Lần cuối người dùng báo đã "Xuất dữ liệu" trong Zalo (unix giây).
    #[serde(default)]
    pub last_export: u64,
    /// Lần chép gần nhất (unix giây) và kết quả.
    #[serde(default)]
    pub last_sync: u64,
    #[serde(default)]
    pub last_sync_result: Option<crate::reader::zalo::SyncSummary>,
}

fn meta_path(root: &Path) -> PathBuf {
    root.join("_kho-zalo-cu-meta.json")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn load_meta(root: &Path) -> Meta {
    let mut m: Meta = std::fs::read(meta_path(root))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if m.last_export == 0 {
        // Lần đầu: coi như vừa xuất (bản xuất 02/12/2026), nhắc lại sau 30 ngày.
        m.last_export = now_secs();
        let _ = save_meta(root, &m);
    }
    m
}

fn save_meta(root: &Path, m: &Meta) -> AppResult<()> {
    let data = serde_json::to_vec_pretty(m).map_err(|e| crate::error::AppError::Io(e.to_string()))?;
    std::fs::write(meta_path(root), data)?;
    Ok(())
}

pub fn mark_exported(root: &Path) -> AppResult<Meta> {
    let mut m = load_meta(root);
    m.last_export = now_secs();
    save_meta(root, &m)?;
    Ok(m)
}

/// Chép ảnh/video/tệp mới từ Zalo đang dùng sang kho và ghi nhật ký.
pub fn run_sync(root: &Path) -> crate::reader::zalo::SyncSummary {
    let skip: std::collections::HashSet<String> = load_marks(root)
        .into_iter()
        .filter(|(_, m)| m.status == "bo" || m.status == "daxoa")
        .map(|(id, _)| id)
        .collect();
    let sum = crate::reader::zalo::ZaloReader::sync(root, &skip);
    let mut m = load_meta(root);
    m.last_sync = now_secs();
    m.last_sync_result = Some(sum.clone());
    let _ = save_meta(root, &m);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("_kho-zalo-cu-nhatky.txt"))
    {
        let _ = writeln!(
            f,
            "{} chép {} tệp ({} byte), đã có {}, lỗi {}, nguồn {:?}, ghi chú {:?}",
            m.last_sync, sum.copied, sum.bytes, sum.skipped, sum.failed, sum.sources, sum.notes
        );
    }
    sum
}

const TASK_NAME: &str = "KhoZaloCu-ChepHangNgay";

/// Lịch Windows (Task Scheduler) chạy `my-zalo.exe --chep` mỗi ngày.
pub fn schedule_status() -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        return std::process::Command::new("schtasks")
            .args(["/Query", "/TN", TASK_NAME])
            .creation_flags(0x0800_0000)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    }
    #[allow(unreachable_code)]
    false
}

pub fn schedule_set(enable: bool) -> AppResult<bool> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("schtasks");
        if enable {
            let exe = std::env::current_exe()?;
            cmd.args(["/Create", "/F", "/SC", "DAILY", "/ST", "12:15", "/TN", TASK_NAME, "/TR"])
                .arg(format!("\"{}\" --chep", exe.display()));
        } else {
            cmd.args(["/Delete", "/F", "/TN", TASK_NAME]);
        }
        let out = cmd.creation_flags(0x0800_0000).output()?;
        if !out.status.success() && enable {
            return Err(crate::error::AppError::Io(String::from_utf8_lossy(&out.stderr).into_owned()));
        }
    }
    let _ = enable;
    Ok(schedule_status())
}
