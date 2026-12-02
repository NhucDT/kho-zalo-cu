//! Video poster frames (thumbnails).
//!
//! The webview can't produce these reliably: a `media://` video is cross-origin
//! to the page, so drawing it into a canvas runs into canvas tainting and CORS
//! rules, and decoding dozens of clips inside WebKit stalls scrolling. Instead
//! we extract one frame out-of-process with **ffmpeg** and hand the frontend a
//! small JPEG `data:` URI.
//!
//! Results are cached on disk (keyed by path + mtime + size + size limit), so a
//! conversation is only ever decoded once — including across app restarts.
//!
//! ffmpeg is an *optional* external tool. When it isn't installed we return
//! `Unsupported` and the frontend falls back to its in-webview capture.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::services::diskcache::DiskCache;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoThumb {
    /// `data:image/jpeg;base64,<...>` — directly usable as an <img src>.
    pub data_uri: String,
    pub width: u32,
    pub height: u32,
    /// Clip length in seconds, when the container reports one.
    pub duration: Option<f64>,
    /// True when this came from the on-disk cache rather than a fresh decode.
    pub cached: bool,
}

/// Locations to try when ffmpeg isn't on `PATH`. A bundled `.app` launched from
/// Finder inherits a bare `PATH` (`/usr/bin:/bin:...`), so Homebrew/MacPorts
/// installs have to be probed explicitly.
const FFMPEG_CANDIDATES: &[&str] = &[
    "/opt/homebrew/bin/ffmpeg",
    "/usr/local/bin/ffmpeg",
    "/opt/local/bin/ffmpeg",
    "/usr/bin/ffmpeg",
];

/// Resolve the ffmpeg binary once per process. `MYZALO_FFMPEG` overrides.
fn ffmpeg_path() -> Option<&'static Path> {
    static RESOLVED: OnceLock<Option<PathBuf>> = OnceLock::new();
    RESOLVED
        .get_or_init(|| {
            if let Some(p) = std::env::var_os("MYZALO_FFMPEG").map(PathBuf::from) {
                if p.is_file() {
                    return Some(p);
                }
            }
            if let Some(paths) = std::env::var_os("PATH") {
                for dir in std::env::split_paths(&paths) {
                    let candidate = dir.join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
            FFMPEG_CANDIDATES
                .iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
        })
        .as_deref()
}

/// True when a poster frame can be generated at all — lets the frontend decide
/// up front whether to bother with IPC or go straight to its fallback.
pub fn is_available() -> bool {
    ffmpeg_path().is_some()
}

/// Poster frame for `path`, fitted inside a `max_edge` box.
pub fn thumbnail(path: &Path, max_edge: u32, cache_root: &Path) -> AppResult<VideoThumb> {
    let max_edge = max_edge.clamp(64, 1024);
    // Duration comes from the container, not ffmpeg — it's cheap and it still
    // works for the cache-hit path.
    let duration = probe_duration(path);

    let cache = DiskCache::new(cache_root, "video-thumbs");
    let key = cache.key(path, &[&max_edge.to_le_bytes()])?;
    if let Some(bytes) = cache.get(&key, "jpg") {
        return Ok(assemble(bytes, duration, true));
    }

    let jpeg = extract_frame(path, max_edge, duration)?;
    cache.put(&key, "jpg", &jpeg);
    Ok(assemble(jpeg, duration, false))
}

fn assemble(jpeg: Vec<u8>, duration: Option<f64>, cached: bool) -> VideoThumb {
    let (width, height) = jpeg_dimensions(&jpeg).unwrap_or((0, 0));
    VideoThumb {
        data_uri: format!("data:image/jpeg;base64,{}", B64.encode(&jpeg)),
        width,
        height,
        duration,
        cached,
    }
}

/// Read the JPEG header only — no pixel decode.
fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// Ask ffmpeg for a single JPEG frame on stdout.
fn extract_frame(path: &Path, max_edge: u32, duration: Option<f64>) -> AppResult<Vec<u8>> {
    let ffmpeg = ffmpeg_path().ok_or_else(|| {
        AppError::Unsupported(
            "ffmpeg not found — install it (brew install ffmpeg) or point MYZALO_FFMPEG at it"
                .to_string(),
        )
    })?;

    // Frame 0 of a Zalo clip is often black or a transition frame, so seek a
    // little in; retry at 0 for clips too short (or too broken) to seek.
    let mut offsets = vec![0.0f64];
    if let Some(d) = duration.filter(|d| *d > 0.6) {
        offsets.insert(0, (d / 4.0).min(1.0));
    }

    let mut last_err = None;
    for offset in offsets {
        match run_ffmpeg(ffmpeg, path, max_edge, offset) {
            Ok(bytes) if !bytes.is_empty() => return Ok(bytes),
            Ok(_) => last_err = Some("ffmpeg produced no frame".to_string()),
            Err(e) => last_err = Some(e),
        }
    }
    Err(AppError::Image(format!(
        "could not extract a frame from {}: {}",
        path.display(),
        last_err.unwrap_or_else(|| "unknown error".into())
    )))
}

fn run_ffmpeg(
    ffmpeg: &Path,
    path: &Path,
    max_edge: u32,
    offset: f64,
) -> Result<Vec<u8>, String> {
    // Fit inside a max_edge box without ever upscaling: cap whichever edge is
    // longer and let the other one follow the aspect ratio (-2 keeps it even).
    let scale = format!(
        "scale='if(gte(iw,ih),min({max_edge},iw),-2)':'if(gte(iw,ih),-2,min({max_edge},ih))'"
    );

    let out = Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin"])
        // -ss before -i is a keyframe seek: it doesn't decode the skipped part.
        .args(["-ss", &format!("{offset:.3}")])
        .arg("-i")
        .arg(path)
        // One video frame, nothing else; the input may have audio/subtitles.
        .args(["-frames:v", "1", "-an", "-sn", "-dn"])
        .args(["-vf", &scale])
        .args(["-f", "mjpeg", "-q:v", "4", "pipe:1"])
        .output()
        .map_err(|e| format!("could not run {}: {e}", ffmpeg.display()))?;

    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(msg.lines().next().unwrap_or("ffmpeg failed").to_string());
    }
    Ok(out.stdout)
}

