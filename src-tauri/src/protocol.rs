//! Custom `media://` URI scheme for serving local media to the webview.
//!
//! Why not the built-in asset protocol? Zalo stores videos and voice notes with
//! *no file extension* (names are numeric ids). The asset protocol infers the
//! MIME type from the extension, so those files are served without a
//! `video/mp4` / `audio/aac` content-type and `<video>`/`<audio>` refuse to play
//! them (unlike `<img>`, media elements don't content-sniff).
//!
//! This handler instead detects the content-type from the file's magic bytes
//! (`services::sniff`) and implements HTTP **Range** requests (206 Partial
//! Content), which WebKit requires to stream and seek within video.
//!
//! Two extras on top of plain file serving:
//!   * Images WebKit can't decode — in practice **JPEG XL**, which is how Zalo
//!     stores most pictures — are re-encoded on the way out
//!     (`services::transcode`), so the frontend can point an `<img>` at any
//!     picture and have it appear.
//!   * `?max=<px>` fits such an image inside a pixel box, so 150px timeline
//!     tiles don't each decode a multi-megapixel original. Ignored for files
//!     served as-is.
//!
//! Requests are answered **asynchronously** on the blocking pool: decoding an
//! image or reading a 27 MB video would otherwise stall the UI thread, since the
//! scheme handler is called on it.
//!
//! Access is still gated by `AppState::ensure_allowed`, so only files inside the
//! selected source are served.

use std::io::{Read, Seek, SeekFrom};

use tauri::http::{header, Request, Response, StatusCode};
use tauri::{AppHandle, Manager, Runtime, UriSchemeContext, UriSchemeResponder};

use crate::services::{sniff, transcode};
use crate::state::AppState;

/// The scheme name; front-end builds `media://localhost/<percent-encoded-path>`.
pub const SCHEME: &str = "media";

/// Largest `?max=` a caller may ask for. Above this, serve the full image.
const MAX_PIXEL_CAP: u32 = 4096;

pub fn handle<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    // `ctx` borrows the app; clone the handle so the work can outlive this call.
    let app = ctx.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let response = serve(&app, &request).unwrap_or_else(|status| {
            Response::builder()
                .status(status)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(Vec::new())
                .unwrap()
        });
        responder.respond(response);
    });
}

/// Bytes to serve: the file itself, or a re-encoded copy held in memory.
enum Payload {
    File(std::fs::File),
    Memory(Vec<u8>),
}

impl Payload {
    fn read_at(&mut self, start: u64, len: usize) -> Result<Vec<u8>, StatusCode> {
        match self {
            Payload::File(f) => {
                let mut buf = vec![0u8; len];
                f.seek(SeekFrom::Start(start))
                    .and_then(|_| f.read_exact(&mut buf))
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                Ok(buf)
            }
            Payload::Memory(bytes) => {
                let start = start as usize;
                bytes
                    .get(start..start + len)
                    .map(<[u8]>::to_vec)
                    .ok_or(StatusCode::RANGE_NOT_SATISFIABLE)
            }
        }
    }

    fn read_all(self) -> Result<Vec<u8>, StatusCode> {
        match self {
            Payload::File(mut f) => {
                let mut buf = Vec::new();
                f.read_to_end(&mut buf)
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                Ok(buf)
            }
            Payload::Memory(bytes) => Ok(bytes),
        }
    }
}

fn serve<R: Runtime>(
    app: &AppHandle<R>,
    request: &Request<Vec<u8>>,
) -> Result<Response<Vec<u8>>, StatusCode> {
    // The absolute file path is percent-encoded into the URL path.
    let raw_path = request.uri().path();
    let decoded = urlencoding::decode(raw_path).map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut requested = decoded.into_owned();
    // Windows: the URL path is "/F:\\Zalo Data\\..." or, for canonical
    // paths, "/\\\\?\\F:\\..." — drop the leading "/" in both cases.
    {
        let b = requested.as_bytes();
        let drive = b.len() > 2 && b[1].is_ascii_alphabetic() && b[2] == b':';
        let unc = b.len() > 1 && b[1] == b'\\';
        if !b.is_empty() && b[0] == b'/' && (drive || unc) {
            requested.remove(0);
        }
    }

    // Validate against the allow-listed source root (rejects path traversal and
    // anything outside the selected data directory).
    let path = app
        .state::<AppState>()
        .ensure_allowed(&requested)
        .map_err(|_| StatusCode::FORBIDDEN)?;

    // Tệp "fileNoise" của Zalo được giải ra bộ nhớ đệm rồi phục vụ như tệp thường.
    let path = match app.path().app_cache_dir() {
        Ok(cache) => crate::services::noise::plain_path(&path, &cache),
        Err(_) => path,
    };
    let meta = std::fs::metadata(&path).map_err(|_| StatusCode::NOT_FOUND)?;
    if !meta.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }

    let detected = sniff::mime(&path);
    let (mut payload, content_type, total) = if sniff::needs_transcode(detected) {
        let max = max_param(request.uri().query());
        let cache_root = app
            .path()
            .app_cache_dir()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let out = transcode::for_webview(&path, max, &cache_root)
            .map_err(|_| StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
        let len = out.bytes.len() as u64;
        (Payload::Memory(out.bytes), out.mime, len)
    } else {
        let file = std::fs::File::open(&path).map_err(|_| StatusCode::NOT_FOUND)?;
        (Payload::File(file), detected, meta.len())
    };

    // Parse an optional Range header: "bytes=start-end".
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| parse_range(s, total));

    match range {
        Some((start, end)) => {
            let len = end - start + 1;
            let buf = payload.read_at(start, len as usize)?;
            Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, content_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, len)
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{total}"),
                )
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(buf)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
        }
        None => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, total)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(payload.read_all()?)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// `?max=<px>` from the query string, clamped to something sane. `None` means
/// "full size".
fn max_param(query: Option<&str>) -> Option<u32> {
    query?
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == "max")
        .and_then(|(_, v)| v.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .map(|n| n.min(MAX_PIXEL_CAP))
}

/// Parse a single-range `bytes=start-end` spec, clamped to the file size.
/// Returns inclusive (start, end). Only the first range is honored.
fn parse_range(header_value: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header_value.strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;

    if start_s.is_empty() {
        // Suffix range: "-N" = last N bytes.
        let n: u64 = end_s.parse().ok()?;
        if n == 0 || total == 0 {
            return None;
        }
        let start = total.saturating_sub(n);
        return Some((start, total - 1));
    }

    let start: u64 = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_param_parsing() {
        assert_eq!(max_param(Some("max=320")), Some(320));
        assert_eq!(max_param(Some("foo=1&max=640&bar=2")), Some(640));
        // Absent, malformed, or zero all mean "full size".
        assert_eq!(max_param(None), None);
        assert_eq!(max_param(Some("")), None);
        assert_eq!(max_param(Some("width=320")), None);
        assert_eq!(max_param(Some("max=abc")), None);
        assert_eq!(max_param(Some("max=0")), None);
        // Absurd requests are clamped rather than rejected.
        assert_eq!(max_param(Some("max=999999")), Some(MAX_PIXEL_CAP));
    }

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=100-", 1000), Some((100, 999)));
        assert_eq!(parse_range("bytes=-50", 1000), Some((950, 999)));
        // end past EOF is clamped
        assert_eq!(parse_range("bytes=0-99999", 1000), Some((0, 999)));
        // start past EOF is rejected
        assert_eq!(parse_range("bytes=2000-3000", 1000), None);
        assert_eq!(parse_range("nonsense", 1000), None);
    }
}
