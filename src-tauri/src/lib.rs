//! my-zalo — a read-only local data explorer for desktop chat apps.
//!
//! The backend exposes a small IPC surface (see `commands`) over a stateless
//! service layer (`services`) and pluggable source adapters (`reader`). All
//! filesystem access is gated by an allow-list in `state` so the frontend can
//! only read inside a user-selected data source.

mod commands;
mod error;
mod protocol;
mod state;

// Exposed (crate-public) so `examples/smoke.rs` can exercise the stateless
// service + reader layers without spinning up the Tauri runtime. These modules
// hold no state and perform only read-only operations.
pub mod reader;
pub mod services;

use state::AppState;

/// Convenience grouping used by the smoke-test example.
pub mod testkit {
    pub use crate::reader;
    pub use crate::services::{binary, database, exporter, metadata, scanner, sniff, transcode, video};
}

/// Chạy không giao diện (`my-zalo.exe --chep`, do lịch Windows gọi mỗi ngày):
/// chép ảnh/video/tệp mới từ Zalo đang dùng sang kho rồi thoát.
pub fn chep_headless() {
    use reader::ChatReader;
    let reader = reader::zalo::ZaloReader;
    if let Some(root) = reader.candidate_roots().into_iter().find(|p| p.is_dir()) {
        services::kho::run_sync(&root);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    tauri::Builder::default()
        .manage(AppState::new())
        .register_asynchronous_uri_scheme_protocol(protocol::SCHEME, protocol::handle)
        .invoke_handler(tauri::generate_handler![
            commands::list_sources,
            commands::detect_source,
            commands::select_source,
            commands::allowed_roots,
            commands::list_dir,
            commands::scan_tree,
            commands::scan_stats,
            commands::load_metadata,
            commands::analyze_binary,
            commands::db_is_sqlite,
            commands::db_list_tables,
            commands::db_table_schema,
            commands::db_read_rows,
            commands::load_image,
            commands::video_thumbnail,
            commands::video_thumbnails_available,
            commands::list_contacts,
            commands::list_conversations,
            commands::conversation_media,
            commands::conversation_all_media,
            commands::export_media,
            commands::discard_conversation,
            commands::restore_conversation,
            commands::kho_marks,
            commands::kho_set_status,
            commands::kho_set_name,
            commands::kho_trash_info,
            commands::kho_empty_trash,
            commands::kho_sync,
            commands::kho_deep_list,
            commands::kho_meta,
            commands::kho_mark_exported,
            commands::kho_schedule,
            commands::kho_live_ids,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
