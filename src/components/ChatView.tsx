import { useEffect, useMemo, useRef, useState } from "react";
import { api, assetUrl, errMessage } from "../api";
import type { Conversation, MediaItem, MediaKind } from "../types";
import { clockTime, dayKey, dayLabel, formatBytes } from "../format";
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

// ---- Kho Zalo cũ: danh sách, sắp xếp, phân loại -----------------------------

type Status = "" | "giu" | "luu" | "bo" | "daxoa";
type ListFilter = "todo" | "all" | "group" | "person" | "giu" | "luu" | "bo" | "deep" | "live";
type SortKey = "size" | "count" | "rate" | "newest" | "oldest" | "name";
type Freq = "all" | "nhieu" | "vua" | "it";

const LIST_FILTERS: { key: ListFilter; label: string }[] = [
  { key: "todo", label: "Chưa xử lý" },
  { key: "all", label: "Tất cả" },
  { key: "group", label: "Nhóm" },
  { key: "person", label: "Người" },
  { key: "giu", label: "⭐ Giữ" },
  { key: "luu", label: "✅ Đã lưu" },
  { key: "live", label: "🟢 Zalo đang dùng" },
  { key: "bo", label: "🗑 Đã bỏ" },
  { key: "deep", label: "🔎 Lục sâu" },
];

const SORTS: { key: SortKey; label: string }[] = [
  { key: "size", label: "Dung lượng (lớn → nhỏ)" },
  { key: "count", label: "Số ảnh, video (nhiều → ít)" },
  { key: "rate", label: "Tần suất (nhiều → ít)" },
  { key: "newest", label: "Mới nhất" },
  { key: "oldest", label: "Cũ nhất" },
  { key: "name", label: "Tên (A → Z)" },
];

const STATUS_LABEL: Record<string, string> = {
  giu: "⭐ Giữ",
  luu: "✅ Đã lưu",
  bo: "🗑 Chờ xóa",
  daxoa: "Đã xóa",
};

function itemCount(c: Conversation): number {
  return c.imageCount + c.videoCount + c.voiceCount + c.fileCount;
}

/** Số tháng liên lạc (ít nhất 1). */
function monthsSpan(c: Conversation): number {
  if (!c.firstActivity || !c.lastActivity) return 1;
  return Math.max(1, (c.lastActivity - c.firstActivity) / (30 * 86400));
}

/** Ảnh/video/tệp trung bình mỗi tháng — thay cho tần suất nhắn tin. */
function ratePerMonth(c: Conversation): number {
  return itemCount(c) / monthsSpan(c);
}

function freqOf(c: Conversation): Freq {
  const r = ratePerMonth(c);
  if (r >= 30) return "nhieu";
  if (r >= 5) return "vua";
  return "it";
}

const FREQ_LABEL: Record<Freq, string> = {
  all: "Tất cả",
  nhieu: "Liên lạc nhiều",
  vua: "Thỉnh thoảng",
  it: "Ít",
};

function monthYear(t: number | null): string {
  if (!t) return "?";
  const d = new Date(t * 1000);
  return `${String(d.getMonth() + 1).padStart(2, "0")}/${d.getFullYear()}`;
}

/**
 * Kho Zalo cũ — danh sách người/nhóm (trái) + dòng thời gian ảnh/video (phải).
 * Nội dung chữ của tin nhắn bị mã hóa nên chỉ dựng lại từ ảnh, video, tệp.
 */
