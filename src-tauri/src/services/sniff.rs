//! Content-type detection from magic bytes.
//!
//! Zalo stores most attachments **extensionless** (numeric ids or hashes), and
//! sometimes with a *wrong* extension — 60 files under `richThumb/` are named
//! `.jpg` but are actually PNG. So neither the extension nor the folder can be
//! trusted; everything that needs a type reads the file's signature instead.
//!
//! One detector serves all three consumers: the `media://` handler (MIME for the
//! webview), the exporter (a real extension for copied files), and the media
//! timeline (labelling extensionless attachments).

use std::io::Read;
use std::path::Path;

/// A recognized container/codec, with the two labels callers need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub mime: &'static str,
    /// Extension **without** the dot, suitable for a filename.
    pub ext: &'static str,
}

const UNKNOWN: Format = Format {
    mime: "application/octet-stream",
    ext: "bin",
};

/// How many leading bytes any signature below needs.
const HEAD: usize = 16;

/// Detect `path`'s format from its first bytes, falling back to its extension
/// and finally to `application/octet-stream`.
pub fn detect(path: &Path) -> Format {
    let mut head = [0u8; HEAD];
    let read = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);

    if let Some(f) = from_bytes(&head[..read]) {
        return f;
    }
    // Tệp "fileNoise" của Zalo: đầu tệp bị đảo, thử nhận dạng lại sau khi giải.
    if super::noise::is_noised(path) {
        if let Some(f) = from_bytes(&super::noise::plain_head(path, HEAD)) {
            return f;
        }
    }
    from_extension(path).unwrap_or(UNKNOWN)
}

/// MIME type for the `media://` handler.
pub fn mime(path: &Path) -> &'static str {
    detect(path).mime
}

/// Extension for a file the exporter is about to write.
pub fn ext(path: &Path) -> &'static str {
    detect(path).ext
}

/// Signature match against the first bytes of a file. `None` when unrecognized.
pub fn from_bytes(head: &[u8]) -> Option<Format> {
    macro_rules! fmt {
        ($mime:expr, $ext:expr) => {
            Some(Format {
                mime: $mime,
                ext: $ext,
            })
        };
    }

    // ISO base media (MP4/MOV/M4A): a `ftyp` box at offset 4, brand at 8.
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return match &head[8..12] {
            brand if brand.starts_with(b"qt") => fmt!("video/quicktime", "mov"),
            // JXL can also arrive in an ISOBMFF container.
            b"jxl " => fmt!("image/jxl", "jxl"),
            b"M4A " => fmt!("audio/mp4", "m4a"),
            // HEIF stills: heic/heix/hevc/hevx plus the generic mif1/msf1.
            b"mif1" | b"msf1" => fmt!("image/heic", "heic"),
            brand if brand.starts_with(b"hei") || brand.starts_with(b"hev") => {
                fmt!("image/heic", "heic")
            }
            b"avif" | b"avis" => fmt!("image/avif", "avif"),
            _ => fmt!("video/mp4", "mp4"),
        };
    }

    match head {
        [0xff, 0xd8, 0xff, ..] => return fmt!("image/jpeg", "jpg"),
        [0x89, b'P', b'N', b'G', ..] => return fmt!("image/png", "png"),
        [b'G', b'I', b'F', b'8', ..] => return fmt!("image/gif", "gif"),
        [b'B', b'M', ..] => return fmt!("image/bmp", "bmp"),
        // JPEG XL raw codestream — how Zalo stores its `.jxl` pictures.
        [0xff, 0x0a, ..] => return fmt!("image/jxl", "jxl"),
        [0x1a, 0x45, 0xdf, 0xa3, ..] => return fmt!("video/x-matroska", "mkv"),
        [b'I', b'D', b'3', ..] => return fmt!("audio/mpeg", "mp3"),
        [b'O', b'g', b'g', b'S', ..] => return fmt!("audio/ogg", "ogg"),
        [b'#', b'!', b'A', b'M', b'R', ..] => return fmt!("audio/amr", "amr"),
        [b'%', b'P', b'D', b'F', ..] => return fmt!("application/pdf", "pdf"),
        [b'f', b'L', b'a', b'C', ..] => return fmt!("audio/flac", "flac"),
        // Legacy Office (OLE compound file): .doc/.xls/.ppt share one signature.
        [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, ..] => {
            return fmt!("application/msword", "doc")
        }
        // Zip container. OOXML (.docx/.xlsx) can't be told apart without
        // reading the archive, so report the generic type.
        [b'P', b'K', 0x03, 0x04, ..] | [b'P', b'K', 0x05, 0x06, ..] => {
            return fmt!("application/zip", "zip")
        }
        [0x1f, 0x8b, ..] => return fmt!("application/gzip", "gz"),
        [b'%', b'!', b'P', b'S', ..] => return fmt!("application/postscript", "ps"),
        [0x00, 0x00, 0x00, 0x0c, b'J', b'X', b'L', b' ', ..] => return fmt!("image/jxl", "jxl"),
        _ => {}
    }

    // 12-byte RIFF/JPEG-XL container forms.
    if head.len() >= 12 && &head[0..4] == b"RIFF" {
        return match &head[8..12] {
            b"WEBP" => fmt!("image/webp", "webp"),
            b"WAVE" => fmt!("audio/wav", "wav"),
            b"AVI " => fmt!("video/x-msvideo", "avi"),
            _ => None,
        };
    }
    if head.len() >= 8 && &head[0..8] == b"SQLite f" {
        return fmt!("application/vnd.sqlite3", "db");
    }

    // ADTS audio starts 0xFFFx: 0xF1/0xF9 = AAC, 0xFB/0xF3/0xF2 = MP3. Checked
    // last because the mask is loose enough to shadow real signatures.
    if head.len() >= 2 && head[0] == 0xff {
        match head[1] & 0xf6 {
            0xf0 => return fmt!("audio/aac", "aac"),
            0xf2 => return fmt!("audio/mpeg", "mp3"),
            _ => {}
        }
    }
    None
}

