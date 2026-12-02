import { useCallback, useEffect, useState } from "react";
import { api, errMessage } from "../api";
import type { FileEntry } from "../types";
import { categoryIcon, formatBytes } from "../format";

interface TreeItemProps {
  entry: FileEntry;
  depth: number;
  selectedPath: string | null;
  onSelect: (entry: FileEntry) => void;
}

/**
 * A single lazily-expanding tree row. Directory children are fetched on first
 * expand (via list_dir), which keeps large trees cheap — nothing is loaded
 * until the user opens it.
 */
function TreeItem({ entry, depth, selectedPath, onSelect }: TreeItemProps) {
  const [expanded, setExpanded] = useState(false);
  const [children, setChildren] = useState<FileEntry[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const toggle = useCallback(async () => {
    if (!entry.isDir || entry.isSymlink) return;
    const next = !expanded;
    setExpanded(next);
    if (next && children === null) {
      setLoading(true);
      setError(null);
      try {
        setChildren(await api.listDir(entry.path));
      } catch (e) {
        setError(errMessage(e));
      } finally {
        setLoading(false);
      }
    }
  }, [entry, expanded, children]);

  const isSelected = selectedPath === entry.path;

  return (
    <div>
      <div
        className={`tree-row${isSelected ? " selected" : ""}`}
        style={{ paddingLeft: 8 + depth * 16 }}
        onClick={() => onSelect(entry)}
      >
        <span
          className="tree-caret"
          onClick={(e) => {
            e.stopPropagation();
            toggle();
          }}
        >
          {entry.isDir && !entry.isSymlink ? (expanded ? "▾" : "▸") : ""}
        </span>
        <span className="tree-icon">{categoryIcon(entry.category, entry.isDir)}</span>
        <span className="tree-name" title={entry.path}>
          {entry.name}
          {entry.isSymlink ? " ↪" : ""}
        </span>
        {!entry.isDir && <span className="tree-size">{formatBytes(entry.size)}</span>}
      </div>

      {expanded && (
        <div>
          {loading && <div className="tree-hint" style={{ paddingLeft: 8 + (depth + 1) * 16 }}>Đang tải…</div>}
          {error && <div className="tree-error" style={{ paddingLeft: 8 + (depth + 1) * 16 }}>{error}</div>}
          {children?.map((c) => (
            <TreeItem
              key={c.path}
              entry={c}
              depth={depth + 1}
              selectedPath={selectedPath}
              onSelect={onSelect}
            />
          ))}
          {children?.length === 0 && (
            <div className="tree-hint" style={{ paddingLeft: 8 + (depth + 1) * 16 }}>(trống)</div>
          )}
        </div>
      )}
    </div>
  );
}

interface TreeViewProps {
  root: string;
  selectedPath: string | null;
  onSelect: (entry: FileEntry) => void;
}

export function TreeView({ root, selectedPath, onSelect }: TreeViewProps) {
  const [entries, setEntries] = useState<FileEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setEntries(null);
    setError(null);
    api
      .listDir(root)
      .then((e) => !cancelled && setEntries(e))
      .catch((e) => !cancelled && setError(errMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [root]);

  if (error) return <div className="tree-error">{error}</div>;
  if (!entries) return <div className="tree-hint">Đang quét thư mục…</div>;

  return (
    <div className="tree">
      {entries.map((e) => (
        <TreeItem key={e.path} entry={e} depth={0} selectedPath={selectedPath} onSelect={onSelect} />
      ))}
    </div>
  );
}
