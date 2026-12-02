import { useEffect, useState } from "react";
import { api, errMessage } from "../api";
import type { ScanStats } from "../types";
import { categoryIcon, formatBytes } from "../format";

/**
 * Aggregate overview of the whole data source: total files/dirs/size and a
 * per-category breakdown. Runs a full walk on the backend (spawn_blocking), so
 * it's shown on demand rather than blocking initial render.
 */
export function StatsPanel({ root }: { root: string }) {
  const [stats, setStats] = useState<ScanStats | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setStats(null);
    setError(null);
    api
      .scanStats(root)
      .then((s) => !cancelled && setStats(s))
      .catch((e) => !cancelled && setError(errMessage(e)))
      .finally(() => !cancelled && setLoading(false));
    return () => {
      cancelled = true;
    };
  }, [root]);

  if (loading) return <div className="hint">Đang thống kê toàn bộ thư mục…</div>;
  if (error) return <div className="error">{error}</div>;
  if (!stats) return null;

  const categories = Object.entries(stats.byCategory).sort((a, b) => b[1].size - a[1].size);

  return (
    <div className="stats">
      <div className="stats-summary">
        <div className="stat-card">
          <div className="stat-value">{stats.totalFiles.toLocaleString()}</div>
          <div className="stat-label">Tệp</div>
        </div>
        <div className="stat-card">
          <div className="stat-value">{stats.totalDirs.toLocaleString()}</div>
          <div className="stat-label">Thư mục</div>
        </div>
        <div className="stat-card">
          <div className="stat-value">{formatBytes(stats.totalSize)}</div>
          <div className="stat-label">Tổng dung lượng</div>
        </div>
      </div>

      <table className="grid-table">
        <thead>
          <tr>
            <th>Phân loại</th>
            <th className="num">Số lượng</th>
            <th className="num">Dung lượng</th>
          </tr>
        </thead>
        <tbody>
          {categories.map(([cat, s]) => (
            <tr key={cat}>
              <td>
                <span className="tree-icon">{categoryIcon(cat, false)}</span> {cat}
              </td>
              <td className="num">{s.count.toLocaleString()}</td>
              <td className="num">{formatBytes(s.size)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
