import { useEffect, useState } from "react";
import { api, errMessage } from "../api";
import type { BinaryInfo, FileEntry, FileMetadata, ImageData } from "../types";
import { formatBytes, formatTime } from "../format";
import { DatabaseViewer } from "./DatabaseViewer";

const IMAGE_EXTS = new Set(["jpg", "jpeg", "png", "gif", "webp", "bmp"]);

/**
 * Right-hand inspector for the selected file. Chooses a viewer by type:
 *   - SQLite databases  -> DatabaseViewer (tables/schema/rows)
 *   - images            -> full-resolution preview
 *   - everything else   -> metadata + text/json/hex preview, plus a binary
 *                          analysis (entropy) that flags encrypted blobs.
 */
export function DetailPanel({ entry }: { entry: FileEntry | null }) {
  if (!entry) {
    return <div className="detail-empty">Chọn một tệp ở bên trái để xem chi tiết.</div>;
  }
  if (entry.isDir) {
    return <DirDetail entry={entry} />;
  }
  return <FileDetail key={entry.path} entry={entry} />;
}

function DirDetail({ entry }: { entry: FileEntry }) {
  return (
    <div className="detail">
      <h2 className="detail-title">📁 {entry.name}</h2>
      <div className="detail-path">{entry.path}</div>
      <p className="hint">Thư mục — mở rộng ở cây bên trái để xem nội dung.</p>
    </div>
  );
}

function FileDetail({ entry }: { entry: FileEntry }) {
  const [meta, setMeta] = useState<FileMetadata | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isSqlite, setIsSqlite] = useState<boolean | null>(null);

  const ext = entry.extension ?? "";
  const isImage = IMAGE_EXTS.has(ext);
  const maybeDb = ["db", "sqlite", "sqlite3", "db3"].includes(ext);

  useEffect(() => {
    let cancelled = false;
    setMeta(null);
    setError(null);
    setIsSqlite(null);

    api
      .loadMetadata(entry.path)
      .then((m) => !cancelled && setMeta(m))
      .catch((e) => !cancelled && setError(errMessage(e)));

    if (maybeDb) {
      api
        .dbIsSqlite(entry.path)
        .then((v) => !cancelled && setIsSqlite(v))
        .catch(() => !cancelled && setIsSqlite(false));
    }
    return () => {
      cancelled = true;
    };
  }, [entry.path, maybeDb]);

  return (
    <div className="detail">
      <h2 className="detail-title">
        {entry.name}
      </h2>
      <div className="detail-path">{entry.path}</div>

      <div className="detail-facts">
        <span>{formatBytes(entry.size)}</span>
        <span>·</span>
        <span>{entry.category}</span>
        <span>·</span>
        <span>sửa đổi {formatTime(entry.modified)}</span>
      </div>

      {error && <div className="error">{error}</div>}

      {maybeDb && isSqlite === true && (
        <section className="detail-section">
          <DatabaseViewer path={entry.path} />
        </section>
      )}

      {maybeDb && isSqlite === false && (
        <section className="detail-section">
          <div className="warn-box">
            🔒 Đây là tệp <code>.db</code> nhưng không phải SQLite chuẩn — nhiều khả năng đã được mã hóa
            (Zalo mã hóa cơ sở dữ liệu tin nhắn). Xem phân tích entropy bên dưới.
          </div>
          <BinaryAnalysis path={entry.path} />
        </section>
      )}

      {isImage && (
        <section className="detail-section">
          <ImagePreview path={entry.path} />
        </section>
      )}

      {!isImage && !maybeDb && meta && <MetaPreview meta={meta} />}

      {!isImage && maybeDb && isSqlite === null && <div className="hint">Đang kiểm tra định dạng…</div>}
    </div>
  );
}

function ImagePreview({ path }: { path: string }) {
  const [img, setImg] = useState<ImageData | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setImg(null);
    setError(null);
    api
      .loadImage(path)
      .then((i) => !cancelled && setImg(i))
      .catch((e) => !cancelled && setError(errMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [path]);

  if (error) return <div className="error">{error}</div>;
  if (!img) return <div className="hint">Đang tải ảnh…</div>;
  return (
    <div className="image-preview">
      <img src={img.dataUri} alt="preview" />
      <div className="detail-facts">
        <span>
          {img.width}×{img.height}
        </span>
        <span>·</span>
        <span>{img.mime}</span>
      </div>
    </div>
  );
}

function BinaryAnalysis({ path }: { path: string }) {
  const [info, setInfo] = useState<BinaryInfo | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    api
      .analyzeBinary(path)
      .then((i) => !cancelled && setInfo(i))
      .catch((e) => !cancelled && setError(errMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [path]);

  if (error) return <div className="error">{error}</div>;
  if (!info) return <div className="hint">Đang phân tích…</div>;

  const pct = ((info.entropy / 8) * 100).toFixed(1);
  return (
    <div className="binary-info">
      <table className="kv">
        <tbody>
          <tr>
            <td>Magic bytes</td>
            <td><code>{info.magicHex}</code></td>
          </tr>
          <tr>
            <td>Định dạng đoán</td>
            <td>{info.detectedType}</td>
          </tr>
          <tr>
            <td>Entropy</td>
            <td>
              {info.entropy.toFixed(3)} bits/byte ({pct}%)
              <div className="entropy-bar">
                <div className="entropy-fill" style={{ width: `${pct}%` }} />
              </div>
            </td>
          </tr>
          <tr>
            <td>Kết luận</td>
            <td>
              {info.likelyEncrypted && <span className="tag tag-danger">Có thể đã mã hóa</span>}
              {info.likelyCompressed && <span className="tag tag-warn">Có thể đã nén</span>}
              {!info.likelyEncrypted && !info.likelyCompressed && (
                <span className="tag">Không rõ / dữ liệu thô</span>
              )}
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  );
}

function MetaPreview({ meta }: { meta: FileMetadata }) {
  return (
    <section className="detail-section">
      {meta.previewKind === "json" && (
        <pre className="preview code">{JSON.stringify(meta.jsonPreview, null, 2)}</pre>
      )}
      {(meta.previewKind === "text" || meta.previewKind === "hex") && (
        <pre className="preview code">{meta.textPreview}</pre>
      )}
      {meta.previewKind === "none" && <div className="hint">Không có bản xem trước cho tệp này.</div>}
      {meta.previewTruncated && <div className="hint">— Bản xem trước đã được cắt bớt —</div>}
    </section>
  );
}
