//! Export ("save memories") — copy a set of media files out of the read-only
//! source into a normal folder the user controls, organized by month.
//!
//! This is the only place the app writes files. It never writes *into* the
//! source: every source path is re-validated to be inside the allowed root
//! (read side), and the destination is a fresh folder under `~/Downloads`. The
//! point is exactly to get memories out of Zalo/Telegram caches, which those
//! apps can clear at any time.
//!
//! Files are copied into `Downloads/my-zalo-export/<folder>/<YYYY-MM>/` with a
//! correct extension inferred from magic bytes (source files are often
//! extensionless), and name collisions are de-duplicated.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::services::sniff;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    pub dest: String,
    pub exported: u32,
    pub failed: u32,
    pub total_bytes: u64,
    /// Up to a few error strings for surfacing in the UI.
    pub errors: Vec<String>,
}

/// Copy `paths` (each must resolve inside `allowed_root`) into a per-month
/// folder tree. `tz_offset_min` is the browser's `getTimezoneOffset()` so the
/// month buckets match what the timeline shows.
pub fn export(
    paths: Vec<String>,
    allowed_root: PathBuf,
    folder_name: &str,
    tz_offset_min: i32,
) -> AppResult<ExportSummary> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or_else(|| AppError::Io("HOME not set".into()))?;
    let dest_root = home
        .join("Downloads")
        .join("Kho-Zalo-luu")
        .join(sanitize(folder_name));

    let summary = export_to(paths, allowed_root, dest_root.clone(), tz_offset_min)?;

    // Reveal the result in Finder so the user immediately sees their export.
    #[cfg(target_os = "macos")]
    if summary.exported > 0 {
        let _ = std::process::Command::new("open").arg(&dest_root).spawn();
    }

    #[cfg(target_os = "windows")]
    if summary.exported > 0 {
        let _ = std::process::Command::new("explorer").arg(&dest_root).spawn();
    }

    Ok(summary)
}

/// Copy core, with an explicit destination and no Finder side effect. Separated
/// so it can be integration-tested without writing to `~/Downloads`.
pub fn export_to(
    paths: Vec<String>,
    allowed_root: PathBuf,
    dest_root: PathBuf,
    tz_offset_min: i32,
) -> AppResult<ExportSummary> {
    std::fs::create_dir_all(&dest_root)?;
    let root_canon = allowed_root.canonicalize().unwrap_or(allowed_root);

    let mut summary = ExportSummary {
        dest: dest_root.to_string_lossy().into_owned(),
        exported: 0,
        failed: 0,
        total_bytes: 0,
        errors: Vec::new(),
    };

    for p in paths {
        let canon = match Path::new(&p).canonicalize() {
            Ok(c) => c,
            Err(_) => {
                summary.failed += 1;
                continue;
            }
        };
        // Never read outside the selected source.
        if !canon.starts_with(&root_canon) {
            summary.failed += 1;
            continue;
        }
        match copy_one(&canon, &dest_root, tz_offset_min) {
            Ok(bytes) => {
                summary.exported += 1;
                summary.total_bytes += bytes;
            }
            Err(e) => {
                summary.failed += 1;
                if summary.errors.len() < 5 {
                    summary.errors.push(e.to_string());
                }
            }
        }
    }

    Ok(summary)
}

fn copy_one(src: &Path, dest_root: &Path, tz_offset_min: i32) -> AppResult<u64> {
    let meta = std::fs::metadata(src)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let (year, month, _) = ymd_from_secs(mtime, tz_offset_min);
    let sub = dest_root.join(format!("{year:04}-{month:02}"));
    std::fs::create_dir_all(&sub)?;

    let file_name = target_name(src);
    let dest = dedupe(&sub, &file_name);

    if crate::services::noise::is_noised(src) {
        return Ok(crate::services::noise::decode_to(src, &dest)?);
    }
    std::fs::copy(src, &dest)?;
    Ok(meta.len())
}

/// The destination filename: keep the original name, but make sure it ends in a
/// sensible media extension (inferred from magic bytes when missing).
fn target_name(src: &Path) -> String {
    let stem = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());

    let has_media_ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .map(|e| {
            matches!(
                e.as_str(),
                "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "jxl" | "heic" | "mp4"
                    | "mov" | "m4v" | "webm" | "mkv" | "aac" | "m4a" | "mp3" | "ogg" | "opus"
                    | "wav" | "amr"
            )
        })
        .unwrap_or(false);

    if has_media_ext {
        stem
    } else {
        format!("{stem}.{}", sniff::ext(src))
    }
}

/// Avoid overwriting: `name.jpg` -> `name.jpg`, `name_1.jpg`, `name_2.jpg`, …
fn dedupe(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match file_name.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (file_name.to_string(), String::new()),
    };
    for i in 1.. {
        let cand = dir.join(format!("{stem}_{i}{ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    unreachable!()
}

/// Replace filesystem-unsafe characters so the folder name is portable.
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "export".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Civil year/month/day from a unix timestamp, applying the browser tz offset
/// (minutes, JS `getTimezoneOffset()` sign) so buckets match the UI. Uses
/// Howard Hinnant's civil-from-days algorithm — no date crate needed.
fn ymd_from_secs(secs: i64, tz_offset_min: i32) -> (i64, u32, u32) {
    let local = secs - (tz_offset_min as i64) * 60;
    let days = local.div_euclid(86_400);

    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_matches_known_values() {
        // 2025-07-16 12:00:00 UTC = 1752667200
        assert_eq!(ymd_from_secs(1_752_667_200, 0), (2025, 7, 16));
        // Epoch
        assert_eq!(ymd_from_secs(0, 0), (1970, 1, 1));
        // tz UTC+7 (getTimezoneOffset = -420) pushes 2025-12-31 20:00 UTC into Jan 1
        // 2025-12-31 20:00:00 UTC = 1767211200
        assert_eq!(ymd_from_secs(1_767_211_200, -420), (2026, 1, 1));
    }

    #[test]
    fn sanitize_strips_unsafe() {
        assert_eq!(sanitize("Đại Thắng"), "Đại Thắng");
        assert_eq!(sanitize("a/b:c"), "a_b_c");
        assert_eq!(sanitize("  ..  "), "export");
    }
}
