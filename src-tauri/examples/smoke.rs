//! Standalone smoke test that exercises the service + reader layers against the
//! real on-disk data (no Tauri runtime needed). Run with:
//!   cargo run --example smoke
//!
//! It proves detection, read-only SQLite access, binary/entropy analysis, and
//! scanning all work on the actual ZaloData directory.

use std::path::{Path, PathBuf};

use my_zalo_lib::testkit::{binary, database, exporter, reader, scanner, sniff, transcode, video};

fn main() {
    println!("== source detection ==");
    let sources = reader::registry();
    let mut root = None;
    for r in &sources {
        let info = r.detect();
        println!(
            "  {} [{}] installed={} version={:?}",
            info.display_name, info.id, info.installed, info.version
        );
        for (k, v) in &info.details {
            println!("     - {k}: {v}");
        }
        // First installed source wins (Zalo), so the Zalo-specific sections
        // below use the Zalo root. Telegram is tested via its own detect().
        if info.installed && root.is_none() {
            root = info.root.clone();
        }
    }

    let Some(root) = root else {
        println!("no installed source found; nothing more to test.");
        return;
    };
    let root = Path::new(&root);

    println!("\n== top-level listing ==");
    match scanner::list_dir(root) {
        Ok(entries) => {
            for e in entries.iter().take(8) {
                println!("  {:>10}  {:8}  {}", e.size, e.category, e.name);
            }
            println!("  ... {} entries total", entries.len());
        }
        Err(e) => println!("  ERROR: {e}"),
    }

    println!("\n== scanning readable SQLite databases ==");
    // Walk a couple of known-plain DB locations and try to read them.
    let candidates = [
        root.join("databases/Databases.db"),
        root.join("Database/_production/Storage.db"),
        root.join("Database/_production/Trust.db"),
    ];
    for db in candidates {
        if !db.exists() {
            continue;
        }
        print!("  {} -> ", db.file_name().unwrap().to_string_lossy());
        if !database::is_sqlite(&db) {
            println!("not plain SQLite (encrypted?)");
            continue;
        }
        match database::list_tables(&db) {
            Ok(tables) => {
                let names: Vec<String> = tables.iter().map(|t| format!("{}({})", t.name, t.row_count)).collect();
                println!("{} tables: {}", tables.len(), names.join(", "));
            }
            Err(e) => println!("ERROR: {e}"),
        }
    }

    println!("\n== entropy check on encrypted message stores (ftsm_*.db) ==");
    if let Ok(entries) = scanner::list_dir(root) {
        for e in entries.iter().filter(|e| e.name.starts_with("ftsm_") && e.name.ends_with(".db")) {
            match binary::analyze(Path::new(&e.path)) {
                Ok(info) => println!(
                    "  {}: entropy={:.3} detected={} encrypted={}",
                    e.name, info.entropy, info.detected_type, info.likely_encrypted
                ),
                Err(err) => println!("  {}: ERROR {err}", e.name),
            }
        }
    }

    println!("\n== contact directory (info-cache) ==");
    let zalo = &sources[0];
    match zalo.load_contacts(root) {
        Ok(contacts) => {
            println!("  {} contacts resolved", contacts.len());
            for c in contacts.iter().take(4) {
                println!("     [{}] {} (avatar: {})", c.kind, c.name, c.avatar_url.is_some());
            }
        }
        Err(e) => println!("  ERROR: {e}"),
    }

    println!("\n== conversations with local media ==");
    match zalo.list_conversations(root) {
        Ok(convs) => {
            for c in &convs {
                println!(
                    "  [{}] {} — {} img, {} video, {} voice, {} file · {} · last={:?}",
                    c.kind, c.name, c.image_count, c.video_count, c.voice_count, c.file_count,
                    human(c.total_size), c.last_activity
                );
            }
            // Show a media page for the first conversation.
            if let Some(first) = convs.first() {
                println!("\n== timeline page (conv '{}', first 5) ==", first.name);
                match zalo.conversation_media(root, &first.id, &[], 0, 5) {
                    Ok(page) => {
                        println!("  total items: {}", page.total);
                        for it in &page.items {
                            println!("     {:>6} {:8} {}", human(it.size), it.kind, it.file_name);
                        }
                    }
                    Err(e) => println!("  ERROR: {e}"),
                }
            }
        }
        Err(e) => println!("  ERROR: {e}"),
    }

    println!("\n== all-media fetch + year span (drives the year/month filter) ==");
    if let Ok(convs) = zalo.list_conversations(root) {
        if let Some(first) = convs.first() {
            match zalo.conversation_all_media(root, &first.id, &[]) {
                Ok(all) => {
                    let mut years: std::collections::BTreeMap<i64, u32> = Default::default();
                    for it in &all {
                        if let Some(m) = it.modified {
                            // Rough UTC year; enough to prove multi-year spread.
                            let year = 1970 + (m as i64) / 31_557_600;
                            *years.entry(year).or_default() += 1;
                        }
                    }
                    println!("  '{}': {} items total", first.name, all.len());
                    for (y, n) in &years {
                        println!("     {y}: {n}");
                    }
                }
                Err(e) => println!("  ERROR: {e}"),
            }
        }
    }

    println!("\n== Telegram reader ==");
    if let Some(tg) = reader::reader_by_id("telegram") {
        let info = tg.detect();
        println!(
            "  detected: installed={} root={:?}",
            info.installed, info.root
        );
        for (k, v) in &info.details {
            println!("     - {k}: {v}");
        }
        if let Some(tgroot) = info.root.as_deref() {
            let tgroot = Path::new(tgroot);
            match tg.list_conversations(tgroot) {
                Ok(convs) => {
                    for c in &convs {
                        println!(
                            "  [{}] {} — {} ảnh, {} video, {} ghi âm · {}",
                            c.kind, c.name, c.image_count, c.video_count, c.voice_count,
                            human(c.total_size)
                        );
                        if let Ok(all) = tg.conversation_all_media(tgroot, &c.id, &[]) {
                            let mut years: std::collections::BTreeMap<i64, u32> = Default::default();
                            for it in &all {
                                if let Some(m) = it.modified {
                                    *years.entry(1970 + (m as i64) / 31_557_600).or_default() += 1;
                                }
                            }
                            println!("     tổng {} mục; phân bố năm:", all.len());
                            for (y, n) in &years {
                                println!("        {y}: {n}");
                            }
                        }
                    }
                }
                Err(e) => println!("  ERROR: {e}"),
            }
        }
    }

    println!("\n== media coverage: every format present on this machine ==");
    {
        // Walk the whole source and bucket files by what they *actually are*
        // (magic bytes) crossed with how the timeline classifies them. Then
        // prove one sample of each renderable bucket really produces pixels.
        //
        // The check that matters: nothing image- or video-shaped may fall into
        // the "dropped" bucket, because those items never reach the UI at all.
        use std::collections::BTreeMap;

        let cache = std::env::temp_dir().join("myzalo_coverage_smoke");
        let _ = std::fs::remove_dir_all(&cache);

        let mut buckets: BTreeMap<(String, &'static str), (usize, PathBuf)> = BTreeMap::new();
        for entry in walkdir_files(root) {
            let fmt = sniff::detect(&entry);
            let kind = reader::classify_media(&entry)
                .map(|k| format!("{k:?}").to_lowercase())
                .unwrap_or_else(|| "DROPPED".to_string());
            let slot = buckets
                .entry((kind, fmt.mime))
                .or_insert_with(|| (0, entry.clone()));
            slot.0 += 1;
        }

        let mut dropped_media = 0usize;
        for ((kind, mime), (count, sample)) in &buckets {
            let name = sample.file_name().unwrap_or_default().to_string_lossy();
            let renderable = mime.starts_with("image/") || mime.starts_with("video/");

            // Anything renderable that the timeline drops is a bug: the user
            // would simply never see that file.
            if kind == "DROPPED" && renderable {
                dropped_media += count;
                println!("  !! {count:5} {mime:22} {kind:8} NOT SHOWN — e.g. {name}");
                continue;
            }

            // Verify the way the app actually treats the item — by its
            // classified kind, not its raw MIME. An extensionless JPEG that
            // Zalo filed under `file/` was *sent* as an attachment, so it is
            // listed rather than rendered.
            let verdict = if kind == "DROPPED" {
                "not media (ok)".to_string()
            } else if kind == "image" || kind == "sticker" {
                // Decode + re-encode at tile size, then read it back to be sure
                // the bytes we'd hand the webview are a real picture.
                match transcode::for_webview(sample, Some(320), &cache) {
                    Ok(out) => match image::load_from_memory(&out.bytes) {
                        Ok(img) => format!("→ {} {}x{}", out.mime, img.width(), img.height()),
                        Err(e) => format!("BROKEN re-encode: {e}"),
                    },
                    Err(e) => format!("FAILED: {e}"),
                }
            } else if kind == "video" {
                match video::thumbnail(sample, 320, &cache) {
                    Ok(t) => format!(
                        "→ poster {}x{} dur={}",
                        t.width,
                        t.height,
                        t.duration.map(|d| format!("{d:.1}s")).unwrap_or("?".into())
                    ),
                    Err(e) => format!("FAILED: {e}"),
                }
            } else {
                // Audio plays natively once the MIME is right; documents are
                // listed, not rendered.
                "served as-is".to_string()
            };
            println!("  {count:5} {mime:22} {kind:8} {verdict}   e.g. {name}");
        }

        if dropped_media == 0 {
            println!("  OK: every image/video on disk reaches the timeline.");
        } else {
            println!("  WARNING: {dropped_media} image/video files are not shown!");
        }
        let _ = std::fs::remove_dir_all(&cache);
    }

    println!("\n== video poster frames (thumbnails) ==");
    {
        println!("  ffmpeg available: {}", video::is_available());
        let cache = std::env::temp_dir().join("myzalo_thumb_smoke");
        let _ = std::fs::remove_dir_all(&cache);

        // Real conversation videos — extensionless files with no MIME hint.
        let clips: Vec<String> = zalo
            .list_conversations(root)
            .ok()
            .into_iter()
            .flatten()
            .filter(|c| c.video_count > 0)
            .filter_map(|c| zalo.conversation_all_media(root, &c.id, &["video".into()]).ok())
            .flatten()
            .take(4)
            .map(|i| i.path)
            .collect();

        if clips.is_empty() {
            println!("  no local videos in any conversation; skipped.");
        }
        for path in &clips {
            let name = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
            let cold = std::time::Instant::now();
            match video::thumbnail(Path::new(path), 320, &cache) {
                Ok(t) => {
                    let cold = cold.elapsed();
                    let warm = std::time::Instant::now();
                    let again = video::thumbnail(Path::new(path), 320, &cache);
                    println!(
                        "  {name}: {}x{} dur={} jpeg~{} cold={cold:?} warm={:?} (cache hit: {})",
                        t.width,
                        t.height,
                        t.duration.map(|d| format!("{d:.1}s")).unwrap_or("?".into()),
                        human(t.data_uri.len() as u64),
                        warm.elapsed(),
                        again.map(|a| a.cached).unwrap_or(false),
                    );
                }
                Err(e) => println!("  {name}: ERROR: {e}"),
            }
        }
        let _ = std::fs::remove_dir_all(&cache);
    }

    println!("\n== export (save memories) — copy a few real files ==");
    {
        // Grab a handful of media from the first Zalo conversation: some images
        // plus an extensionless video, to prove ext-from-magic on export.
        let mut sample: Vec<String> = Vec::new();
        match zalo.list_conversations(root) {
            Ok(convs) => {
                println!("  (debug) convs={}", convs.len());
                if let Some(first) = convs.first() {
                    match zalo.conversation_all_media(root, &first.id, &[]) {
                        Ok(all) => {
                            println!("  (debug) all[{}]={}", first.name, all.len());
                            sample.extend(all.iter().filter(|i| i.kind == "image").take(3).map(|i| i.path.clone()));
                            sample.extend(all.iter().filter(|i| i.kind == "video").take(2).map(|i| i.path.clone()));
                        }
                        Err(e) => println!("  (debug) all err: {e}"),
                    }
                }
            }
            Err(e) => println!("  (debug) convs err: {e}"),
        }
        let dest = std::env::temp_dir().join("myzalo_export_smoke");
        let _ = std::fs::remove_dir_all(&dest);
        match exporter::export_to(sample.clone(), root.to_path_buf(), dest.clone(), -420) {
            Ok(s) => {
                println!("  yêu cầu {} tệp -> exported={} failed={} ({} bytes)", sample.len(), s.exported, s.failed, s.total_bytes);
                println!("  cây thư mục kết quả:");
                for e in walkdir_lite(&dest, &dest) {
                    println!("     {e}");
                }
            }
            Err(e) => println!("  ERROR: {e}"),
        }
        let _ = std::fs::remove_dir_all(&dest);
    }

    println!("\nOK");
}

/// Tiny recursive lister (avoid pulling walkdir into the example). Paths are
/// shown relative to `top` so nested month folders are visible.
fn walkdir_lite(dir: &Path, top: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walkdir_lite(&p, top));
            } else {
                out.push(p.strip_prefix(top).unwrap_or(&p).display().to_string());
            }
        }
    }
    out.sort();
    out
}

fn human(bytes: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1}{}", U[i])
}

/// Every regular file under `dir`, recursively. The example avoids pulling in
/// walkdir, so this is the hand-rolled version.
fn walkdir_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(t) if t.is_file() => out.push(p),
                _ => {}
            }
        }
    }
    out
}