export function ChatView() {
  const [conversations, setConversations] = useState<Conversation[] | null>(null);
  const [marks, setMarks] = useState<Record<string, { status: Status; name: string }>>({});
  const [error, setError] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<ListFilter>("todo");
  const [sort, setSort] = useState<SortKey>("size");
  const [freq, setFreq] = useState<Freq>("all");
  const [scanning, setScanning] = useState(false);
  const [trash, setTrash] = useState<{ files: number; bytes: number } | null>(null);
  const [cleaning, setCleaning] = useState(false);
  const [deep, setDeep] = useState<Conversation[] | null>(null);
  const [liveIds, setLiveIds] = useState<Set<string>>(new Set());
  const [picking, setPicking] = useState(false);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [syncMsg, setSyncMsg] = useState<string | null>(null);
  const [daily, setDaily] = useState<boolean | null>(null);
  const [exportAge, setExportAge] = useState<number | null>(null);

  async function load(refresh: boolean) {
    setScanning(true);
    try {
      const [c, m] = await Promise.all([api.listConversations(refresh), api.khoMarks().catch(() => ({}))]);
      setConversations(c);
      setMarks(m as typeof marks);
      setActiveId((cur) => cur ?? (c.length > 0 ? c[0].id : null));
      api.khoTrashInfo().then(setTrash).catch(() => {});
    } catch (e) {
      setError(errMessage(e));
    } finally {
      setScanning(false);
    }
  }

  // Mở app: hiện danh sách đã lưu sẵn, rồi chép phần mới từ Zalo đang dùng.
  useEffect(() => {
    (async () => {
      await load(false);
      api.khoSchedule().then(setDaily).catch(() => {});
      api.khoLiveIds().then((ids) => setLiveIds(new Set(ids))).catch(() => {});
      api
        .khoMeta()
        .then((m) => setExportAge(Math.floor((Date.now() / 1000 - m.lastExport) / 86400)))
        .catch(() => {});
      try {
        setSyncMsg("Đang chép ảnh, video mới từ Zalo đang dùng…");
        const r = await api.khoSync();
        if (r.sources.length === 0) setSyncMsg("Chưa tìm thấy thư mục dữ liệu của Zalo đang dùng.");
        else if (r.copied > 0) {
          setSyncMsg(`Đã chép ${r.copied.toLocaleString()} tệp mới (${formatBytes(r.bytes)}) từ Zalo đang dùng.`);
          load(true);
        } else if (r.notes.length > 0) setSyncMsg(`Chưa chép được: ${r.notes[0]}`);
        else setSyncMsg("Kho đã có đủ ảnh, video của Zalo đang dùng.");
      } catch (e) {
        setSyncMsg(`Không chép được: ${errMessage(e)}`);
      }
    })();
  }, []);

  useEffect(() => {
    if (filter === "deep" && deep === null) {
      api.khoDeepList().then(setDeep).catch((e) => setError(errMessage(e)));
    }
  }, [filter]);

  async function keep(c: Conversation) {
    const next: Status = statusOf(c) === "giu" ? "" : "giu";
    await api.khoSetStatus(c.id, next);
    updateMark(c.id, { status: next });
  }

  async function discard(c: Conversation) {
    try {
      await api.discardConversation(c.id);
      updateMark(c.id, { status: "bo" });
      api.khoTrashInfo().then(setTrash).catch(() => {});
    } catch (e) {
      window.alert(`Không dời được: ${errMessage(e)}`);
    }
  }

  async function restore(c: Conversation) {
    try {
      await api.restoreConversation(c.id);
      updateMark(c.id, { status: "" });
      api.khoTrashInfo().then(setTrash).catch(() => {});
    } catch (e) {
      window.alert(`Không hoàn tác được: ${errMessage(e)}`);
    }
  }

  async function bulk(action: "bo" | "giu") {
    const list = (conversations ?? []).filter((c) => picked.has(c.id));
    if (list.length === 0) return;
    const bytes = list.reduce((s, c) => s + c.totalSize, 0);
    if (action === "bo") {
      const ok = window.confirm(
        `Bỏ ${list.length} cuộc trò chuyện (${formatBytes(bytes)})?\n\n` +
          `Ảnh, video sẽ dời vào thư mục chờ xóa. Chưa xóa thật, vẫn Hoàn tác được.`
      );
      if (!ok) return;
    }
    for (const c of list) {
      if (action === "bo") await discard(c);
      else {
        await api.khoSetStatus(c.id, "giu");
        updateMark(c.id, { status: "giu" });
      }
    }
    setPicked(new Set());
    setPicking(false);
  }

  // Bỏ mọi NHÓM chưa được đánh dấu Giữ / Đã lưu. Người (chat riêng) không đụng tới.
  const [sweeping, setSweeping] = useState<string | null>(null);
  async function sweepGroups() {
    const list = (conversations ?? []).filter((c) => c.kind === "group" && statusOf(c) === "");
    const kept = (conversations ?? []).filter((c) => c.kind === "group" && ["giu", "luu"].includes(statusOf(c))).length;
    if (list.length === 0) {
      window.alert("Không còn nhóm nào chưa xử lý.");
      return;
    }
    const bytes = list.reduce((t, c) => t + c.totalSize, 0);
    const ok = window.confirm(
      `BỎ MỌI NHÓM CHƯA GIỮ\n\n` +
        `Sẽ bỏ ${list.length} nhóm (${formatBytes(bytes)}).\n` +
        `Giữ nguyên: ${kept} nhóm đã đánh dấu Giữ hoặc Đã lưu, và toàn bộ chat riêng với từng người.\n\n` +
        (kept === 0 ? `CHÚ Ý: anh chưa đánh dấu Giữ nhóm nào!\n\n` : "") +
        `Ảnh, video chỉ dời vào thư mục chờ xóa, vẫn Hoàn tác được cho tới khi bấm Dọn bộ nhớ.\n\nTiếp tục?`
    );
    if (!ok) return;
    let i = 0;
    for (const c of list) {
      setSweeping(`Đang bỏ ${++i}/${list.length}…`);
      await discard(c);
    }
    setSweeping(null);
  }

  async function bulkRestore() {
    const list = (conversations ?? []).filter((c) => picked.has(c.id) && statusOf(c) === "bo");
    for (const c of list) await restore(c);
    setPicked(new Set());
    setPicking(false);
  }

  async function toggleDaily() {
    try {
      setDaily(await api.khoSchedule(!daily));
    } catch (e) {
      window.alert(`Không đặt được lịch: ${errMessage(e)}`);
    }
  }

  const statusOf = (c: Conversation): Status => (marks[c.id]?.status ?? "") as Status;
  const nameOf = (c: Conversation): string => marks[c.id]?.name || c.name;

  function updateMark(id: string, patch: Partial<{ status: Status; name: string }>) {
    setMarks((m) => ({ ...m, [id]: { status: m[id]?.status ?? "", name: m[id]?.name ?? "", ...patch } }));
  }

  const visible = useMemo(() => {
    if (filter === "deep") return deep ?? [];
    if (!conversations) return [];
    const q = search.trim().toLowerCase();
    let list = conversations.filter((c) => {
      const st = statusOf(c);
      if (st === "daxoa") return false;
      switch (filter) {
        case "todo":
          if (st !== "") return false;
          break;
        case "group":
          if (c.kind !== "group" || st === "bo") return false;
          break;
        case "live":
          if (!liveIds.has(c.id) || st === "bo") return false;
          break;
        case "person":
          if (c.kind === "group" || st === "bo") return false;
          if (freq !== "all" && freqOf(c) !== freq) return false;
          break;
        case "giu":
        case "luu":
        case "bo":
          if (st !== filter) return false;
          break;
        default:
          if (st === "bo") return false;
      }
      return !q || nameOf(c).toLowerCase().includes(q) || c.id.includes(q);
    });
    const by: Record<SortKey, (a: Conversation, b: Conversation) => number> = {
      size: (a, b) => b.totalSize - a.totalSize,
      count: (a, b) => itemCount(b) - itemCount(a),
      rate: (a, b) => ratePerMonth(b) - ratePerMonth(a),
      newest: (a, b) => (b.lastActivity ?? 0) - (a.lastActivity ?? 0),
      oldest: (a, b) => (a.firstActivity ?? a.lastActivity ?? 0) - (b.firstActivity ?? b.lastActivity ?? 0),
      name: (a, b) => nameOf(a).localeCompare(nameOf(b), "vi"),
    };
    list = [...list].sort(by[sort]);
    return list;
  }, [conversations, marks, search, filter, sort, freq, deep, liveIds]);

  // Phím tắt duyệt nhanh: ↑ ↓ chuyển cuộc trò chuyện, G = Giữ, B = Bỏ.
  const keyRef = useRef<(e: KeyboardEvent) => void>(() => {});
  keyRef.current = (e: KeyboardEvent) => {
    const t = e.target as HTMLElement | null;
    if (t && ["INPUT", "SELECT", "TEXTAREA"].includes(t.tagName)) return;
    if (e.ctrlKey || e.altKey || e.metaKey || document.querySelector(".kho-lightbox")) return;
    const i = visible.findIndex((c) => c.id === activeId);
    const cur = i >= 0 ? visible[i] : null;
    const k = e.key.toLowerCase();
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const n = visible[i + (e.key === "ArrowDown" ? 1 : -1)];
      if (n) setActiveId(n.id);
      e.preventDefault();
    } else if (cur && cur.kind !== "deep" && (k === "g" || k === "b")) {
      const next = visible[i + 1] ?? visible[i - 1];
      if (k === "g") keep(cur);
      else if (statusOf(cur) !== "bo") discard(cur);
      if (filter === "todo" && next) setActiveId(next.id);
      e.preventDefault();
    }
  };
  useEffect(() => {
    const h = (e: KeyboardEvent) => keyRef.current(e);
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  useEffect(() => {
    document.querySelector(".conv-row.active")?.scrollIntoView({ block: "nearest" });
  }, [activeId]);

  const summary = useMemo(() => {
    if (!conversations) return null;
    let total = 0, done = 0, doneBytes = 0, boBytes = 0;
    for (const c of conversations) {
      const st = statusOf(c);
      if (st === "daxoa") continue;
      total += c.totalSize;
      if (st !== "") { done++; doneBytes += c.totalSize; }
      if (st === "bo") boBytes += c.totalSize;
    }
    const live = conversations.filter((c) => statusOf(c) !== "daxoa").length;
    return { total, done, live, doneBytes, boBytes };
  }, [conversations, marks]);

  const counts = useMemo(() => {
    const r: Record<string, number> = {};
    if (!conversations) return r;
    for (const c of conversations) {
      const st = statusOf(c);
      if (st === "daxoa") continue;
      r.all = (r.all ?? 0) + (st === "bo" ? 0 : 1);
      if (st === "") r.todo = (r.todo ?? 0) + 1;
      if (st && st !== "bo") r[st] = (r[st] ?? 0) + 1;
      if (st === "bo") r.bo = (r.bo ?? 0) + 1;
      if (st !== "bo" && liveIds.has(c.id)) r.live = (r.live ?? 0) + 1;
      if (st === "bo") {
      } else if (c.kind === "group") r.group = (r.group ?? 0) + 1;
      else r.person = (r.person ?? 0) + 1;
    }
    return r;
  }, [conversations, marks, liveIds]);

  async function cleanTrash() {
    const info = await api.khoTrashInfo().catch(() => null);
    if (!info || info.files === 0) {
      window.alert("Thư mục chờ xóa đang trống — chưa có gì để dọn.");
      return;
    }
    const ok = window.confirm(
      `DỌN BỘ NHỚ\n\nXóa HẲN ${info.files.toLocaleString()} tệp (${formatBytes(info.bytes)}) ` +
        `của các cuộc trò chuyện đã Bỏ.\n\nKhông vào Thùng rác, KHÔNG khôi phục được.\n\nTiếp tục?`
    );
    if (!ok) return;
    setCleaning(true);
    try {
      const res = await api.khoEmptyTrash();
      const m = await api.khoMarks();
      setMarks(m as typeof marks);
      setTrash({ files: 0, bytes: 0 });
      window.alert(`Đã giải phóng ${formatBytes(res.bytes)} trên ổ đĩa.`);
    } catch (e) {
      window.alert(`Không dọn được: ${errMessage(e)}`);
    } finally {
      setCleaning(false);
    }
  }

  const active =
    conversations?.find((c) => c.id === activeId) ?? deep?.find((c) => c.id === activeId) ?? null;

  if (error) return <div className="error" style={{ padding: 24 }}>{error}</div>;
  if (!conversations)
    return (
      <div className="center hint">
        Đang quét kho Zalo cũ… Lần đầu có thể mất vài phút, các lần sau mở ngay.
      </div>
    );

  return (
    <div className="chat">
      <div className="conv-list">
        {summary && (
          <div className="kho-summary">
            <div className="kho-sum-row">
              <span>
                <b>{summary.live.toLocaleString()}</b> cuộc trò chuyện · <b>{formatBytes(summary.total)}</b>
              </span>
              <button className="kho-btn ghost" onClick={() => load(true)} disabled={scanning} title="Quét lại ổ đĩa">
                {scanning ? "Đang quét…" : "↻ Quét lại"}
              </button>
            </div>
            <div className="kho-progress">
              <div style={{ width: `${summary.live ? (100 * summary.done) / summary.live : 0}%` }} />
            </div>
            <div className="kho-sum-row small">
              <span>Đã xử lý {summary.done}/{summary.live}</span>
              <span>Chờ xóa {formatBytes(trash?.bytes ?? summary.boBytes)}</span>
            </div>
            <button className="kho-btn danger full" onClick={cleanTrash} disabled={cleaning}>
              {cleaning ? "Đang dọn…" : "🧹 Dọn bộ nhớ (xóa hẳn mục đã Bỏ)"}
            </button>
            <button className="kho-btn full" style={{ marginTop: 6 }} onClick={sweepGroups} disabled={sweeping !== null}>
              {sweeping ?? "🧺 Bỏ mọi nhóm chưa Giữ"}
            </button>
            <div className="kho-sum-row small" style={{ marginBottom: 0 }}>
              <span>⏰ Tự chép từ Zalo mỗi ngày (12:15)</span>
              <button className={`kho-btn${daily ? " on" : ""}`} onClick={toggleDaily} disabled={daily === null}>
                {daily ? "Đang bật" : "Bật"}
              </button>
            </div>
            {syncMsg && <div className="kho-note">{syncMsg}</div>}
            {exportAge !== null && exportAge >= 30 && (
              <div className="kho-note warn">
                Đã {exportAge} ngày chưa Xuất dữ liệu Zalo. Mở Zalo → Cài đặt → Dữ liệu → Khác → Xuất dữ liệu.{" "}
                <button
                  className="link-btn"
                  onClick={() => api.khoMarkExported().then(() => setExportAge(0))}
                >
                  Tôi đã xuất hôm nay
                </button>
              </div>
            )}
          </div>
        )}
        <div className="conv-search">
          <input placeholder="Tìm tên người, nhóm…" value={search} onChange={(e) => setSearch(e.target.value)} />
          <select value={sort} onChange={(e) => setSort(e.target.value as SortKey)} title="Sắp xếp">
            {SORTS.map((s) => (
              <option key={s.key} value={s.key}>
                {s.label}
              </option>
            ))}
          </select>
        </div>
        <div className="kho-chips">
          {LIST_FILTERS.map((f) => (
            <button key={f.key} className={filter === f.key ? "on" : ""} onClick={() => setFilter(f.key)}>
              {f.label} <span>{counts[f.key] ?? 0}</span>
            </button>
          ))}
        </div>
        {filter !== "deep" && (
          <div className="kho-pickbar">
            {picking ? (
              <>
                <span>Đã chọn {picked.size}</span>
                <button className="kho-btn" onClick={() => setPicked(new Set(visible.map((c) => c.id)))}>
                  Chọn hết
                </button>
                <button className="kho-btn" onClick={() => bulk("giu")} disabled={picked.size === 0}>
                  ⭐ Giữ
                </button>
                {filter === "bo" ? (
                  <button className="kho-btn" onClick={bulkRestore} disabled={picked.size === 0}>
                    ↩ Hoàn tác
                  </button>
                ) : (
                  <button className="kho-btn danger" onClick={() => bulk("bo")} disabled={picked.size === 0}>
                    🗑 Bỏ
                  </button>
                )}
                <button className="kho-btn ghost" onClick={() => { setPicking(false); setPicked(new Set()); }}>
                  Thôi
                </button>
              </>
            ) : (
              <>
                <button className="kho-btn" onClick={() => setPicking(true)}>☑ Chọn nhiều</button>
                <span className="kho-keys">Phím: ↑↓ chuyển · G giữ · B bỏ</span>
              </>
            )}
          </div>
        )}
        {filter === "deep" && (
          <div className="kho-note" style={{ margin: 8 }}>
            Các thư mục phụ của Zalo: ảnh thu nhỏ, tệp tạm (mỗi thư mục hiện tối đa 3.000 tệp mới nhất).
            Ảnh trong bộ đệm của từng người, nhóm đã được gộp thẳng vào cuộc trò chuyện đó. Có thể còn ảnh của tin nhắn đã xóa
            hoặc thu hồi. Chỉ xem, không sửa gì.
            {deep === null && " Đang quét…"}
          </div>
        )}
        {filter === "person" && (
          <div className="kho-chips sub">
            {(Object.keys(FREQ_LABEL) as Freq[]).map((k) => (
              <button key={k} className={freq === k ? "on" : ""} onClick={() => setFreq(k)}>
                {FREQ_LABEL[k]}
              </button>
            ))}
          </div>
        )}
        <div className="conv-scroll">
          {visible.map((c) => (
            <ConversationRow
              key={c.id}
              conv={c}
              name={nameOf(c)}
              status={statusOf(c)}
              active={c.id === activeId}
              picked={picking ? picked.has(c.id) : null}
              onPick={() =>
                setPicked((p) => {
                  const n = new Set(p);
                  n.has(c.id) ? n.delete(c.id) : n.add(c.id);
                  return n;
                })
              }
              onClick={() => setActiveId(c.id)}
            />
          ))}
          {visible.length === 0 && <div className="hint" style={{ padding: 16 }}>Không có mục nào.</div>}
        </div>
      </div>

      <div className="conv-main">
        {active ? (
          <Timeline
            key={active.id + statusOf(active)}
            conv={{ ...active, name: nameOf(active) }}
            status={statusOf(active)}
            onStatus={(st) => updateMark(active.id, { status: st })}
            onRename={(n) => updateMark(active.id, { name: n })}
            onKeep={() => keep(active)}
            onDiscard={() => discard(active)}
            onRestore={() => restore(active)}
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
  name,
  status,
  active,
  picked,
  onPick,
  onClick,
}: {
  conv: Conversation;
  name: string;
  status: Status;
  active: boolean;
  picked: boolean | null;
  onPick: () => void;
  onClick: () => void;
}) {
  const parts: string[] = [];
  if (conv.imageCount) parts.push(`${conv.imageCount.toLocaleString()} ảnh`);
  if (conv.videoCount) parts.push(`${conv.videoCount.toLocaleString()} video`);
  if (conv.fileCount) parts.push(`${conv.fileCount.toLocaleString()} tệp`);
  const f = conv.kind === "group" || conv.kind === "deep" ? null : freqOf(conv);

  return (
    <div className={`conv-row${active ? " active" : ""}${status ? " st-" + status : ""}`} onClick={onClick}>
      {picked !== null && (
        <input
          type="checkbox"
          checked={picked}
          onClick={(e) => e.stopPropagation()}
          onChange={onPick}
          style={{ width: 18, height: 18, flexShrink: 0 }}
        />
      )}
      <Avatar name={name} seed={conv.id} group={conv.kind === "group"} />
      <div className="conv-row-body">
        <div className="conv-row-top">
          <span className="conv-name">{name}</span>
          <span className="conv-size">{formatBytes(conv.totalSize)}</span>
        </div>
        <div className="conv-sub">
          {conv.kind === "deep" ? (
            <span className="pill-tag">Ẩn</span>
          ) : conv.kind === "group" ? (
            <span className="pill-tag">Nhóm</span>
          ) : (
            <span className={`pill-tag f-${f}`}>{FREQ_LABEL[f!]}</span>
          )}
          {status && <span className="pill-tag st">{STATUS_LABEL[status]}</span>}
          {parts.join(" · ")}
        </div>
        <div className="conv-dates">
          {monthYear(conv.firstActivity)} → {monthYear(conv.lastActivity)} · ~{Math.round(ratePerMonth(conv))}/tháng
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

function Timeline({
  conv,
  status,
  onStatus,
  onRename,
  onKeep,
  onDiscard,
  onRestore,
}: {
  conv: Conversation;
  status: Status;
  onStatus: (s: Status) => void;
  onRename: (name: string) => void;
  onKeep: () => void;
  onDiscard: () => void;
  onRestore: () => void;
}) {
  const deep = conv.kind === "deep";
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
        `ra thư mục Downloads/Kho-Zalo-luu/?\n\n` +
        `Ảnh, video và ghi âm sẽ được copy ra ngoài và sắp theo tháng. ` +
        `Dữ liệu gốc không bị thay đổi.`
    );
    if (!ok) return;
    setExporting(true);
    setExportMsg(null);
    try {
      const paths = filtered.map((i) => i.path);
      const res = await api.exportMedia(paths, exportFolderName(), new Date().getTimezoneOffset());
      if (res.exported > 0 && status !== "luu" && !deep) {
        await api.khoSetStatus(conv.id, "luu");
        onStatus("luu");
      }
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

  async function doRename() {
    const n = window.prompt("Đặt tên cho cuộc trò chuyện này:", conv.name);
    if (n === null) return;
    await api.khoSetName(conv.id, n);
    onRename(n.trim());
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
        {!deep && (
          <>
            <button className="tl-export tl-ghost" onClick={doRename} title="Đặt tên (nhóm chưa có tên)">
              ✏️ Đặt tên
            </button>
            <button className={`tl-export tl-keep${status === "giu" ? " on" : ""}`} onClick={onKeep} title="Phím G">
              {status === "giu" ? "⭐ Đang giữ" : "☆ Giữ"}
            </button>
            {status === "bo" ? (
              <button className="tl-export tl-ghost" onClick={onRestore}>
                ↩ Hoàn tác Bỏ
              </button>
            ) : (
              <button className="tl-export tl-discard" onClick={onDiscard} title="Phím B — dời vào thư mục chờ xóa">
                🗑 Bỏ
              </button>
            )}
          </>
        )}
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
      {status === "bo" && (
        <div className="tl-note warn">
          🗑 Cuộc trò chuyện này đã được Bỏ — ảnh, video đã dời vào thư mục chờ xóa. Bấm “↩ Hoàn tác Bỏ” để
          trả lại, hoặc “🧹 Dọn bộ nhớ” ở cột trái để xóa hẳn.
        </div>
      )}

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

      {lightbox && (
        <Lightbox
          item={lightbox}
          onClose={() => setLightbox(null)}
          onStep={(d) => {
            const i = filtered.findIndex((x) => x.path === lightbox.path);
            const n = filtered[i + d];
            if (i >= 0 && n) setLightbox(n);
          }}
        />
      )}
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

function Lightbox({
  item,
  onClose,
  onStep,
}: {
  item: MediaItem;
  onClose: () => void;
  onStep: (d: number) => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
      else if (e.key === "ArrowRight") onStep(1);
      else if (e.key === "ArrowLeft") onStep(-1);
      else return;
      e.preventDefault();
      e.stopPropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose, onStep]);

  return (
    <div className="lightbox kho-lightbox" onClick={onClose}>
      <button className="lightbox-close" onClick={onClose}>✕</button>
      <button className="lightbox-nav prev" onClick={(e) => { e.stopPropagation(); onStep(-1); }}>‹</button>
      <button className="lightbox-nav next" onClick={(e) => { e.stopPropagation(); onStep(1); }}>›</button>
      <div className="lightbox-body" onClick={(e) => e.stopPropagation()}>
        {item.kind === "video" ? (
          <video key={item.path} src={assetUrl(item.path)} poster={cachedThumbUrl(item.path)} controls autoPlay />
        ) : (
          <img src={assetUrl(item.path)} alt={item.fileName} />
        )}
        <div className="lightbox-cap">
          {item.fileName} · {formatBytes(item.size)} · {clockTime(item.modified)} · phím ← → để chuyển
        </div>
      </div>
    </div>
  );
}