// ---- Duration, straight from the MP4/MOV header ----------------------------

/// Clip length in seconds from `moov/mvhd`. `None` for non-ISO-BMFF files.
fn probe_duration(path: &Path) -> Option<f64> {
    let mut file = std::fs::File::open(path).ok()?;
    let total = file.metadata().ok()?.len();

    let (moov_start, moov_end) = find_box(&mut file, 0, total, b"moov")?;
    let (mvhd_start, _) = find_box(&mut file, moov_start, moov_end, b"mvhd")?;

    let mut buf = [0u8; 32];
    file.seek(SeekFrom::Start(mvhd_start)).ok()?;
    file.read_exact(&mut buf).ok()?;

    let be32 = |at: usize| u32::from_be_bytes(buf[at..at + 4].try_into().unwrap()) as u64;
    let be64 = |at: usize| u64::from_be_bytes(buf[at..at + 8].try_into().unwrap());

    // Layout after the 1-byte version + 3-byte flags: creation, modification,
    // timescale, duration — 32-bit fields in v0, 64-bit timestamps in v1.
    let (timescale, duration) = match buf[0] {
        0 => (be32(12), be32(16)),
        1 => (be32(20), be64(24)),
        _ => return None,
    };
    // All-ones means "unknown duration".
    if timescale == 0 || duration == 0 || duration == u32::MAX as u64 || duration == u64::MAX {
        return None;
    }
    Some(duration as f64 / timescale as f64)
}

/// Byte range `(payload_start, box_end)` of the first `kind` box inside
/// `[start, end)`, scanning siblings at that level only.
fn find_box(
    file: &mut std::fs::File,
    mut start: u64,
    end: u64,
    kind: &[u8; 4],
) -> Option<(u64, u64)> {
    while start + 8 <= end {
        let mut hdr = [0u8; 8];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut hdr).ok()?;

        let declared = u32::from_be_bytes(hdr[0..4].try_into().unwrap()) as u64;
        let (payload, size) = match declared {
            // size == 1: the real (64-bit) size follows the type field.
            1 => {
                let mut large = [0u8; 8];
                file.read_exact(&mut large).ok()?;
                (start + 16, u64::from_be_bytes(large))
            }
            // size == 0: the box runs to the end of the enclosing range.
            0 => (start + 8, end - start),
            _ => (start + 8, declared),
        };
        if size < payload - start || start + size > end {
            return None; // Malformed or truncated — don't guess.
        }
        if &hdr[4..8] == kind {
            return Some((payload, start + size));
        }
        start += size;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Minimal `ftyp` + `moov`/`mvhd` skeleton with the given timescale/duration.
    fn write_mp4(name: &str, timescale: u32, duration: u32) -> PathBuf {
        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&108u32.to_be_bytes());
        mvhd.extend_from_slice(b"mvhd");
        mvhd.push(0); // version 0
        mvhd.extend_from_slice(&[0, 0, 0]); // flags
        mvhd.extend_from_slice(&0u32.to_be_bytes()); // creation
        mvhd.extend_from_slice(&0u32.to_be_bytes()); // modification
        mvhd.extend_from_slice(&timescale.to_be_bytes());
        mvhd.extend_from_slice(&duration.to_be_bytes());
        mvhd.resize(108, 0);

        let mut out = Vec::new();
        out.extend_from_slice(&16u32.to_be_bytes());
        out.extend_from_slice(b"ftypmp42isom");
        out.extend_from_slice(&(8 + mvhd.len() as u32).to_be_bytes());
        out.extend_from_slice(b"moov");
        out.extend_from_slice(&mvhd);

        let mut p = std::env::temp_dir();
        p.push(format!("myzalo_video_test_{name}"));
        std::fs::File::create(&p).unwrap().write_all(&out).unwrap();
        p
    }

    #[test]
    fn reads_duration_from_mvhd() {
        let p = write_mp4("dur", 44100, 1_340_640);
        let d = probe_duration(&p).unwrap();
        assert!((d - 30.4).abs() < 0.001, "got {d}");
    }

    #[test]
    fn unknown_duration_is_none() {
        assert_eq!(probe_duration(&write_mp4("zero", 600, 0)), None);
        assert_eq!(probe_duration(&write_mp4("noscale", 0, 600)), None);
    }

    #[test]
    fn non_mp4_has_no_duration() {
        let mut p = std::env::temp_dir();
        p.push("myzalo_video_test_notmp4");
        std::fs::write(&p, b"not a container at all, just bytes").unwrap();
        assert_eq!(probe_duration(&p), None);
    }

}
