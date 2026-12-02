# my-zalo — Local Chat-App Data Explorer

A **read-only** Tauri v2 desktop app that inspects the local data directory of
desktop chat apps (starting with **Zalo Desktop**) on your own machine. It lists
the folder tree, classifies files, reads unencrypted SQLite databases, previews
images/media and metadata, and flags encrypted blobs — without ever writing,
modifying, or transmitting anything.

> This tool reads only your own local data. It does not decrypt, bypass, or
> circumvent any app's security. Encrypted data stays encrypted.

## Stack

| Layer            | Tech                              |
| ---------------- | --------------------------------- |
| Desktop shell    | Tauri v2                          |
| Frontend         | React 18 + TypeScript + Vite      |
| Backend          | Rust (services + reader adapters) |
| SQLite (read-only) | rusqlite (bundled)              |
| Scanning         | walkdir                           |
| Images/thumbnails| image                             |
| Async            | tokio (via Tauri), spawn_blocking |

## Running

```bash
npm install
npm run app:dev      # launches the Tauri dev app (Rust + Vite)
# build a distributable:
npm run app:build
```

**Optional:** `ffmpeg` on `PATH` (`brew install ffmpeg`) enables video poster
frames in the media timeline — see [Media serving](#media-serving--privacy).
Without it, video tiles fall back to an in-webview capture that usually can't
produce a frame, and show a placeholder. Set `MYZALO_FFMPEG` to point at a
specific binary.

Verify the backend against real data without launching the GUI:

```bash
cd src-tauri && cargo run --example smoke
```

## Views

The app has three tabs:

1. **Trò chuyện (Chat)** — a messenger-style view. Left: conversation list
   (resolved to real contact/group names + counts). Center: a media timeline
   grouped into day sections, rendered as chat bubbles — image tiles, inline
   video players, voice-note audio players, and file cards — newest first, with
   "load more" paging and a full-screen lightbox. Filter chips switch between
   All / Images / Videos / Voice / Files.
2. **Duyệt tệp (Browse)** — the raw file tree + SQLite/binary/media inspector.
3. **Thống kê (Stats)** — per-category counts and sizes across the whole source.

The chat timeline also has a **"Lưu kỷ niệm" (export)** button: it copies the
currently-filtered media (kind + year + month) out to
`~/Downloads/my-zalo-export/<name>/<YYYY-MM>/`, giving extensionless files a
correct extension from magic bytes. This is the only feature that writes to
disk, and it only ever writes to that fresh folder — never into the source. Its
purpose is durability: Zalo/Telegram can clear their media caches at any time, so
exporting preserves the photos/videos outside the app. (Writing to `~/Downloads`
may trigger a one-time macOS permission prompt for an unsigned build.)

> **Why a media timeline and not message text?** Zalo encrypts the message
> databases, so text isn't recoverable. But every shared photo/video/voice/file
> is stored unencrypted, per-conversation, with real file timestamps — enough to
> reconstruct a chronological, chat-like view. Contact names and group names come
> from the unencrypted `info-cache` table in `Storage.db`.

### Media serving & privacy

- Images/video/voice stream through a **custom `media://` URI scheme**
  (`src-tauri/src/protocol.rs`). Zalo stores videos and voice notes with **no
  file extension** (numeric names), which breaks the built-in asset protocol —
  it infers MIME from the extension, so `<video>`/`<audio>` get no
  `video/mp4` / `audio/aac` type and refuse to play. The custom scheme instead
  detects the MIME from the file's **magic bytes** (`services/sniff.rs`) and
  implements HTTP **Range** requests (needed for WebKit video seeking). Requests
  are answered on the blocking pool, so decoding an image or reading a 27 MB
  video never stalls the UI thread. Every request is re-validated against the
  allowed source root.
- The extension is never trusted, in **either** direction: names can be missing
  (all 179 videos, all 7 voice notes, all 68 attachments) or simply wrong (60
  files under `richThumb/` are named `.jpg` but hold PNG, 4 hold WebP). Decoding
  goes through content sniffing rather than `image::open`, which picks its
  decoder from the filename.
- **JPEG XL images are decoded in the backend** (`services/transcode.rs`, via the
  pure-Rust `jxl-oxide`). This matters more than it sounds: 2494 of Zalo's ~4600
  pictures are raw JXL codestreams, which WebKit renders as nothing — over half
  the gallery was blank. The `media://` handler re-encodes them to JPEG (or PNG
  when there's transparency) on the way out, so the frontend just points an
  `<img>` at any picture. `?max=<px>` fits the result inside a pixel box, which
  is how 150px tiles avoid decoding multi-megapixel originals; the lightbox omits
  it for full resolution. Disk-cached per size variant: ~20–50 ms cold, instant
  after.
- **Video poster frames** are extracted in the backend
  (`src-tauri/src/services/video.rs`), not the webview. A `media://` video is
  cross-origin to the page, so drawing it into a `<canvas>` runs into tainting
  and CORS rules (it produced no frames at all here) — and decoding dozens of
  clips inside WebKit stalls scrolling. Instead one frame is pulled out with **ffmpeg**
  (seeking ~a second in, since frame 0 of a Zalo clip is often black) and the
  JPEG is cached on disk under the app cache dir, keyed by path + mtime + size.
  A conversation is decoded once, ever: ~50 ms cold, ~0.2 ms warm. Clip length
  comes from parsing `moov/mvhd` directly, so it works even on a cache hit.
- Avatars are rendered **offline** as colored initials. Zalo stores remote
  avatar URLs (zadn.vn), but the app does **not** fetch them — nothing leaves the
  machine. (The URL is exposed in the data model for a future opt-in.)
- Genuinely unreadable files fall back to a labeled placeholder tile instead of a
  broken image or a black rectangle.

Format coverage is verified against the real directory rather than assumed —
`cargo run --example smoke` buckets every file on disk by magic bytes × timeline
classification, renders one sample of each, and asserts that nothing image- or
video-shaped is silently dropped. Current state on a live install:

| stored as | count | shown as |
| --- | --- | --- |
| JPEG XL (`.jxl`) | 2494 | decoded → JPEG tile |
| JPEG | 2058 | as-is |
| PNG (mislabelled `.jpg`) | 60 | as-is |
| WebP (mislabelled `.jpg`) | 4 | as-is |
| MP4/H.264 (extensionless) | 179 | ffmpeg poster frame + duration |
| AAC voice (extensionless) | 7 | `<audio>` player |
| PDF / Word / Zip (extensionless) | 67 | attachment row, type from signature |
| Stickers (PNG/WebP/GIF) | 2235 | excluded from timelines by design |

## Architecture

```
React UI  ──invoke()──►  Tauri commands  ──►  Service layer      ──►  Filesystem
(src/)                   (commands.rs)        (services/*.rs)          (read-only)
                              │                     ▲
                              │                Reader adapters (reader/*.rs)
                         AppState path guard   ZaloReader, (future: Telegram…)
```

- **`src-tauri/src/services/`** — stateless, single-purpose modules:
  `scanner` (list/tree/stats), `classify` (categorization), `database`
  (read-only SQLite), `binary` (magic + Shannon entropy), `media`
  (images/thumbnails as data URIs), `metadata` (stat + typed preview).
- **`src-tauri/src/reader/`** — the pluggable `ChatReader` trait and per-app
  adapters. Add a source by implementing one trait and registering it in
  `registry()`. No command/UI changes needed.
- **`src-tauri/src/state.rs`** — the security core. Every path from the
  frontend is `canonicalize`d and checked against the allow-listed source root
  (`ensure_allowed`), so symlinks can't escape and arbitrary files can't be
  read. Least-privilege by construction.
- **`src-tauri/src/commands.rs`** — the entire IPC surface. Validates paths,
  offloads blocking work with `spawn_blocking` (UI never stalls), never opens
  files for writing.

The frontend has **no direct filesystem access** — the Tauri capability set is
minimal (`core:default` only) and all reads go through custom commands.

## What's actually in Zalo's data (observed on macOS, Zalo v5)

Path: `~/Library/Application Support/ZaloData`

| Data | State |
| ---- | ----- |
| `ftsm_*.db` (message stores, tens of thousands of rows) | **Encrypted** — all-zero header, entropy ≈ 7.98/8. Flagged, not readable. |
| `databases/Databases.db`, `Database/_production/{Storage,Trust,SecureLocalstorage,Qos}.db` | **Plain SQLite** — readable (schema + rows). |
| `media/` (stickers, ZaloDownloads, images) | Files on disk — browsable/previewable. |
| `config.json`, `*-config.json`, `*.log` | Plain JSON/text — previewable; version + DB schema info parsed. |

Zalo encrypts the conversation databases (see `db-enc` in
`database-config.json`), so message contents are **not** readable — the app
surfaces this honestly via the entropy analyzer rather than pretending
otherwise. Plenty of structured metadata, cache, and media remain readable.

## Sources

### Zalo Desktop
See the data table above — media is grouped per conversation and contact names
are readable, so the chat view reconstructs real per-person/-group timelines.

### Telegram Desktop (macOS App Store build, `ru.keepcoder.Telegram`)
Data root: `~/Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram/appstore`.
The message DB (`account-<id>/postbox/db/db_sqlite`) is **encrypted** (SQLite
header, encrypted pages) — chat text, chat list, and contact names are not
readable. But the flat media pool at `account-<id>/postbox/media/` stores
downloaded photos/videos/voice **unencrypted**, named by cloud-file id.

`TelegramReader` therefore surfaces **one merged media library per account** (a
single synthetic conversation) that the same timeline + year/month filter
renders like any other chat. Files are classified by **magic bytes** (names are
extensionless); incomplete downloads (`*_partial*`) and sidecars (`*.meta`) are
skipped, keeping only complete photos/videos/voice. There is no per-chat split
or contact names — that mapping lives in the encrypted Postbox, which the app
does not attempt to decrypt.

The cross-platform tdesktop build (`~/Library/Application Support/Telegram
Desktop/tdata`) is detected but its media is encrypted, so it yields no library.

## Extending to more apps

Implement `ChatReader` for the new source (candidate roots per-OS, version
detection, details, and the chat-model methods) and add it to
`reader::registry()`. The unified `SourceInfo`/`Conversation`/`MediaItem` model
and the generic frontend (source picker + chat timeline + year/month filter)
handle the rest — no UI changes needed, as demonstrated by `TelegramReader`.

## Risks / caveats

- Zalo's on-disk layout is undocumented and changes between versions; path
  hints in `classify.rs` and `reader/zalo.rs` are best-effort.
- macOS may gate access to some paths behind TCC/permissions depending on how
  the app is signed and launched.
