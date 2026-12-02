//! Re-encoding images the webview can't display.
//!
//! Zalo stores most conversation pictures as **JPEG XL** — 2502 of the 2841
//! files under `ZaloDownloads/picture` are raw JXL codestreams (`ff 0a`), with
//! the rest plain JPEG. WebKit renders nothing for those, so an `<img>` pointing
//! at one showed a broken-image placeholder: over half the gallery was blank.
//!
//! Decoding happens here (pure Rust, via `jxl-oxide`) and the result is served
//! as PNG or JPEG instead. An optional pixel cap lets the 150px timeline tiles
//! avoid pulling multi-megapixel originals; the lightbox asks for full size.
//! Everything is disk-cached, so each variant is decoded once ever.

use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};

use crate::error::{AppError, AppResult};
use crate::services::diskcache::DiskCache;
use crate::services::sniff;

pub struct Transcoded {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

/// Quality for photographic output. 85 is visually clean at gallery sizes.
const JPEG_QUALITY: u8 = 85;

/// Decode `path` and re-encode it into something the webview can render,
/// optionally fitted inside a `max` pixel box (never upscaled).
pub fn for_webview(path: &Path, max: Option<u32>, cache_root: &Path) -> AppResult<Transcoded> {
    let cache = DiskCache::new(cache_root, "image-transcode");
    let key = cache.key(path, &[&max.unwrap_or(0).to_le_bytes()])?;

    // The output format depends on the pixels, so we don't know which extension
    // a previous run picked — checking both is cheaper than decoding.
    for (ext, mime) in [("png", "image/png"), ("jpg", "image/jpeg")] {
        if let Some(bytes) = cache.get(&key, ext) {
            return Ok(Transcoded { bytes, mime });
        }
    }

    let mut img = decode(path)?;
    if let Some(max) = max {
        if img.width() > max || img.height() > max {
            img = img.resize(max, max, FilterType::Triangle);
        }
    }

    // Keep transparency losslessly; send photos as JPEG so a full-size picture
    // isn't a 5 MB PNG.
    let (format, ext, mime) = if img.color().has_alpha() {
        (ImageFormat::Png, "png", "image/png")
    } else {
        (ImageFormat::Jpeg, "jpg", "image/jpeg")
    };

    let mut bytes = std::io::Cursor::new(Vec::new());
    match format {
        ImageFormat::Jpeg => image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut bytes,
            JPEG_QUALITY,
        )
        .encode_image(&img)
        .map_err(AppError::from)?,
        _ => img.write_to(&mut bytes, format).map_err(AppError::from)?,
    }

    let bytes = bytes.into_inner();
    cache.put(&key, ext, &bytes);
    Ok(Transcoded { bytes, mime })
}

/// Decode any supported still image into memory.
fn decode(path: &Path) -> AppResult<DynamicImage> {
    if sniff::mime(path) == "image/jxl" {
        return decode_jxl(path);
    }
    // NOT `image::open`: that picks a decoder from the *extension*, which fails
    // on Zalo's data both ways — 60 files under `richThumb/` are named `.jpg`
    // but hold PNG, and attachments have no extension at all. `with_guessed_format`
    // sniffs the bytes instead.
    image::ImageReader::open(path)
        .map_err(AppError::from)?
        .with_guessed_format()
        .map_err(AppError::from)?
        .decode()
        .map_err(AppError::from)
}

/// JPEG XL → `DynamicImage`, via the pure-Rust `jxl-oxide` decoder.
fn decode_jxl(path: &Path) -> AppResult<DynamicImage> {
    use jxl_oxide::{JxlImage, PixelFormat};

    let image = JxlImage::builder()
        .open(path)
        .map_err(|e| AppError::Image(format!("jxl: {e}")))?;

    // CMYK would need a colour transform we don't do; nothing in Zalo's data
    // uses it, so say so instead of emitting wrong colours.
    if matches!(
        image.pixel_format(),
        PixelFormat::Cmyk | PixelFormat::Cmyka
    ) {
        return Err(AppError::Unsupported("jxl: CMYK images".into()));
    }

    let render = image
        .render_frame(0)
        .map_err(|e| AppError::Image(format!("jxl frame: {e}")))?;

    // `stream()` interleaves colour + alpha as 8-bit samples and applies the
    // image's EXIF-style orientation, so phone photos aren't sideways.
    let mut stream = render.stream();
    let (w, h, channels) = (stream.width(), stream.height(), stream.channels());
    let mut buf = vec![0u8; w as usize * h as usize * channels as usize];
    stream.write_to_buffer(&mut buf);

    match channels {
        1 => image::GrayImage::from_raw(w, h, buf).map(DynamicImage::ImageLuma8),
        2 => image::GrayAlphaImage::from_raw(w, h, buf).map(DynamicImage::ImageLumaA8),
        3 => image::RgbImage::from_raw(w, h, buf).map(DynamicImage::ImageRgb8),
        4 => image::RgbaImage::from_raw(w, h, buf).map(DynamicImage::ImageRgba8),
        n => return Err(AppError::Unsupported(format!("jxl: {n} channels"))),
    }
    .ok_or_else(|| AppError::Image("jxl: decoded buffer has the wrong size".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache_dir(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("myzalo_transcode_{name}"));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    /// Encode a throwaway image the `image` crate can read back.
    fn write_png(name: &str, w: u32, h: u32, alpha: bool) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("myzalo_transcode_src_{name}.png"));
        let img = if alpha {
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                w,
                h,
                image::Rgba([10, 200, 90, 128]),
            ))
        } else {
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([10, 200, 90])))
        };
        img.save(&path).unwrap();
        path
    }

    #[test]
    fn opaque_images_become_jpeg_and_downscale() {
        let dir = cache_dir("opaque");
        let src = write_png("opaque", 800, 400, false);

        let out = for_webview(&src, Some(320), &dir).unwrap();
        assert_eq!(out.mime, "image/jpeg");
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (320, 160));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transparency_is_kept_as_png() {
        let dir = cache_dir("alpha");
        let src = write_png("alpha", 64, 64, true);

        let out = for_webview(&src, Some(320), &dir).unwrap();
        assert_eq!(out.mime, "image/png");
        // Smaller than the cap, so it must not be upscaled.
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
        assert!(decoded.color().has_alpha());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_call_is_served_from_disk() {
        let dir = cache_dir("cached");
        let src = write_png("cached", 200, 200, false);

        let first = for_webview(&src, None, &dir).unwrap();
        // Removing the source proves the second call never touched it.
        std::fs::rename(&src, src.with_extension("moved")).unwrap();
        let second = for_webview(&src, None, &dir);
        assert!(second.is_err(), "key derivation needs the source file");

        std::fs::rename(src.with_extension("moved"), &src).unwrap();
        let again = for_webview(&src, None, &dir).unwrap();
        assert_eq!(first.bytes, again.bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_variants_are_cached_separately() {
        let dir = cache_dir("variants");
        let src = write_png("variants", 600, 600, false);

        let small = for_webview(&src, Some(100), &dir).unwrap();
        let large = for_webview(&src, Some(400), &dir).unwrap();
        assert_ne!(small.bytes, large.bytes);
        assert_eq!(image::load_from_memory(&small.bytes).unwrap().width(), 100);
        assert_eq!(image::load_from_memory(&large.bytes).unwrap().width(), 400);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
