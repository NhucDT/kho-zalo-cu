//! Image loading for the detail panel.
//!
//! Images are returned as base64 `data:` URIs over IPC so the frontend never
//! touches the filesystem directly (matching the app's IPC-only access model).
//! The gallery doesn't come through here — it uses the `media://` handler, which
//! streams bytes without base64 overhead.
//!
//! Format detection is by magic bytes, not extension: Zalo writes extensionless
//! files and mislabels others (60 `richThumb/*.jpg` are really PNG). Anything the
//! webview can't decode, or any request with a size cap, is re-encoded by
//! `services::transcode` (which also caches the result on disk).

use std::io::Read;
use std::path::Path;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::services::{sniff, transcode};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageData {
    pub mime: String,
    /// `data:<mime>;base64,<...>` — directly usable as an <img src>.
    pub data_uri: String,
    pub width: u32,
    pub height: u32,
    /// True when the returned bytes were re-encoded (downscaled and/or
    /// converted), not the file's own bytes.
    pub is_thumbnail: bool,
}

pub fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "jxl" | "heic" | "avif"
    )
}

/// Load an image. When `max_dim` is `Some(px)` and the image is larger, a
/// downscaled copy is produced; otherwise the original bytes are returned
/// verbatim — unless the format needs converting for the webview.
pub fn load_image(path: &Path, max_dim: Option<u32>, cache_root: &Path) -> AppResult<ImageData> {
    let mime = sniff::mime(path);
    if !mime.starts_with("image/") {
        return Err(AppError::Unsupported(format!(
            "not a supported image format: {mime}"
        )));
    }

    if max_dim.is_some() || sniff::needs_transcode(mime) {
        let out = transcode::for_webview(path, max_dim, cache_root)?;
        let (width, height) = dimensions(&out.bytes);
        return Ok(ImageData {
            mime: out.mime.to_string(),
            data_uri: format!("data:{};base64,{}", out.mime, B64.encode(&out.bytes)),
            width,
            height,
            is_thumbnail: true,
        });
    }

    let mut bytes = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut bytes)?;
    let (width, height) = dimensions(&bytes);

    Ok(ImageData {
        mime: mime.to_string(),
        data_uri: format!("data:{};base64,{}", mime, B64.encode(&bytes)),
        width,
        height,
        is_thumbnail: false,
    })
}

/// Dimensions from the encoded header — no pixel decode. `(0, 0)` when the
/// format doesn't expose them (e.g. bytes we pass through untouched).
fn dimensions(bytes: &[u8]) -> (u32, u32) {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("myzalo_media_{name}"));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn write_png(dir: &Path, w: u32, h: u32) -> std::path::PathBuf {
        let path = dir.join("src.png");
        image::RgbImage::from_pixel(w, h, image::Rgb([1, 2, 3]))
            .save(&path)
            .unwrap();
        path
    }

    #[test]
    fn passes_through_a_format_the_webview_handles() {
        let dir = scratch("passthrough");
        let src = write_png(&dir, 40, 20);

        let out = load_image(&src, None, &dir).unwrap();
        assert_eq!(out.mime, "image/png");
        assert!(!out.is_thumbnail);
        assert_eq!((out.width, out.height), (40, 20));
        assert!(out.data_uri.starts_with("data:image/png;base64,"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_size_cap_re_encodes() {
        let dir = scratch("capped");
        let src = write_png(&dir, 800, 800);

        let out = load_image(&src, Some(100), &dir).unwrap();
        assert!(out.is_thumbnail);
        assert_eq!((out.width, out.height), (100, 100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_images_are_rejected_by_content_not_name() {
        let dir = scratch("reject");
        // Named like an image, but the bytes are a PDF.
        let liar = dir.join("actually.png");
        std::fs::write(&liar, b"%PDF-1.4 not an image at all").unwrap();
        assert!(load_image(&liar, None, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_extensions_include_the_formats_zalo_uses() {
        assert!(is_image_ext("JXL"));
        assert!(is_image_ext("jpg"));
        assert!(!is_image_ext("mp4"));
    }
}