/// Last resort when the signature is unknown — trust the name.
fn from_extension(path: &Path) -> Option<Format> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;

    let f = |mime, ext| Some(Format { mime, ext });
    match ext.as_str() {
        "mp4" | "m4v" => f("video/mp4", "mp4"),
        "mov" => f("video/quicktime", "mov"),
        "webm" => f("video/webm", "webm"),
        "mkv" => f("video/x-matroska", "mkv"),
        "jpg" | "jpeg" => f("image/jpeg", "jpg"),
        "png" => f("image/png", "png"),
        "gif" => f("image/gif", "gif"),
        "webp" => f("image/webp", "webp"),
        "bmp" => f("image/bmp", "bmp"),
        "jxl" => f("image/jxl", "jxl"),
        "heic" => f("image/heic", "heic"),
        "avif" => f("image/avif", "avif"),
        "aac" | "m4a" => f("audio/aac", "aac"),
        "mp3" => f("audio/mpeg", "mp3"),
        "wav" => f("audio/wav", "wav"),
        "ogg" | "opus" => f("audio/ogg", "ogg"),
        "amr" => f("audio/amr", "amr"),
        "pdf" => f("application/pdf", "pdf"),
        _ => None,
    }
}

/// Image formats WebKit won't decode, so we re-encode before serving them.
///
/// JPEG XL is the important one: it's how Zalo stores most pictures (2502 of
/// 2841 files under `ZaloDownloads/picture`), and a `<img src>` pointing at one
/// renders nothing.
pub fn needs_transcode(mime: &str) -> bool {
    matches!(mime, "image/jxl")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("myzalo_sniff_test_{name}"));
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(bytes).unwrap();
        p
    }

    #[test]
    fn detects_extensionless_mp4_from_magic() {
        // Zalo videos: no extension, ftyp box with mp42 brand.
        let mut buf = vec![0u8; 16];
        buf[4..8].copy_from_slice(b"ftyp");
        buf[8..12].copy_from_slice(b"mp42");
        let p = write_tmp("vid", &buf);
        assert_eq!(mime(&p), "video/mp4");
        assert_eq!(ext(&p), "mp4");
    }

    #[test]
    fn detects_adts_aac_voice() {
        // Zalo voice notes: extensionless ADTS AAC (0xFFF1).
        let p = write_tmp("voice", &[0xff, 0xf1, 0x60, 0x40]);
        assert_eq!(mime(&p), "audio/aac");
        assert_eq!(ext(&p), "aac");
    }

    #[test]
    fn detects_jpeg_and_png() {
        let j = write_tmp("j", &[0xff, 0xd8, 0xff, 0xe0]);
        assert_eq!(mime(&j), "image/jpeg");
        let n = write_tmp("n", &[0x89, b'P', b'N', b'G', 0, 0, 0, 0]);
        assert_eq!(mime(&n), "image/png");
    }

    #[test]
    fn detects_jxl_codestream_and_container() {
        // Raw codestream — what Zalo actually writes.
        let raw = write_tmp("jxlraw", &[0xff, 0x0a, 0xfa, 0x27, 0x68, 0x78]);
        assert_eq!(mime(&raw), "image/jxl");
        assert!(needs_transcode(mime(&raw)));

        let mut boxed = vec![0u8; 16];
        boxed[0..4].copy_from_slice(&12u32.to_be_bytes());
        boxed[4..12].copy_from_slice(b"JXL \r\n\x87\n");
        let p = write_tmp("jxlbox", &boxed);
        assert_eq!(mime(&p), "image/jxl");
    }

    #[test]
    fn magic_beats_a_lying_extension() {
        // 60 files under richThumb/ are named .jpg but are really PNG.
        let mut p = std::env::temp_dir();
        p.push("myzalo_sniff_test_liar.jpg");
        std::fs::write(&p, [0x89, b'P', b'N', b'G', 0, 0, 0, 0]).unwrap();
        assert_eq!(mime(&p), "image/png");
    }

    #[test]
    fn detects_documents() {
        assert_eq!(mime(&write_tmp("pdf", b"%PDF-1.7")), "application/pdf");
        assert_eq!(
            mime(&write_tmp("docx", &[b'P', b'K', 0x03, 0x04, 0, 0])),
            "application/zip"
        );
        assert_eq!(
            ext(&write_tmp("doc", &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1])),
            "doc"
        );
    }

    #[test]
    fn falls_back_to_extension_then_octet_stream() {
        let mut p = std::env::temp_dir();
        p.push("myzalo_sniff_test_fallback.webm");
        std::fs::write(&p, b"nonsense payload").unwrap();
        assert_eq!(mime(&p), "video/webm");

        let unknown = write_tmp("unknown", b"nonsense payload");
        assert_eq!(mime(&unknown), "application/octet-stream");
        assert_eq!(ext(&unknown), "bin");
    }

    #[test]
    fn detects_riff_family() {
        let mut webp = b"RIFF\0\0\0\0WEBP".to_vec();
        webp.resize(16, 0);
        assert_eq!(mime(&write_tmp("webp", &webp)), "image/webp");
        let mut wav = b"RIFF\0\0\0\0WAVE".to_vec();
        wav.resize(16, 0);
        assert_eq!(mime(&write_tmp("wav", &wav)), "audio/wav");
    }
}
