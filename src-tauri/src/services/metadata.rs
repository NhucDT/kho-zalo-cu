//! Lightweight per-file metadata for the details panel.
//!
//! Returns stat info plus a small, type-aware preview: parsed JSON for `.json`,
//! a UTF-8 head for text/logs, and a hex head for binary. Large files are never
//! read whole — previews are capped.

use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::Value as JsonValue;

use super::classify::classify;
use crate::error::AppResult;

const TEXT_PREVIEW_BYTES: usize = 16 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMetadata {
    pub name: String,
    pub path: String,
    pub category: String,
    pub size: u64,
    pub modified: Option<u64>,
    pub created: Option<u64>,
    pub extension: Option<String>,
    pub is_dir: bool,
    /// One of: "json", "text", "hex", "none".
    pub preview_kind: String,
    /// Present when preview_kind == "json".
    pub json_preview: Option<JsonValue>,
    /// Present for text/log/hex previews.
    pub text_preview: Option<String>,
    pub preview_truncated: bool,
}

fn epoch_secs(t: Result<std::time::SystemTime, std::io::Error>) -> Option<u64> {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

pub fn load_metadata(path: &Path) -> AppResult<FileMetadata> {
    let meta = std::fs::metadata(path)?;
    let is_dir = meta.is_dir();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());

    let mut md = FileMetadata {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: path.to_string_lossy().into_owned(),
        category: classify(path, is_dir).as_str().to_string(),
        size: meta.len(),
        modified: epoch_secs(meta.modified()),
        created: epoch_secs(meta.created()),
        extension: ext.clone(),
        is_dir,
        preview_kind: "none".to_string(),
        json_preview: None,
        text_preview: None,
        preview_truncated: false,
    };

    if is_dir || meta.len() == 0 {
        return Ok(md);
    }

    // Read a bounded head of the file for previews.
    let mut buf = vec![0u8; TEXT_PREVIEW_BYTES];
    let read = std::fs::File::open(path)?.read(&mut buf)?;
    buf.truncate(read);
    md.preview_truncated = (meta.len() as usize) > read;

    let is_json_ext = ext.as_deref() == Some("json");
    if is_json_ext && !md.preview_truncated {
        if let Ok(v) = serde_json::from_slice::<JsonValue>(&buf) {
            md.preview_kind = "json".to_string();
            md.json_preview = Some(v);
            return Ok(md);
        }
    }

    // Try UTF-8 text preview; fall back to hex for binary.
    match std::str::from_utf8(&buf) {
        Ok(s) => {
            md.preview_kind = "text".to_string();
            md.text_preview = Some(s.to_string());
        }
        Err(_) => {
            md.preview_kind = "hex".to_string();
            md.text_preview = Some(hex_dump(&buf[..buf.len().min(512)]));
        }
    }

    Ok(md)
}

fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let ascii: String = chunk
            .iter()
            .map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' })
            .collect();
        out.push_str(&format!("{:08x}  {:<48}  {}\n", i * 16, hex.join(" "), ascii));
    }
    out
}
