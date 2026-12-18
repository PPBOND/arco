import { client } from "~/api/client";
import { RpcFailure } from "~/api/protocol";

type Listener = (src: string | null) => void;
type Read = { tool: boolean; cwd: string; path: string; listeners: Set<Listener>; started: boolean };
const pending = new Map<string, Read>();
const cache = new Map<string, { src: string; expires: number }>();
const CACHE_LIMIT = 12 * 1024 * 1024;
let cachedLength = 0;
let active = 0;

async function readImage(read: Read) {
  const transport = client();
  const request = () => read.tool
    ? transport.request("workspace.readFile", { cwd: read.cwd, path: read.path }).then((file) => file.content)
    : transport.request("workspace.inlineImage", { cwd: read.cwd, path: read.path });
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

function drain() {
  for (const [key, read] of pending) {
    if (active >= 2) break;
    if (read.started) continue;
    read.started = true;
    active++;
    void readImage(read).then((content) => {
      if (content?.kind !== "image") return null;
      const src = `data:${content.mimeType};base64,${content.base64}`;
      cache.set(key, { src, expires: Date.now() + 30_000 });
      cachedLength += src.length;
      while (cachedLength > CACHE_LIMIT) {
        const oldest = cache.keys().next().value!;
        cachedLength -= cache.get(oldest)!.src.length;
        cache.delete(oldest);
      }
      return src;
    }).catch(() => null).then((src) => {
      pending.delete(key);
      active--;
      for (const listener of read.listeners) listener(src);
      drain();
    });
  }
}

export function loadInlineImage(cwd: string, path: string, listener: Listener, tool = false) {
  const key = JSON.stringify([tool, cwd, path]);
  const cached = cache.get(key);
  if (cached) {
    cache.delete(key);
    if (cached.expires > Date.now()) {
      cache.set(key, cached);
      listener(cached.src);
      return () => {};
    }
    cachedLength -= cached.src.length;
  }
  let read = pending.get(key);
  if (!read) {
    read = { tool, cwd, path, listeners: new Set(), started: false };
    pending.set(key, read);
  }
  read.listeners.add(listener);
  drain();
  return () => {
    read.listeners.delete(listener);
    if (!read.started && !read.listeners.size) pending.delete(key);
  };
}
