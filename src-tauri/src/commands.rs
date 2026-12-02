//! Tauri command handlers — the entire IPC surface the frontend can call.
//!
//! Rules enforced here (not in the service layer):
//!   * Every path argument is validated via `AppState::ensure_allowed` before
//!     any filesystem/database/media access. The frontend cannot read outside
//!     the selected data source.
//!   * Blocking work (walkdir, SQLite, image decode) runs on the blocking pool
//!     via `spawn_blocking`, so the UI thread is never stalled.
//!   * Nothing here opens files for writing.

use std::path::PathBuf;

use tauri::{Manager, State};

use crate::error::{AppError, AppResult};
use crate::reader::{self, Contact, Conversation, MediaItem, MediaPage, SourceInfo};
use crate::services::{kho, binary, database, exporter, media, metadata, scanner, video};
use crate::state::AppState;

/// Resolve the currently-selected source's reader + root, or error.
///
/// The chat commands operate on "the active source", which `select_source`
/// records in `AppState`. Switching sources replaces it, so this always
/// resolves the reader the user is actually viewing.
fn active_source(state: &AppState) -> AppResult<(Box<dyn reader::ChatReader>, PathBuf)> {
    let current = state.current().ok_or(AppError::NoSource)?;
    let reader = reader::reader_by_id(&current.id).ok_or(AppError::NoSource)?;
    Ok((reader, current.root))
}

/// Where generated media (video posters, re-encoded images) is cached.
fn cache_root<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> AppResult<PathBuf> {
    app.path()
        .app_cache_dir()
        .map_err(|e| AppError::Io(format!("no cache directory available: {e}")))
}

/// Run a blocking closure on Tauri's blocking pool and flatten the join error.
async fn blocking<T, F>(f: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> AppResult<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Io(format!("task panicked: {e}")))?
}

// ---- Source detection & selection -----------------------------------------

/// Detect every known source on this machine (installed or not).
#[tauri::command]
pub async fn list_sources() -> AppResult<Vec<SourceInfo>> {
    blocking(|| Ok(reader::registry().iter().map(|r| r.detect()).collect())).await
}

/// Detect a single source by id.
#[tauri::command]
pub async fn detect_source(id: String) -> AppResult<SourceInfo> {
    blocking(move || {
        reader::reader_by_id(&id)
            .map(|r| r.detect())
            .ok_or_else(|| AppError::Unsupported(format!("unknown source: {id}")))
    })
    .await
}

/// Select a source: validates it exists and registers its root as readable.
/// Must be called before any path-based command will succeed.
#[tauri::command]
pub async fn select_source(id: String, state: State<'_, AppState>) -> AppResult<SourceInfo> {
    let info = blocking({
        let id = id.clone();
        move || {
            reader::reader_by_id(&id)
                .map(|r| r.detect())
                .ok_or_else(|| AppError::Unsupported(format!("unknown source: {id}")))
        }
    })
    .await?;

    match &info.root {
        Some(root) => {
            if id == "zalo" {
                state.set_extras(reader::zalo::ZaloReader::live_roots(std::path::Path::new(root)));
            }
            state.set_current(id, PathBuf::from(root));
            Ok(info)
        }
        None => Err(AppError::NotFound(format!("{id} data directory not found"))),
    }
}

