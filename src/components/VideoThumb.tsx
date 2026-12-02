import { useEffect, useRef, useState } from "react";
import { api, assetUrl, errMessage } from "../api";
import type { MediaItem } from "../types";
import { clockTime, formatBytes, formatDuration } from "../format";

/**
 * Video tiles used to render a bare `<video preload="metadata">`, which WebKit
 * paints as a black rectangle until a frame is decoded — a wall of black
 * squares in the timeline.
 *
 * Posters now come from the backend (`video_thumbnail`), which extracts one
 * frame with ffmpeg and caches the JPEG on disk. That sidesteps the two things
 * that made the in-webview approach unreliable: a `media://` video is
 * cross-origin to the page, so canvas capture runs into canvas tainting and CORS
 * rules, and decoding dozens of clips inside WebKit stalls scrolling.
 *
 * The old canvas capture is kept as a fallback for machines without ffmpeg.
 * Either way decoding is lazy (IntersectionObserver), throttled, and cached by
 * path so filtering/scrolling never redoes the work.
 */

interface Thumb {
  /** JPEG data URL of the captured frame. */
  url: string;
  /** Clip length in seconds, when the container reports one. */
  duration: number | null;
}

/** Largest edge of the generated poster, in CSS-ish pixels (tiles are 150px). */
const THUMB_MAX_EDGE = 320;
/** Give up on a file after this long — some clips are truncated/corrupt. */
const CAPTURE_TIMEOUT_MS = 15_000;
/** Concurrent extractions. Enough to keep ffmpeg busy without a process storm. */
const MAX_CONCURRENT = 4;
/** Cap the poster cache so a huge conversation can't grow it without bound. */
const MAX_CACHE = 400;

const cache = new Map<string, Thumb | "failed">();
const inflight = new Map<string, Promise<Thumb>>();

let active = 0;
const waiting: (() => void)[] = [];

function remember(path: string, value: Thumb | "failed") {
  if (cache.size >= MAX_CACHE) {
    // Cheap FIFO eviction — insertion order is Map iteration order.
    const oldest = cache.keys().next();
    if (!oldest.done) cache.delete(oldest.value);
  }
  cache.set(path, value);
}

/** Run `job` once a decode slot frees up. */
function schedule<T>(job: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const start = () => {
      active++;
      job()
        .then(resolve, reject)
        .finally(() => {
          active--;
          waiting.shift()?.();
        });
    };
    if (active < MAX_CONCURRENT) start();
    else waiting.push(start);
  });
}

/**
 * Whether the backend can extract frames, probed once. A `false` here means no
 * ffmpeg on this machine, so every tile goes straight to the canvas fallback
 * instead of paying for an IPC round-trip it knows will fail.
 */
let backendProbe: Promise<boolean> | null = null;
function backendAvailable(): Promise<boolean> {
  backendProbe ??= api.videoThumbnailsAvailable().catch(() => false);
  return backendProbe;
}

/** Extract a poster frame in the backend (ffmpeg, disk-cached). */
async function extract(path: string): Promise<Thumb> {
  const t = await api.videoThumbnail(path, THUMB_MAX_EDGE);
  return { url: t.dataUri, duration: t.duration };
}

