import { useCallback, useEffect, useState } from "react";
import { api, errMessage } from "../api";
import type { ColumnInfo, QueryResult, TableInfo } from "../types";

const PAGE_SIZE = 100;

/**
 * SQLite explorer: lists tables (with row counts), shows a table's schema, and
 * pages through its rows. Everything is read-only; BLOB cells are rendered as a
 * compact summary produced by the backend rather than dumped inline.
 */
export function DatabaseViewer({ path }: { path: string }) {
  const [tables, setTables] = useState<TableInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [schema, setSchema] = useState<ColumnInfo[] | null>(null);
  const [rows, setRows] = useState<QueryResult | null>(null);
  const [page, setPage] = useState(0);
  const [showSchema, setShowSchema] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setTables(null);
    setError(null);
    setActive(null);
    setRows(null);
    setSchema(null);
    api
      .dbListTables(path)
      .then((t) => !cancelled && setTables(t))
      .catch((e) => !cancelled && setError(errMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [path]);

  const openTable = useCallback(
    async (table: string, pageIndex: number) => {
      setActive(table);
      setPage(pageIndex);
      setError(null);
      try {
        const [s, r] = await Promise.all([
          api.dbTableSchema(path, table),
          api.dbReadRows(path, table, PAGE_SIZE, pageIndex * PAGE_SIZE),
        ]);
        setSchema(s);
        setRows(r);
      } catch (e) {
        setError(errMessage(e));
      }
    },
    [path]
  );

  if (error && !tables) return <div className="error">{error}</div>;
  if (!tables) return <div className="hint">Đang đọc cấu trúc database…</div>;

  const totalPages = rows ? Math.max(1, Math.ceil(rows.totalRows / PAGE_SIZE)) : 1;

  return (
    <div className="db-viewer">
      <div className="db-tables">
        <div className="db-tables-head">Bảng ({tables.length})</div>
        {tables.map((t) => (
          <div
            key={t.name}
            className={`db-table-item${active === t.name ? " selected" : ""}`}
            onClick={() => openTable(t.name, 0)}
          >
            <span className="db-table-name">{t.name}</span>
            <span className="db-table-count">{t.rowCount >= 0 ? t.rowCount.toLocaleString() : "?"}</span>
          </div>
        ))}
      </div>

      <div className="db-content">
        {!active && <div className="hint">Chọn một bảng để xem dữ liệu.</div>}
        {error && active && <div className="error">{error}</div>}

        {active && (
          <>
            <div className="db-toolbar">
              <strong>{active}</strong>
              <button className="link-btn" onClick={() => setShowSchema((s) => !s)}>
                {showSchema ? "Ẩn schema" : "Xem schema"}
              </button>
              {rows && (
                <span className="db-pager">
                  <button disabled={page <= 0} onClick={() => openTable(active, page - 1)}>
                    ‹
                  </button>
                  Trang {page + 1}/{totalPages} · {rows.totalRows.toLocaleString()} dòng
                  <button disabled={page + 1 >= totalPages} onClick={() => openTable(active, page + 1)}>
                    ›
                  </button>
                </span>
              )}
            </div>

            {showSchema && schema && (
              <table className="grid-table schema-table">
                <thead>
                  <tr>
                    <th>#</th>
                    <th>Cột</th>
                    <th>Kiểu</th>
                    <th>NN</th>
                    <th>PK</th>
                    <th>Mặc định</th>
                  </tr>
                </thead>
                <tbody>
                  {schema.map((c) => (
                    <tr key={c.cid}>
                      <td>{c.cid}</td>
                      <td>{c.name}</td>
                      <td>{c.dataType || "—"}</td>
                      <td>{c.notNull ? "✓" : ""}</td>
                      <td>{c.primaryKey ? "🔑" : ""}</td>
                      <td>{c.defaultValue ?? ""}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}

            {rows && <RowTable result={rows} />}
          </>
        )}
      </div>
    </div>
  );
}

function renderCell(value: unknown): string {
  if (value === null || value === undefined) return "∅";
  if (typeof value === "object") {
    const blob = value as { __blob__?: boolean; bytes?: number; preview?: string | null };
    if (blob.__blob__) {
      return blob.preview ? `⟨blob ${blob.bytes}B⟩ ${blob.preview}` : `⟨blob ${blob.bytes} bytes⟩`;
    }
    return JSON.stringify(value);
  }
  return String(value);
}

function RowTable({ result }: { result: QueryResult }) {
  if (result.rows.length === 0) return <div className="hint">Bảng trống.</div>;
  return (
    <div className="grid-scroll">
      <table className="grid-table">
        <thead>
          <tr>
            {result.columns.map((c) => (
              <th key={c}>{c}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {result.rows.map((row, i) => (
            <tr key={i}>
              {row.map((cell, j) => (
                <td key={j} className="cell" title={renderCell(cell)}>
                  {renderCell(cell)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
