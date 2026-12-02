// Small formatting helpers shared across components.

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(1024));
  const val = bytes / Math.pow(1024, i);
  return `${val.toFixed(val >= 10 || i === 0 ? 0 : 1)} ${units[i]}`;
}

export function formatTime(epochSecs: number | null): string {
  if (!epochSecs) return "—";
  return new Date(epochSecs * 1000).toLocaleString();
}

const CATEGORY_ICONS: Record<string, string> = {
  database: "🗄️",
  cache: "♻️",
  avatar: "👤",
  sticker: "🌟",
  download: "⬇️",
  log: "📄",
  image: "🖼️",
  video: "🎬",
  audio: "🎵",
  json: "🧾",
  config: "⚙️",
  binary: "📦",
  other: "•",
};

export function categoryIcon(category: string, isDir: boolean): string {
  if (isDir) return "📁";
  return CATEGORY_ICONS[category] ?? "•";
}

/** Short relative time in Vietnamese, e.g. "3 giờ", "2 ngày", "5 tháng". */
export function relativeTime(epochSecs: number | null): string {
  if (!epochSecs) return "";
  const diff = Date.now() / 1000 - epochSecs;
  if (diff < 60) return "vừa xong";
  if (diff < 3600) return `${Math.floor(diff / 60)} phút`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} giờ`;
  if (diff < 86400 * 30) return `${Math.floor(diff / 86400)} ngày`;
  if (diff < 86400 * 365) return `${Math.floor(diff / 86400 / 30)} tháng`;
  return `${Math.floor(diff / 86400 / 365)} năm`;
}

/** Stable day bucket key (local date) for grouping a timeline. */
export function dayKey(epochSecs: number | null): string {
  if (!epochSecs) return "unknown";
  const d = new Date(epochSecs * 1000);
  return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
}

/** Human day label, e.g. "Hôm nay", "Hôm qua", or "16 Th7 2026". */
export function dayLabel(epochSecs: number | null): string {
  if (!epochSecs) return "Không rõ thời gian";
  const d = new Date(epochSecs * 1000);
  const today = new Date();
  const yesterday = new Date();
  yesterday.setDate(today.getDate() - 1);
  const sameDay = (a: Date, b: Date) =>
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate();
  if (sameDay(d, today)) return "Hôm nay";
  if (sameDay(d, yesterday)) return "Hôm qua";
  return `${d.getDate()} Th${d.getMonth() + 1} ${d.getFullYear()}`;
}

export function clockTime(epochSecs: number | null): string {
  if (!epochSecs) return "";
  const d = new Date(epochSecs * 1000);
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** Clip length as m:ss (or h:mm:ss for long videos). */
export function formatDuration(seconds: number): string {
  const total = Math.max(0, Math.round(seconds));
  const s = total % 60;
  const m = Math.floor(total / 60) % 60;
  const h = Math.floor(total / 3600);
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

/** Deterministic avatar color from an id/name (offline — no remote fetch). */
export function avatarColor(seed: string): string {
  let hash = 0;
  for (let i = 0; i < seed.length; i++) hash = (hash * 31 + seed.charCodeAt(i)) | 0;
  const hue = Math.abs(hash) % 360;
  return `hsl(${hue} 55% 45%)`;
}

export function initials(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  if (parts.length === 0) return "?";
  if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
  return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
}