/** Decode a single frame of `path` into a data URL, inside the webview. */
function capture(path: string): Promise<Thumb> {
  return new Promise<Thumb>((resolve, reject) => {
    const video = document.createElement("video");
    // The media:// handler sends Access-Control-Allow-Origin: *, so the canvas
    // stays untainted and toDataURL() is allowed.
    video.crossOrigin = "anonymous";
    video.muted = true;
    video.playsInline = true;
    video.preload = "auto";

    let settled = false;
    let wantSeek = false;

    const cleanup = () => {
      clearTimeout(timer);
      video.removeEventListener("loadedmetadata", onMeta);
      video.removeEventListener("loadeddata", onData);
      video.removeEventListener("seeked", onData);
      video.removeEventListener("error", onError);
      video.removeAttribute("src");
      video.load();
    };
    const done = (t: Thumb) => {
      if (settled) return;
      settled = true;
      cleanup();
      resolve(t);
    };
    const fail = (why: string) => {
      if (settled) return;
      settled = true;
      cleanup();
      reject(new Error(why));
    };

    const timer = setTimeout(() => fail("timeout"), CAPTURE_TIMEOUT_MS);

    function onMeta() {
      const d = video.duration;
      // Grab a frame slightly into the clip: frame 0 of a Zalo video is often
      // a black or transition frame.
      const target = Number.isFinite(d) && d > 0.6 ? Math.min(1, d / 4) : 0;
      if (target > 0) {
        wantSeek = true;
        try {
          video.currentTime = target;
        } catch {
          wantSeek = false;
        }
      }
    }

    function onData() {
      // While waiting for the seek, ignore the frame that arrives at t=0.
      if (wantSeek && video.currentTime === 0) return;
      const w = video.videoWidth;
      const h = video.videoHeight;
      if (!w || !h) return fail("no video track");

      const scale = Math.min(1, THUMB_MAX_EDGE / Math.max(w, h));
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(w * scale));
      canvas.height = Math.max(1, Math.round(h * scale));
      const ctx = canvas.getContext("2d");
      if (!ctx) return fail("no 2d context");
      try {
        ctx.drawImage(video, 0, 0, canvas.width, canvas.height);
        const url = canvas.toDataURL("image/jpeg", 0.82);
        const duration = Number.isFinite(video.duration) ? video.duration : null;
        done({ url, duration });
      } catch (e) {
        // Most likely a tainted canvas (SecurityError).
        fail(String(e));
      }
    }

    function onError() {
      fail("decode error");
    }

    video.addEventListener("loadedmetadata", onMeta);
    video.addEventListener("loadeddata", onData);
    video.addEventListener("seeked", onData);
    video.addEventListener("error", onError);
    video.src = assetUrl(path);
  });
}

/** Backend first, webview capture second. */
async function produce(path: string): Promise<Thumb> {
  if (await backendAvailable()) {
    try {
      return await extract(path);
    } catch (e) {
      // A per-file failure (corrupt clip, unreadable frame) shouldn't stop us
      // from trying the webview — it decodes differently and sometimes wins.
      console.warn(`video_thumbnail failed for ${path}: ${errMessage(e)}`);
    }
  }
  return capture(path);
}

/** Cached + throttled thumbnail lookup. */
function requestThumb(path: string): Promise<Thumb> {
  const hit = cache.get(path);
  if (hit === "failed") return Promise.reject(new Error("cached failure"));
  if (hit) return Promise.resolve(hit);

  const pending = inflight.get(path);
  if (pending) return pending;

  const p = schedule(() => produce(path))
    .then((t) => {
      remember(path, t);
      return t;
    })
    .catch((e) => {
      remember(path, "failed");
      throw e;
    })
    .finally(() => inflight.delete(path));
  inflight.set(path, p);
  return p;
}

/** Poster already captured for `path`, if any — used by the lightbox. */
export function cachedThumbUrl(path: string): string | undefined {
  const hit = cache.get(path);
  return hit && hit !== "failed" ? hit.url : undefined;
}

export function VideoThumb({ item, onOpen }: { item: MediaItem; onOpen: () => void }) {
  const [thumb, setThumb] = useState<Thumb | "failed" | null>(
    () => cache.get(item.path) ?? null
  );
  const boxRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (thumb) return;
    const el = boxRef.current;
    if (!el) return;

    let cancelled = false;
    const run = () => {
      requestThumb(item.path).then(
        (t) => !cancelled && setThumb(t),
        () => !cancelled && setThumb("failed")
      );
    };

    // Only decode tiles that are on (or near) screen.
    if (typeof IntersectionObserver === "undefined") {
      run();
      return () => {
        cancelled = true;
      };
    }
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          io.disconnect();
          run();
        }
      },
      { rootMargin: "300px" }
    );
    io.observe(el);
    return () => {
      cancelled = true;
      io.disconnect();
    };
  }, [item.path, thumb]);

  const meta = `${clockTime(item.modified)} · ${formatBytes(item.size)}`;

  return (
    <div className="bubble bubble-video" ref={boxRef} onClick={onOpen} title={item.fileName}>
      {thumb === null && <div className="thumb-pending">🎬</div>}
      {thumb === "failed" && (
        // No frame from either path. A bare <video> would paint a black
        // rectangle, so show a labelled placeholder instead.
        <div className="img-fallback">
          🎬
          <span>VIDEO</span>
        </div>
      )}
      {thumb && thumb !== "failed" && <img src={thumb.url} alt={item.fileName} />}

      <div className="play-badge">▶</div>
      {thumb && thumb !== "failed" && thumb.duration !== null && (
        <div className="video-dur">{formatDuration(thumb.duration)}</div>
      )}
      <div className="bubble-meta">{meta}</div>
    </div>
  );
}
