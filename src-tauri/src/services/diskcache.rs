//! Small content-derived disk cache for generated media (video posters,
//! transcoded images).
//!
//! Everything cached here is *derived* and re-creatable, so entries are keyed by
//! the identity of the source file (path + mtime + size) plus whatever
//! parameters shaped the output. Nothing is ever invalidated explicitly: editing
//! or replacing a source file changes its key, and stale entries are simply
//! never read again.
//!
//! Lives under the app cache directory, which the OS is free to purge.

use std::path::{Path, PathBuf};

use crate::error::AppResult;

pub struct DiskCache {
    dir: PathBuf,
}

impl DiskCache {
    /// A named sub-cache under `root` (the app cache dir). Nothing is created
    /// until the first `put`.
    pub fn new(root: &Path, name: &str) -> Self {
        Self {
            dir: root.join(name),
        }
    }

    /// Key for `source`, salted with the parameters that shaped the output
    /// (e.g. the requested pixel size) so variants don't collide.
    pub fn key(&self, source: &Path, salt: &[&[u8]]) -> AppResult<String> {
        let meta = std::fs::metadata(source)?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        // FNV-1a. Not cryptographic — it only has to make a stale hit
        // practically impossible, and a collision would just show the wrong
        // (still valid) picture.
        let name = source.to_string_lossy();
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for chunk in [name.as_bytes(), &mtime.to_le_bytes(), &meta.len().to_le_bytes()]
            .into_iter()
            .chain(salt.iter().copied())
        {
            for b in chunk {
                h ^= *b as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
        Ok(format!("{h:016x}"))
    }

    /// Cached bytes for `key`, or `None` on a miss. An empty file counts as a
    /// miss — that's what a half-written entry looks like.
    pub fn get(&self, key: &str, ext: &str) -> Option<Vec<u8>> {
        let bytes = std::fs::read(self.path_of(key, ext)).ok()?;
        (!bytes.is_empty()).then_some(bytes)
    }

    /// Store bytes, best-effort: a full disk or a purged cache dir only costs
    /// the next run a regeneration, so failures are swallowed.
    pub fn put(&self, key: &str, ext: &str, bytes: &[u8]) {
        if std::fs::create_dir_all(&self.dir).is_ok() {
            let _ = std::fs::write(self.path_of(key, ext), bytes);
        }
    }

    fn path_of(&self, key: &str, ext: &str) -> PathBuf {
        self.dir.join(format!("{key}.{ext}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("myzalo_diskcache_{name}"));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn round_trips_and_misses() {
        let root = temp_dir("roundtrip");
        let cache = DiskCache::new(&root, "posters");
        let src = root.join("src.bin");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&src, b"source bytes").unwrap();

        let key = cache.key(&src, &[]).unwrap();
        assert_eq!(cache.get(&key, "jpg"), None);
        cache.put(&key, "jpg", b"generated");
        assert_eq!(cache.get(&key, "jpg").unwrap(), b"generated");
        // A different extension is a different entry.
        assert_eq!(cache.get(&key, "png"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn salt_separates_variants() {
        let root = temp_dir("salt");
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("src.bin");
        std::fs::write(&src, b"x").unwrap();
        let cache = DiskCache::new(&root, "c");

        let a = cache.key(&src, &[&320u32.to_le_bytes()]).unwrap();
        let b = cache.key(&src, &[&640u32.to_le_bytes()]).unwrap();
        assert_ne!(a, b);
        assert_eq!(a, cache.key(&src, &[&320u32.to_le_bytes()]).unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn key_follows_file_content() {
        let root = temp_dir("content");
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("src.bin");
        std::fs::write(&src, b"one").unwrap();
        let cache = DiskCache::new(&root, "c");
        let before = cache.key(&src, &[]).unwrap();

        // Different length ⇒ different key, even within the same mtime second.
        std::fs::write(&src, b"one plus more").unwrap();
        assert_ne!(before, cache.key(&src, &[]).unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_source_is_an_error() {
        let root = temp_dir("missing");
        let cache = DiskCache::new(&root, "c");
        assert!(cache.key(&root.join("nope"), &[]).is_err());
    }
}
