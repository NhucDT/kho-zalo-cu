// Typed wrappers around Tauri IPC commands. This is the *only* module that
// calls `invoke`; components import from here so the IPC surface stays small
// and discoverable.

import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type {
  BinaryInfo,
  ColumnInfo,
  Contact,
  Conversation,
  ExportSummary,
  FileEntry,
  FileMetadata,
  ImageData,
  MediaItem,
  MediaPage,
  QueryResult,
  ScanStats,
  SourceInfo,
  TableInfo,
  TreeNode,
  VideoThumbData,
} from "./types";

export const api = {
  // Sources
  listSources: () => invoke<SourceInfo[]>("list_sources"),
  detectSource: (id: string) => invoke<SourceInfo>("detect_source", { id }),
  selectSource: (id: string) => invoke<SourceInfo>("select_source", { id }),
  allowedRoots: () => invoke<string[]>("allowed_roots"),

  // Filesystem
  listDir: (path: string) => invoke<FileEntry[]>("list_dir", { path }),
  scanTree: (path: string, maxDepth?: number) =>
    invoke<TreeNode>("scan_tree", { path, maxDepth }),
  scanStats: (path: string) => invoke<ScanStats>("scan_stats", { path }),

  // Metadata / binary
  loadMetadata: (path: string) => invoke<FileMetadata>("load_metadata", { path }),
  analyzeBinary: (path: string) => invoke<BinaryInfo>("analyze_binary", { path }),

  // Database
  dbIsSqlite: (path: string) => invoke<boolean>("db_is_sqlite", { path }),
  dbListTables: (path: string) => invoke<TableInfo[]>("db_list_tables", { path }),
  dbTableSchema: (path: string, table: string) =>
    invoke<ColumnInfo[]>("db_table_schema", { path, table }),
  dbReadRows: (path: string, table: string, limit?: number, offset?: number) =>
    invoke<QueryResult>("db_read_rows", { path, table, limit, offset }),

  // Media
  loadImage: (path: string, maxDim?: number) =>
    invoke<ImageData>("load_image", { path, maxDim }),
  videoThumbnail: (path: string, maxEdge?: number) =>
    invoke<VideoThumbData>("video_thumbnail", { path, maxEdge }),
  videoThumbnailsAvailable: () => invoke<boolean>("video_thumbnails_available"),

  // Chat
  listContacts: () => invoke<Contact[]>("list_contacts"),
  listConversations: (refresh = false) => invoke<Conversation[]>("list_conversations", { refresh }),
  conversationMedia: (
    conversationId: string,
    kinds?: string[],
    offset?: number,
    limit?: number
  ) => invoke<MediaPage>("conversation_media", { conversationId, kinds, offset, limit }),
  conversationAllMedia: (conversationId: string, kinds?: string[]) =>
    invoke<MediaItem[]>("conversation_all_media", { conversationId, kinds }),

  // Export ("save memories")
  exportMedia: (paths: string[], folderName: string, tzOffsetMin: number) =>
    invoke<ExportSummary>("export_media", { paths, folderName, tzOffsetMin }),

  // Kho Zalo cũ: dời media của một cuộc trò chuyện vào thư mục _cho-xoa
  discardConversation: (conversationId: string) =>
    invoke<number>("discard_conversation", { conversationId }),
  restoreConversation: (conversationId: string) =>
    invoke<number>("restore_conversation", { conversationId }),
  khoMarks: () => invoke<Record<string, { status: string; name: string }>>("kho_marks"),
  khoSetStatus: (conversationId: string, status: string) =>
    invoke<void>("kho_set_status", { conversationId, status }),
  khoSetName: (conversationId: string, name: string) =>
    invoke<void>("kho_set_name", { conversationId, name }),
  khoTrashInfo: () => invoke<{ files: number; bytes: number; path: string }>("kho_trash_info"),
  khoSync: () =>
    invoke<{ copied: number; bytes: number; skipped: number; failed: number; sources: string[]; notes: string[] }>(
      "kho_sync"
    ),
  khoLiveIds: () => invoke<string[]>("kho_live_ids"),
  khoDeepList: () => invoke<Conversation[]>("kho_deep_list"),
  khoMeta: () => invoke<{ lastExport: number; lastSync: number }>("kho_meta"),
  khoMarkExported: () => invoke<unknown>("kho_mark_exported"),
  khoSchedule: (enable?: boolean) => invoke<boolean>("kho_schedule", { enable }),
  khoEmptyTrash: () => invoke<{ files: number; bytes: number; path: string }>("kho_empty_trash"),
};

/**
 * Turn a validated absolute media path into a `media://` URL served by the
 * custom Rust scheme (correct MIME from magic bytes + HTTP Range for video
 * seeking; no base64). Each path segment is percent-encoded but the "/"
 * separators are preserved so the backend can reconstruct the absolute path.
 * The path is re-validated against the allowed source root on the Rust side.
 *
 * `maxEdge` asks the backend to fit the image inside that many pixels. It only
 * takes effect for formats that have to be re-encoded anyway (JPEG XL, which is
 * how Zalo stores most pictures) — worth passing for 150px tiles so they don't
 * each decode a multi-megapixel original, and worth omitting for the lightbox.
 */
export function assetUrl(path: string, maxEdge?: number): string {
  // convertFileSrc gives `media://localhost/<path>` on macOS/Linux and
  // `http://media.localhost/<path>` on Windows (WebView2 can't load custom
  // schemes directly), and encodes Windows paths (`F:\...`) safely.
  const query = maxEdge ? `?max=${maxEdge}` : "";
  return `${convertFileSrc(path, "media")}${query}`;
}

/** Normalize a rejected invoke into a readable message. */
export function errMessage(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}
