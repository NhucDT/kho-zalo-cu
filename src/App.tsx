import { useCallback, useEffect, useState } from "react";
import { api, errMessage } from "./api";
import type { FileEntry, SourceInfo } from "./types";
import { TreeView } from "./components/TreeView";
import { DetailPanel } from "./components/DetailPanel";
import { StatsPanel } from "./components/StatsPanel";
import { ChatView } from "./components/ChatView";

type Tab = "chat" | "browse" | "stats";

export default function App() {
  const [sources, setSources] = useState<SourceInfo[] | null>(null);
  const [active, setActive] = useState<SourceInfo | null>(null);
  const [selected, setSelected] = useState<FileEntry | null>(null);
  const [tab, setTab] = useState<Tab>("chat");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api
      .listSources()
      .then((list) => {
        setSources(list);
        // Chỉ có một nguồn (Zalo): mở thẳng, không cần màn hình chọn.
        const z = list.find((s) => s.id === "zalo" && s.installed);
        if (z) choose(z.id);
      })
      .catch((e) => setError(errMessage(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const choose = useCallback(async (id: string) => {
    setError(null);
    setSelected(null);
    try {
      const info = await api.selectSource(id);
      setActive(info);
    } catch (e) {
      setError(errMessage(e));
    }
  }, []);

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <span className="brand-badge">Z</span>
          Kho Zalo cũ
          <span className="brand-sub">{active?.root ? active.root.replace(/^\\\\\?\\/, "") : "xem, giữ, dọn ảnh và video Zalo cũ"}</span>
        </div>
        {active?.root && (
          <div className="topbar-tabs">
            <button className={tab === "chat" ? "active" : ""} onClick={() => setTab("chat")}>
              Trò chuyện
            </button>
            <button className={tab === "browse" ? "active" : ""} onClick={() => setTab("browse")}>
              Duyệt tệp
            </button>
            <button className={tab === "stats" ? "active" : ""} onClick={() => setTab("stats")}>
              Thống kê
            </button>
          </div>
        )}
      </header>

      {error && <div className="banner error">{error}</div>}

      {!active && (
        <SourcePicker sources={sources} onChoose={choose} />
      )}

      {active?.root && tab === "chat" && <ChatView />}

      {active?.root && tab !== "chat" && (
        <div className="workspace">
          <aside className="sidebar">
            <SourceHeader source={active} onChange={() => setActive(null)} />
            <TreeView
              root={active.root}
              selectedPath={selected?.path ?? null}
              onSelect={setSelected}
            />
          </aside>
          <main className="main">
            {tab === "browse" ? (
              <DetailPanel entry={selected} />
            ) : (
              <StatsPanel root={active.root} />
            )}
          </main>
        </div>
      )}
    </div>
  );
}

function SourcePicker({
  sources,
  onChoose,
}: {
  sources: SourceInfo[] | null;
  onChoose: (id: string) => void;
}) {
  if (!sources) return <div className="center hint">Đang phát hiện ứng dụng…</div>;
  return (
    <div className="picker">
      <h1>Chọn nguồn dữ liệu</h1>
      <p className="hint">
        Ứng dụng chỉ đọc dữ liệu cục bộ trên máy của bạn. Không có gì được ghi, sửa hay gửi ra ngoài.
      </p>
      <div className="picker-grid">
        {sources.map((s) => (
          <button
            key={s.id}
            className={`source-card${s.installed ? "" : " disabled"}`}
            disabled={!s.installed}
            onClick={() => onChoose(s.id)}
          >
            <div className="source-name">{s.displayName}</div>
            <div className="source-status">
              {s.installed ? (
                <>
                  <span className="tag tag-ok">Đã tìm thấy</span>
                  {s.version && <span className="source-ver">{s.version}</span>}
                </>
              ) : (
                <span className="tag">Không tìm thấy</span>
              )}
            </div>
            {s.root && <div className="source-root">{s.root}</div>}
          </button>
        ))}
      </div>
    </div>
  );
}

function SourceHeader({ source, onChange }: { source: SourceInfo; onChange: () => void }) {
  return (
    <div className="source-header">
      <div className="source-header-top">
        <strong>{source.displayName}</strong>
        <button className="link-btn" onClick={onChange}>
          đổi
        </button>
      </div>
      {source.version && <div className="source-header-ver">{source.version}</div>}
      {source.details.length > 0 && (
        <details className="source-details">
          <summary>Thông tin</summary>
          <dl>
            {source.details.map(([k, v]) => (
              <div key={k} className="kv-row">
                <dt>{k}</dt>
                <dd>{v}</dd>
              </div>
            ))}
          </dl>
        </details>
      )}
    </div>
  );
}
