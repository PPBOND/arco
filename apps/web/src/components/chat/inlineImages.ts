import { useEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import { RpcFailure } from "~/api/protocol";
import { useStore } from "~/state/store";

/** How large a picture shows. The host sends about that many pixels instead of the whole file. */
export type ImageSize = "thumbnail" | "shown" | "whole";
const EDGE: Record<ImageSize, number> = { thumbnail: 192, shown: 1280, whole: 4096 };

export interface ImageSource {
  cwd: string;
  path: string;
  /** Named by a tool call. A reply can name any path, which only the desktop's own page reads as it is. */
  tool: boolean;
}

export interface LoadedImage {
  src: string;
  /** Width and height of the picture itself, when this is a smaller copy. */
  fullSize?: [number, number];
}

type Listener = (image: LoadedImage | null) => void;
type Read = { source: ImageSource; size: ImageSize; listeners: Set<Listener>; started: boolean };
const pending = new Map<string, Read>();
const cache = new Map<string, { image: LoadedImage; expires: number }>();
const CACHE_LIMIT = 24 * 1024 * 1024;
const READS = 4;
let cachedLength = 0;
let active = 0;

const isRemote = () => !!useStore.getState().app?.remoteClient;
const keyOf = (source: ImageSource, size: ImageSize) => JSON.stringify([source.tool, source.cwd, source.path, size]);

async function readImage(read: Read) {
  const transport = client();
  const { cwd, path, tool } = read.source;
  const remote = isRemote();
  // Nothing leaves this computer for a file on it, so only its thumbnails are scaled.
  const params = { cwd, path, ...(remote || read.size === "thumbnail" ? { edge: EDGE[read.size] } : {}) };
  const request = () => tool || remote
    ? transport.request("workspace.readFile", params).then((file) => file.content)
    : transport.request("workspace.inlineImage", params);
  try {
    return await request();
  } catch (error) {
    if (!(error instanceof RpcFailure)) return null;
    if (error.code === "disconnected" && transport.status() !== "open") {
      await new Promise<void>((resolve) => {
        const unsubscribe = transport.onStatus((status) => {
          if (status === "open") { unsubscribe(); resolve(); }
        });
      });
    } else if (error.code === "busy") {
      await new Promise((resolve) => setTimeout(resolve, 200));
    } else if (error.code !== "disconnected") return null;
    return read.listeners.size ? request().catch(() => null) : null;
  }
}

function store(key: string, image: LoadedImage) {
  const shown = cache.get(key);
  if (shown) {
    cachedLength -= shown.image.src.length;
    cache.delete(key);
  }
  // A file can change while its conversation stays open. Asking another computer costs the whole transfer.
  const expires = Date.now() + (isRemote() ? 600_000 : 30_000);
  cache.set(key, { image: shown?.image.src === image.src ? shown.image : image, expires });
  cachedLength += image.src.length;
  while (cachedLength > CACHE_LIMIT) {
    const oldest = cache.keys().next().value!;
    cachedLength -= cache.get(oldest)!.image.src.length;
    cache.delete(oldest);
  }
}

function drain() {
  for (const [key, read] of pending) {
    if (active >= READS) break;
    if (read.started) continue;
    read.started = true;
    active++;
    void readImage(read).then((content) => {
      if (content?.kind !== "image") return null;
      const image = { src: `data:${content.mimeType};base64,${content.base64}`, fullSize: content.fullSize };
      store(key, image);
      return cache.get(key)?.image ?? image;
    }).catch(() => null).then((image) => {
      pending.delete(key);
      active--;
      // A picture on show outlives a failed look at a newer one.
      if (image || !cache.has(key)) for (const listener of read.listeners) listener(image);
      drain();
    });
  }
}

const known = (source: ImageSource, size: ImageSize) => cache.get(keyOf(source, size))?.image;

/** Tells `listener` the picture, or null when there is none. An old one shows until it is read again. */
export function loadImage(source: ImageSource, size: ImageSize, listener: Listener) {
  const key = keyOf(source, size);
  const cached = cache.get(key);
  if (cached) {
    // The least recently used one leaves first.
    cache.delete(key);
    cache.set(key, cached);
    listener(cached.image);
    if (cached.expires > Date.now()) return () => {};
  }
  let read = pending.get(key);
  if (!read) {
    read = { source, size, listeners: new Set(), started: false };
    pending.set(key, read);
  }
  read.listeners.add(listener);
  drain();
  return () => {
    read.listeners.delete(listener);
    if (!read.started && !read.listeners.size) pending.delete(key);
  };
}

/** Reads a picture once `anchor` nears the view. It is undefined until then and null without one. One
 * read before shows at once, so a row that scrolls back does not flash. */
export function useImage<T extends HTMLElement>(source: ImageSource | null, size: ImageSize) {
  const anchor = useRef<T>(null);
  const [attempt, retry] = useState(0);
  const [read, setRead] = useState<{ key: string; image: LoadedImage | null }>();
  const { cwd, path, tool } = source ?? {};
  const key = cwd === undefined || path === undefined ? null : JSON.stringify([tool, cwd, path, size, attempt]);
  useEffect(() => {
    const node = anchor.current;
    if (!node || key === null || cwd === undefined || path === undefined) return;
    let cancel: (() => void) | undefined;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry?.isIntersecting) return;
      observer.disconnect();
      cancel = loadImage({ cwd, path, tool: !!tool }, size, (image) => setRead({ key, image }));
    }, { rootMargin: "200px" });
    observer.observe(node);
    return () => { observer.disconnect(); cancel?.(); };
  }, [key, cwd, path, tool, size]);
  const before = useMemo(() => source ? known(source, size) : undefined, [source, size]);
  return { anchor, image: read?.key === key ? read?.image : before, retry: () => retry((n) => n + 1) };
}
