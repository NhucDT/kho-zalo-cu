import { useEffect, useMemo, useRef, useState } from "react";
import { api, assetUrl, errMessage } from "../api";
import type { Conversation, MediaItem, MediaKind } from "../types";
import { clockTime, dayKey, dayLabel, formatBytes, relativeTime } from "../format";
import { Avatar } from "./Avatar";
import { VideoThumb, cachedThumbUrl } from "./VideoThumb";

/** How many items to add to the timeline per "load more" (client-side). */
const VISIBLE_STEP = 60;

type Filter = "all" | MediaKind;

const FILTERS: { key: Filter; label: string }[] = [
  { key: "all", label: "Tất cả" },
  { key: "image", label: "Ảnh" },
  { key: "video", label: "Video" },
  { key: "voice", label: "Ghi âm" },
  { key: "file", label: "Tệp" },
];

/**
 * Messenger-style view over local media. Message *text* is encrypted and not
 * available, so the timeline reconstructs a conversation from its shared media
 * (images/videos/voice/files) ordered by file time — grouped into day sections
 * like a chat. Left: conversation list; center: timeline; overlay: lightbox.
 */
export function ChatView() {
  const [conversations, setConversations] = useState<Conversation[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [search, setSearch] = useState("");

  useEffect(() => {
    api
      .listConversations()
      .then((c) => {
        setConversations(c);
        if (c.length > 0) setActiveId(c[0].id);
      })
      .catch((e) => setError(errMessage(e)));
  }, []);

  const filtered = useMemo(() => {
    if (!conversations) return [];
    const q = search.trim().toLowerCase();
    if (!q) return conversations;
    return conversations.filter((c) => c.name.toLowerCase().includes(q));
  }, [conversations, search]);

  const active = conversations?.find((c) => c.id === activeId) ?? null;

  if (error) return <div className="error" style={{ padding: 24 }}>{error}</div>;
  if (!conversations) return <div className="center hint">Đang tải cuộc trò chuyện…</div>;

  if (conversations.length === 0) {
    return (
      <div className="center hint" style={{ padding: 40 }}>
        Không tìm thấy cuộc trò chuyện nào có media cục bộ.
      </div>
    );
  }

  return (
    <div className="chat">
      <div className="conv-list">
        <div className="conv-search">
          <input
            placeholder="Tìm cuộc trò chuyện…"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
        <div className="conv-scroll">
          {filtered.map((c) => (
            <ConversationRow
              key={c.id}
              conv={c}
              active={c.id === activeId}
              onClick={() => setActiveId(c.id)}
            />
          ))}
          {filtered.length === 0 && <div className="hint">Không có kết quả.</div>}
        </div>
      </div>

      <div className="conv-main">
        {active ? (
          <Timeline
            key={active.id}
            conv={active}
            onDiscarded={() => {
              const rest = conversations.filter((c) => c.id !== active.id);
              setConversations(rest);
              setActiveId(rest.length ? rest[0].id : null);
            }}
          />
        ) : (
          <div className="hint">Chọn một cuộc trò chuyện.</div>
        )}
      </div>
    </div>
  );
}

function ConversationRow({
  conv,
  active,
  onClick,
}: {
  conv: Conversation;
  active: boolean;
  onClick: () => void;
}) {
  const parts: string[] = [];
  if (conv.imageCount) parts.push(`${conv.imageCount.toLocaleString()} ảnh`);
  if (conv.videoCount) parts.push(`${conv.videoCount} video`);
  if (conv.voiceCount) parts.push(`${conv.voiceCount} ghi âm`);
  if (conv.fileCount) parts.push(`${conv.fileCount} tệp`);

  return (
    <div className={`conv-row${active ? " active" : ""}`} onClick={onClick}>
      <Avatar name={conv.name} seed={conv.id} group={conv.kind === "group"} />
      <div className="conv-row-body">
        <div className="conv-row-top">
          <span className="conv-name">{conv.name}</span>
          <span className="conv-time">{relativeTime(conv.lastActivity)}</span>
        </div>
        <div className="conv-sub">
          {conv.kind === "group" && <span className="pill-tag">Nhóm</span>}
          {parts.join(" · ")}
        </div>
      </div>
    </div>
  );
}

const MONTHS_VI = ["Th1", "Th2", "Th3", "Th4", "Th5", "Th6", "Th7", "Th8", "Th9", "Th10", "Th11", "Th12"];

interface YearBucket {
  year: number;
  count: number;
  months: { month: number; count: number }[];
}

function Timeline({ conv, onDiscarded }: { conv: Conversation; onDiscarded: () => void }) {
  // All media metadata for the conversation, loaded once. Kind + time filters
  // then run entirely client-side, so switching filters is instant and the
  // year/month counts are always accurate.
  const [all, setAll] = useState<MediaItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [filter, setFilter] = useState<Filter>("all");
  const [year, setYear] = useState<number | null>(null);
  const [month, setMonth] = useState<number | null>(null);
  const [visible, setVisible] = useState(VISIBLE_STEP);
  const [lightbox, setLightbox] = useState<MediaItem | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exportMsg, setExportMsg] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setAll(null);
    setError(null);
    api
      .conversationAllMedia(conv.id)
      .then(setAll)
      .catch((e) => setError(errMessage(e)));
  }, [conv.id]);

  // Reset time selection + paging whenever the conversation or kind changes.
  useEffect(() => {
    setYear(null);
    setMonth(null);
    setVisible(VISIBLE_STEP);
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [conv.id, filter]);

  useEffect(() => {
    setVisible(VISIBLE_STEP);
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [year, month]);

  const items = all ?? [];

  // Count per kind (for the kind chips) — from the full set.
  const kindCounts = useMemo(() => {
    const c: Record<string, number> = { image: 0, video: 0, voice: 0, file: 0 };
    for (const it of items) if (it.kind in c) c[it.kind]++;
    return c;
  }, [items]);

  // Year → months distribution, respecting the current kind filter.
  const years: YearBucket[] = useMemo(() => {
    const map = new Map<number, { count: number; months: Map<number, number> }>();
    for (const it of items) {
      if (filter !== "all" && it.kind !== filter) continue;
      if (!it.modified) continue;
      const d = new Date(it.modified * 1000);
      const y = d.getFullYear();
      const m = d.getMonth() + 1;
      if (!map.has(y)) map.set(y, { count: 0, months: new Map() });
      const yb = map.get(y)!;
      yb.count++;
      yb.months.set(m, (yb.months.get(m) || 0) + 1);
    }
    return Array.from(map.entries())
      .map(([y, v]) => ({
        year: y,
        count: v.count,
        months: Array.from(v.months.entries())
          .map(([month, count]) => ({ month, count }))
          .sort((a, b) => b.month - a.month),
      }))
      .sort((a, b) => b.year - a.year);
  }, [items, filter]);

  const activeYearBucket = years.find((y) => y.year === year) ?? null;

  // Apply kind + year + month filters.
  const filtered = useMemo(() => {
    return items.filter((it) => {
      if (filter !== "all" && it.kind !== filter) return false;
      if (year !== null) {
        if (!it.modified) return false;
        const d = new Date(it.modified * 1000);
        if (d.getFullYear() !== year) return false;
        if (month !== null && d.getMonth() + 1 !== month) return false;
      }
      return true;
    });
  }, [items, filter, year, month]);

  // Group the currently-visible slice into day sections (newest-first order is
  // preserved from the backend).
  const groups = useMemo(() => {
    const map = new Map<string, MediaItem[]>();
    for (const it of filtered.slice(0, visible)) {
      const key = dayKey(it.modified);
      if (!map.has(key)) map.set(key, []);
      map.get(key)!.push(it);
    }
    return Array.from(map.entries());
  }, [filtered, visible]);

  // A distinct folder name per (conversation + active filter) so separate
  // exports don't merge into each other.
  function exportFolderName(): string {
    const bits: string[] = [];
    if (filter !== "all") bits.push(FILTERS.find((f) => f.key === filter)?.label ?? filter);
    if (year !== null) {
      bits.push(month !== null ? `${year}-${String(month).padStart(2, "0")}` : String(year));
    }
    return bits.length ? `${conv.name} · ${bits.join(" · ")}` : conv.name;
  }

  // Copy the currently-filtered media out to Downloads/my-zalo-export/, sorted
  // into month folders. Confirms first because this can be gigabytes.
  async function doExport() {
    if (filtered.length === 0 || exporting) return;
    const totalBytes = filtered.reduce((s, i) => s + i.size, 0);
    const ok = window.confirm(
      `Xuất ${filtered.length.toLocaleString()} mục (~${formatBytes(totalBytes)}) ` +
        `ra thư mục Downloads/my-zalo-export/?\n\n` +
        `Ảnh, video và ghi âm sẽ được copy ra ngoài và sắp theo tháng. ` +
        `Dữ liệu gốc không bị thay đổi.`
    );
    if (!ok) return;
    setExporting(true);
    setExportMsg(null);
    try {
      const paths = filtered.map((i) => i.path);
      const res = await api.exportMedia(paths, exportFolderName(), new Date().getTimezoneOffset());
      setExportMsg(
        `✅ Đã lưu ${res.exported.toLocaleString()} mục (${formatBytes(res.totalBytes)})` +
          `${res.failed ? `, ${res.failed} tệp lỗi` : ""} → ${res.dest}`
      );
    } catch (e) {
      setExportMsg(`❌ Lỗi khi xuất: ${errMessage(e)}`);
    } finally {
      setExporting(false);
    }
  }

  // Kho Zalo cũ: dời toàn bộ ảnh/video/tệp của cuộc trò chuyện này vào
  // thư mục _cho-xoa (không xóa thật). Người dùng tự xóa _cho-xoa sau.
  const [discarding, setDiscarding] = useState(false);
  async function doDiscard() {
    if (discarding) return;
    const ok = window.confirm(
      `Bỏ "${conv.name}"?\n\n` +
        `Toàn bộ ảnh, video, tệp của cuộc trò chuyện này (~${formatBytes(conv.totalSize)}) ` +
        `sẽ được dời vào thư mục _cho-xoa trong kho Zalo cũ.\n` +
        `Chưa xóa thật — anh xem lại rồi tự xóa thư mục _cho-xoa sau.`
    );
    if (!ok) return;
    setDiscarding(true);
    try {
      await api.discardConversation(conv.id);
      onDiscarded();
    } catch (e) {
      setExportMsg(`❌ Không dời được: ${errMessage(e)}`);
      setDiscarding(false);
    }
  }

  return (
    <>
      <div className="tl-header">
        <Avatar name={conv.name} seed={conv.id} size={40} group={conv.kind === "group"} />
        <div className="tl-header-info">
          <div className="tl-name">
            {conv.name}
            {conv.kind === "group" && <span className="pill-tag">Nhóm</span>}
          </div>
          <div className="tl-sub">
            {filtered.length.toLocaleString()} mục{filter !== "all" || year !== null ? " (đã lọc)" : ""} ·{" "}
            {formatBytes(conv.totalSize)}
          </div>
        </div>
        <button
          className="tl-export"
          onClick={doExport}
          disabled={exporting || filtered.length === 0}
          title="Copy ảnh/video của bộ lọc hiện tại ra thư mục Downloads"
        >
          {exporting ? "Đang lưu…" : "⬇ Lưu kỷ niệm"}
        </button>
        <button
          className="tl-export tl-discard"
          onClick={doDiscard}
          disabled={discarding}
          title="Dời toàn bộ media của cuộc trò chuyện này vào thư mục _cho-xoa"
        >
          {discarding ? "Đang dời…" : "🗑 Bỏ"}
        </button>
        <div className="tl-filters">
          {FILTERS.map((f) => {
            const n = f.key === "all" ? items.length : kindCounts[f.key];
            if (f.key !== "all" && !n) return null;
            return (
              <button
                key={f.key}
                className={filter === f.key ? "active" : ""}
                onClick={() => setFilter(f.key)}
              >
                {f.label}
                <span className="chip-count">{n.toLocaleString()}</span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Time filter: year, then month within the selected year. */}
      {years.length > 0 && (
        <div className="tl-periods">
          <div className="period-row">
            <span className="period-label">Năm</span>
            <button className={year === null ? "active" : ""} onClick={() => setYear(null)}>
              Tất cả
            </button>
            {years.map((y) => (
              <button
                key={y.year}
                className={year === y.year ? "active" : ""}
                onClick={() => {
                  setYear(y.year);
                  setMonth(null);
                }}
              >
                {y.year}
                <span className="chip-count">{y.count.toLocaleString()}</span>
              </button>
            ))}
          </div>
          {activeYearBucket && (
            <div className="period-row">
              <span className="period-label">Tháng</span>
              <button className={month === null ? "active" : ""} onClick={() => setMonth(null)}>
                Tất cả
              </button>
              {activeYearBucket.months.map((m) => (
                <button
                  key={m.month}
                  className={month === m.month ? "active" : ""}
                  onClick={() => setMonth(m.month)}
                >
                  {MONTHS_VI[m.month - 1]}
                  <span className="chip-count">{m.count.toLocaleString()}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      <div className="tl-note">
        🔒 Nội dung tin nhắn văn bản được mã hóa nên không hiển thị. Dòng thời gian dưới đây được dựng
        lại từ ảnh, video, ghi âm và tệp lưu cục bộ, sắp theo thời gian.
      </div>

      <div className="tl-scroll" ref={scrollRef}>
        {error && <div className="error">{error}</div>}
        {all === null && !error && <div className="hint">Đang tải media…</div>}

        {groups.map(([key, groupItems]) => (
          <div key={key} className="tl-day">
            <div className="tl-day-sep">
              <span>{dayLabel(groupItems[0].modified)}</span>
            </div>
            <div className="tl-grid">
              {groupItems.map((it) => (
                <MediaBubble key={it.path} item={it} onOpen={() => setLightbox(it)} />
              ))}
            </div>
          </div>
        ))}

        {filtered.length > visible && (
          <div className="tl-more">
            <button onClick={() => setVisible((v) => v + VISIBLE_STEP)}>
              Tải thêm ({(filtered.length - visible).toLocaleString()} còn lại)
            </button>
          </div>
        )}
        {all !== null && filtered.length === 0 && !error && (
          <div className="hint">Không có media cho bộ lọc này.</div>
        )}
      </div>

      {exportMsg && (
        <div className="tl-toast" onClick={() => setExportMsg(null)}>
          {exportMsg}
          <span className="tl-toast-close">✕</span>
        </div>
      )}

      {lightbox && <Lightbox item={lightbox} onClose={() => setLightbox(null)} />}
    </>
  );
}

/** Rough visual cue for an attachment's type. */
function fileIcon(extension: string | null): string {
  switch (extension) {
    case "pdf":
      return "📄";
    case "doc":
    case "docx":
      return "📝";
    case "xls":
    case "xlsx":
      return "📊";
    case "zip":
    case "gz":
      return "🗜️";
    default:
      return "📎";
  }
}

/** A single media item rendered as a chat bubble by kind. */
function MediaBubble({ item, onOpen }: { item: MediaItem; onOpen: () => void }) {
  switch (item.kind) {
    case "image":
      return <ImageThumb item={item} onOpen={onOpen} />;
    case "video":
      return <VideoThumb item={item} onOpen={onOpen} />;
    case "voice":
      return (
        <div className="bubble bubble-voice">
          <div className="voice-icon">🎙️</div>
          <audio src={assetUrl(item.path)} controls preload="none" />
          <div className="bubble-meta">{clockTime(item.modified)}</div>
        </div>
      );
    default:
      // Attachment names are bare hashes with no extension, so the type comes
      // from the signature the backend sniffed.
      return (
        <div className="bubble bubble-file">
          <div className="file-icon">{fileIcon(item.extension)}</div>
          <div className="file-body">
            <div className="file-name" title={item.fileName}>{item.fileName}</div>
            <div className="bubble-meta">
              {item.extension ? `${item.extension.toUpperCase()} · ` : ""}
              {formatBytes(item.size)} · {clockTime(item.modified)}
            </div>
          </div>
        </div>
      );
  }
}

/**
 * Image tile. Formats the webview can't decode (JPEG XL — most of Zalo's
 * pictures) are re-encoded by the `media://` handler before they get here, so
 * the fallback below is only for genuinely unreadable files.
 */
function ImageThumb({ item, onOpen }: { item: MediaItem; onOpen: () => void }) {
  const [failed, setFailed] = useState(false);
  if (failed) {
    return (
      <div className="bubble bubble-image failed" onClick={onOpen} title={item.fileName}>
        <div className="img-fallback">
          🖼️
          <span>{(item.extension || "img").toUpperCase()}</span>
        </div>
        <div className="bubble-meta">{formatBytes(item.size)}</div>
      </div>
    );
  }
  return (
    <div className="bubble bubble-image" onClick={onOpen}>
      <img
        // Tiles are 150 CSS px; ask for 320 so retina stays sharp without
        // pulling the full-resolution original for every thumbnail.
        src={assetUrl(item.path, 320)}
        loading="lazy"
        onError={() => setFailed(true)}
        alt={item.fileName}
      />
    </div>
  );
}

function Lightbox({ item, onClose }: { item: MediaItem; onClose: () => void }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div className="lightbox" onClick={onClose}>
      <button className="lightbox-close" onClick={onClose}>✕</button>
      <div className="lightbox-body" onClick={(e) => e.stopPropagation()}>
        {item.kind === "video" ? (
          // Reuse the tile's captured frame as the poster so the player shows
          // the picture instead of black while the file buffers.
          <video
            src={assetUrl(item.path)}
            poster={cachedThumbUrl(item.path)}
            controls
            autoPlay
          />
        ) : (
          <img src={assetUrl(item.path)} alt={item.fileName} />
        )}
        <div className="lightbox-cap">
          {item.fileName} · {formatBytes(item.size)}
        </div>
      </div>
    </div>
  );
}
