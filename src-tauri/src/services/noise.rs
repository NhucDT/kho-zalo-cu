//! Tệp "fileNoise" của Zalo PC: 100 byte đầu bị XOR với 0x93 và có thêm 6 byte
//! đuôi `\x07zAlO\x07`. Phần còn lại là tệp gốc (ảnh, PDF, Excel, video…).
//! (Xác định từ tệp thật ngày 02/12/2026: một .xlsx và một bplist.)

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MARK: &[u8; 6] = b"\x07zAlO\x07";
const HEAD_LEN: u64 = 100;
const KEY: u8 = 0x93;

/// Tệp có đuôi đánh dấu của Zalo không?
pub fn is_noised(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return false };
    if len < MARK.len() as u64 + 4 {
        return false;
    }
    let mut tail = [0u8; 6];
    f.seek(SeekFrom::End(-6)).is_ok() && f.read_exact(&mut tail).is_ok() && &tail == MARK
}

/// Đọc `n` byte đầu đã giải (để nhận dạng định dạng).
pub fn plain_head(path: &Path, n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    let got = std::fs::File::open(path).and_then(|mut f| f.read(&mut buf)).unwrap_or(0);
    buf.truncate(got);
    for b in buf.iter_mut().take(HEAD_LEN as usize) {
        *b ^= KEY;
    }
    buf
}

/// Chép bản đã giải của `src` sang `dest`.
pub fn decode_to(src: &Path, dest: &Path) -> std::io::Result<u64> {
    let mut f = std::fs::File::open(src)?;
    let len = f.metadata()?.len().saturating_sub(MARK.len() as u64);
    let mut out = std::io::BufWriter::new(std::fs::File::create(dest)?);
    let mut buf = vec![0u8; 1 << 16];
    let mut done = 0u64;
    while done < len {
        let want = buf.len().min((len - done) as usize);
        let got = f.read(&mut buf[..want])?;
        if got == 0 {
            break;
        }
        for (i, b) in buf[..got].iter_mut().enumerate() {
            if done + (i as u64) < HEAD_LEN {
                *b ^= KEY;
            } else {
                break;
            }
        }
        out.write_all(&buf[..got])?;
        done += got as u64;
    }
    out.flush()?;
    Ok(done)
}

/// Đường dẫn đọc được: chính tệp nếu không bị "noise", còn không thì bản đã
/// giải nằm trong bộ nhớ đệm của app (tạo một lần, dùng lại).
pub fn plain_path(path: &Path, cache_root: &Path) -> PathBuf {
    if !is_noised(path) {
        return path.to_path_buf();
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    if let Ok(md) = std::fs::metadata(path) {
        md.len().hash(&mut h);
        md.modified().ok().hash(&mut h);
    }
    let dir = cache_root.join("giai-noise");
    let dest = dir.join(format!("{:016x}", h.finish()));
    if dest.is_file() {
        return dest;
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return path.to_path_buf();
    }
    let tmp = dir.join(format!("{:016x}.tmp{}", h.finish(), std::process::id()));
    match decode_to(path, &tmp).and_then(|_| std::fs::rename(&tmp, &dest)) {
        Ok(()) => dest,
        Err(_) => {
            let _ = std::fs::remove_file(&tmp);
            if dest.is_file() { dest } else { path.to_path_buf() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_head_and_strips_trailer() {
        let dir = std::env::temp_dir().join(format!("khozalo-noise-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut plain = vec![0xFFu8, 0xD8, 0xFF, 0xE0];
        plain.extend((0..500u32).map(|i| (i % 251) as u8));
        let mut noised: Vec<u8> = plain.iter().enumerate().map(|(i, b)| if i < 100 { b ^ 0x93 } else { *b }).collect();
        noised.extend_from_slice(MARK);
        let src = dir.join("abc");
        std::fs::write(&src, &noised).unwrap();
        assert!(is_noised(&src));
        assert_eq!(crate::services::sniff::mime(&src), "image/jpeg");
        let out = plain_path(&src, &dir.join("cache"));
        assert_ne!(out, src);
        assert_eq!(std::fs::read(&out).unwrap(), plain);
        let normal = dir.join("n.jpg");
        std::fs::write(&normal, &plain).unwrap();
        assert!(!is_noised(&normal));
        assert_eq!(plain_path(&normal, &dir), normal);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
