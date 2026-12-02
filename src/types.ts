// Mirror of the Rust serde types returned over IPC. Keep in sync with
// src-tauri/src/services and src-tauri/src/reader.

export interface SourceInfo {
  id: string;
  displayName: string;
  root: string | null;
  installed: boolean;
  version: string | null;
  details: [string, string][];
}

export type Category =
  | "database"
  | "cache"
  | "avatar"
  | "sticker"
  | "download"
  | "log"
  | "image"
  | "video"
  | "audio"
  | "json"
  | "config"
  | "binary"
  | "other";

export interface FileEntry {
  name: string;
  path: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  modified: number | null;
  category: string;
  extension: string | null;
}

export interface TreeNode {
  // FileEntry fields are flattened onto the node.
  name: string;
  path: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  modified: number | null;
  category: string;
  extension: string | null;
  children: TreeNode[];
  truncated: boolean;
}

export interface CategoryStat {
  count: number;
  size: number;
}

export interface ScanStats {
  root: string;
  totalFiles: number;
  totalDirs: number;
  totalSize: number;
  byCategory: Record<string, CategoryStat>;
}

export interface FileMetadata {
  name: string;
  path: string;
  category: string;
  size: number;
  modified: number | null;
  created: number | null;
  extension: string | null;
  isDir: boolean;
  previewKind: "json" | "text" | "hex" | "none";
  jsonPreview: unknown | null;
  textPreview: string | null;
  previewTruncated: boolean;
}

export interface BinaryInfo {
  size: number;
  magicHex: string;
  detectedType: string;
  entropy: number;
  likelyEncrypted: boolean;
  likelyCompressed: boolean;
}

export interface TableInfo {
  name: string;
  kind: string;
  rowCount: number;
}

export interface ColumnInfo {
  cid: number;
  name: string;
  dataType: string;
  notNull: boolean;
  primaryKey: boolean;
  defaultValue: string | null;
}

export interface QueryResult {
  columns: string[];
  rows: unknown[][];
  totalRows: number;
  offset: number;
  limit: number;
}

export interface ImageData {
  mime: string;
  dataUri: string;
  width: number;
  height: number;
  isThumbnail: boolean;
}

/** Poster frame extracted from a video by the backend. */
export interface VideoThumbData {
  dataUri: string;
  width: number;
  height: number;
  /** Clip length in seconds, when the container reports one. */
  duration: number | null;
  /** True when it came from the on-disk cache rather than a fresh decode. */
  cached: boolean;
}

// ---- Chat model ----

export interface Contact {
  id: string;
  kind: "direct" | "group" | string;
  name: string;
  avatarUrl: string | null;
}

export interface Conversation {
  id: string;
  kind: "direct" | "group" | "unknown" | string;
  name: string;
  avatarUrl: string | null;
  imageCount: number;
  videoCount: number;
  voiceCount: number;
  fileCount: number;
  totalSize: number;
  firstActivity: number | null;
  lastActivity: number | null;
}

export type MediaKind = "image" | "video" | "voice" | "file" | "sticker";

export interface MediaItem {
  path: string;
  fileName: string;
  kind: MediaKind;
  size: number;
  modified: number | null;
  extension: string | null;
}

export interface MediaPage {
  items: MediaItem[];
  total: number;
  offset: number;
  limit: number;
}

export interface ExportSummary {
  dest: string;
  exported: number;
  failed: number;
  totalBytes: number;
  errors: string[];
}