/// The directories currently readable (for display/debugging).
#[tauri::command]
pub fn allowed_roots(state: State<'_, AppState>) -> Vec<String> {
    state
        .allowed_roots()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

// ---- Filesystem ------------------------------------------------------------

#[tauri::command]
pub async fn list_dir(
    path: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<scanner::FileEntry>> {
    let dir = state.ensure_allowed(&path)?;
    blocking(move || scanner::list_dir(&dir)).await
}

#[tauri::command]
pub async fn scan_tree(
    path: String,
    max_depth: Option<usize>,
    state: State<'_, AppState>,
) -> AppResult<scanner::TreeNode> {
    let root = state.ensure_allowed(&path)?;
    let depth = max_depth.unwrap_or(2).min(8);
    blocking(move || scanner::scan_tree(&root, depth)).await
}

#[tauri::command]
pub async fn scan_stats(
    path: String,
    state: State<'_, AppState>,
) -> AppResult<scanner::ScanStats> {
    let root = state.ensure_allowed(&path)?;
    blocking(move || scanner::stats(&root)).await
}

// ---- Metadata --------------------------------------------------------------

#[tauri::command]
pub async fn load_metadata(
    path: String,
    state: State<'_, AppState>,
) -> AppResult<metadata::FileMetadata> {
    let target = state.ensure_allowed(&path)?;
    blocking(move || metadata::load_metadata(&target)).await
}

#[tauri::command]
pub async fn analyze_binary(
    path: String,
    state: State<'_, AppState>,
) -> AppResult<binary::BinaryInfo> {
    let target = state.ensure_allowed(&path)?;
    blocking(move || binary::analyze(&target)).await
}

// ---- Database --------------------------------------------------------------

#[tauri::command]
pub async fn db_is_sqlite(path: String, state: State<'_, AppState>) -> AppResult<bool> {
    let target = state.ensure_allowed(&path)?;
    blocking(move || Ok(database::is_sqlite(&target))).await
}

#[tauri::command]
pub async fn db_list_tables(
    path: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<database::TableInfo>> {
    let target = state.ensure_allowed(&path)?;
    blocking(move || database::list_tables(&target)).await
}

#[tauri::command]
pub async fn db_table_schema(
    path: String,
    table: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<database::ColumnInfo>> {
    let target = state.ensure_allowed(&path)?;
    blocking(move || database::table_schema(&target, &table)).await
}

#[tauri::command]
pub async fn db_read_rows(
    path: String,
    table: String,
    limit: Option<i64>,
    offset: Option<i64>,
    state: State<'_, AppState>,
) -> AppResult<database::QueryResult> {
    let target = state.ensure_allowed(&path)?;
    let limit = limit.unwrap_or(100);
    let offset = offset.unwrap_or(0);
    blocking(move || database::read_rows(&target, &table, limit, offset)).await
}

// ---- Media -----------------------------------------------------------------

/// Load an image. Pass `maxDim` to get a downscaled PNG thumbnail; omit it for
/// the full-resolution original.
#[tauri::command]
pub async fn load_image(
    path: String,
    max_dim: Option<u32>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<media::ImageData> {
    let target = state.ensure_allowed(&path)?;
    let cache_root = cache_root(&app)?;
    blocking(move || media::load_image(&crate::services::noise::plain_path(&target, &cache_root), max_dim, &cache_root)).await
}

/// Poster frame for a video as a JPEG data URI, fitted inside `maxEdge` px.
///
/// Frames are extracted out-of-process (ffmpeg) and cached under the app's
/// cache directory, so a conversation only pays the decode cost once. Rejects
/// with `unsupported operation` when ffmpeg isn't installed — the frontend
/// falls back to capturing a frame in the webview.
#[tauri::command]
pub async fn video_thumbnail(
    path: String,
    max_edge: Option<u32>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<video::VideoThumb> {
    let target = state.ensure_allowed(&path)?;
    let cache_root = cache_root(&app)?;
    let max_edge = max_edge.unwrap_or(320);
    blocking(move || video::thumbnail(&crate::services::noise::plain_path(&target, &cache_root), max_edge, &cache_root)).await
}

/// Whether the backend can generate video posters at all (ffmpeg present).
#[tauri::command]
pub async fn video_thumbnails_available() -> AppResult<bool> {
    Ok(video::is_available())
}

// ---- Chat model ------------------------------------------------------------

/// Contact directory (people + groups) of the active source.
#[tauri::command]
pub async fn list_contacts(state: State<'_, AppState>) -> AppResult<Vec<Contact>> {
    let (reader, root) = active_source(&state)?;
    blocking(move || reader.load_contacts(&root)).await
}

/// Conversations that have local media. Served from the on-disk cache when
/// available (instant start); `refresh: true` rescans the disk and updates it.
#[tauri::command]
pub async fn list_conversations<R: tauri::Runtime>(
    refresh: Option<bool>,
    app: tauri::AppHandle<R>,
    state: State<'_, AppState>,
) -> AppResult<Vec<Conversation>> {
    let (reader, root) = active_source(&state)?;
    let cache = cache_root(&app)?;
    blocking(move || {
        // Mục nằm trong thư mục chờ xóa luôn mang trạng thái "Đã bỏ" (kể cả mục
        // bỏ từ các bản trước, khi chưa có ghi trạng thái).
        let trash = reader::zalo::ZaloReader::ids_under(&root.join("_cho-xoa"));
        if !trash.is_empty() {
            let marks = kho::load_marks(&root);
            for id in &trash {
                if marks.get(id).map(|m| m.status.as_str()) != Some("bo") {
                    let _ = kho::set_status(&root, id, "bo");
                }
            }
        }
        if !refresh.unwrap_or(false) {
            if let Some(list) = kho::read_cache(&cache, &root) {
                let have: std::collections::HashSet<&str> = list.iter().map(|c| c.id.as_str()).collect();
                if trash.iter().all(|id| have.contains(id.as_str())) {
                    return Ok(list);
                }
            }
        }
        let list = reader.list_conversations(&root)?;
        kho::write_cache(&cache, &root, &list);
        Ok(list)
    })
    .await
}

/// A page of a conversation's media timeline (newest first).
#[tauri::command]
pub async fn conversation_media(
    conversation_id: String,
    kinds: Option<Vec<String>>,
    offset: Option<u32>,
    limit: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<MediaPage> {
    let (reader, root) = active_source(&state)?;
    let kinds = kinds.unwrap_or_default();
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(60).clamp(1, 300);
    blocking(move || reader.conversation_media(&root, &conversation_id, &kinds, offset, limit)).await
}

/// All media items of a conversation (metadata only, newest first). The
/// frontend uses this for instant kind + year/month filtering; the actual
/// image/video bytes are still streamed lazily through the `media://` scheme.
#[tauri::command]
pub async fn conversation_all_media(
    conversation_id: String,
    kinds: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> AppResult<Vec<MediaItem>> {
    let (reader, root) = active_source(&state)?;
    let kinds = kinds.unwrap_or_default();
    blocking(move || reader.conversation_all_media(&root, &conversation_id, &kinds)).await
}

// ---- Export ("save memories") ---------------------------------------------

/// Copy the given media files (all must be inside the active source) out to
/// `~/Downloads/my-zalo-export/<folderName>/<YYYY-MM>/`. This is the only
/// command that writes to disk, and it only ever writes to that fresh folder —
/// never into the source. Returns a summary and opens the folder in Finder.
#[tauri::command]
pub async fn export_media(
    paths: Vec<String>,
    folder_name: String,
    tz_offset_min: i32,
    state: State<'_, AppState>,
) -> AppResult<exporter::ExportSummary> {
    // Recover the active source root; every path is re-validated against it
    // inside the blocking task.
    let root = state.current().ok_or(AppError::NoSource)?.root;
    blocking(move || exporter::export(paths, root, &folder_name, tz_offset_min)).await
}

// ---- Kho Zalo cũ: bỏ một cuộc trò chuyện ------------------------------------

/// Move all media folders of one conversation into `<root>\_cho-xoa\` (same
/// drive → instant rename). Nothing is deleted; the user empties `_cho-xoa`
/// himself after checking. Returns how many folders were moved.
#[tauri::command]
pub async fn discard_conversation(
    conversation_id: String,
    state: State<'_, AppState>,
) -> AppResult<u32> {
    let current = state.current().ok_or(AppError::NoSource)?;
    if current.id != "zalo" {
        return Err(AppError::Unsupported("chỉ áp dụng cho Zalo".into()));
    }
    let root = current.root;
    blocking(move || {
        let n = reader::zalo::ZaloReader::discard(&root, &conversation_id)?;
        kho::set_status(&root, &conversation_id, "bo")?;
        Ok(n)
    })
    .await
}

fn zalo_root(state: &AppState) -> AppResult<PathBuf> {
    let current = state.current().ok_or(AppError::NoSource)?;
    if current.id != "zalo" {
        return Err(AppError::Unsupported("chỉ áp dụng cho Zalo".into()));
    }
    Ok(current.root)
}

/// Trả một cuộc trò chuyện đã Bỏ về chỗ cũ (khi chưa dọn bộ nhớ).
#[tauri::command]
pub async fn restore_conversation(conversation_id: String, state: State<'_, AppState>) -> AppResult<u32> {
    let root = zalo_root(&state)?;
    blocking(move || {
        let n = reader::zalo::ZaloReader::restore(&root, &conversation_id)?;
        kho::set_status(&root, &conversation_id, "")?;
        Ok(n)
    })
    .await
}

#[tauri::command]
pub async fn kho_marks(state: State<'_, AppState>) -> AppResult<std::collections::HashMap<String, kho::Mark>> {
    let root = zalo_root(&state)?;
    blocking(move || Ok(kho::load_marks(&root))).await
}

#[tauri::command]
pub async fn kho_set_status(conversation_id: String, status: String, state: State<'_, AppState>) -> AppResult<()> {
    let root = zalo_root(&state)?;
    if !["", "giu", "luu", "bo", "daxoa"].contains(&status.as_str()) {
        return Err(AppError::Unsupported(status));
    }
    blocking(move || kho::set_status(&root, &conversation_id, &status)).await
}

#[tauri::command]
pub async fn kho_set_name(conversation_id: String, name: String, state: State<'_, AppState>) -> AppResult<()> {
    let root = zalo_root(&state)?;
    blocking(move || kho::set_name(&root, &conversation_id, &name)).await
}

#[tauri::command]
pub async fn kho_trash_info(state: State<'_, AppState>) -> AppResult<kho::TrashInfo> {
    let root = zalo_root(&state)?;
    blocking(move || Ok(kho::trash_info(&root))).await
}

/// Xóa hẳn mọi thứ trong `_cho-xoa` (không khôi phục được).
#[tauri::command]
pub async fn kho_empty_trash(state: State<'_, AppState>) -> AppResult<kho::TrashInfo> {
    let root = zalo_root(&state)?;
    blocking(move || kho::empty_trash(&root)).await
}

// ---- Kho Zalo cũ: Zalo đang dùng ---------------------------------------------

/// Chép thêm ảnh/video/tệp mới từ Zalo đang dùng sang kho (chỉ chép thêm).
#[tauri::command]
pub async fn kho_sync(state: State<'_, AppState>) -> AppResult<reader::zalo::SyncSummary> {
    let root = zalo_root(&state)?;
    blocking(move || Ok(kho::run_sync(&root))).await
}

/// Các thư mục ẩn (bộ đệm, ảnh thu nhỏ, tệp tạm) của kho và Zalo đang dùng.
#[tauri::command]
pub async fn kho_deep_list(state: State<'_, AppState>) -> AppResult<Vec<Conversation>> {
    let root = zalo_root(&state)?;
    blocking(move || Ok(reader::zalo::ZaloReader::deep_list(&root))).await
}

#[tauri::command]
pub async fn kho_meta(state: State<'_, AppState>) -> AppResult<kho::Meta> {
    let root = zalo_root(&state)?;
    blocking(move || Ok(kho::load_meta(&root))).await
}

#[tauri::command]
pub async fn kho_mark_exported(state: State<'_, AppState>) -> AppResult<kho::Meta> {
    let root = zalo_root(&state)?;
    blocking(move || kho::mark_exported(&root)).await
}

#[tauri::command]
pub async fn kho_schedule(enable: Option<bool>) -> AppResult<bool> {
    blocking(move || match enable {
        Some(e) => kho::schedule_set(e),
        None => Ok(kho::schedule_status()),
    })
    .await
}

/// Id các cuộc trò chuyện có trong thư mục của Zalo đang dùng.
#[tauri::command]
pub async fn kho_live_ids(state: State<'_, AppState>) -> AppResult<Vec<String>> {
    let root = zalo_root(&state)?;
    blocking(move || {
        let mut ids = std::collections::HashSet::new();
        for live in reader::zalo::ZaloReader::live_roots(&root) {
            ids.extend(reader::zalo::ZaloReader::ids_under(&live.join("media")));
        }
        Ok(ids.into_iter().collect())
    })
    .await
}
