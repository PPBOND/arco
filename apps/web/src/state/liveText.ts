import { useCallback, useSyncExternalStore } from "react";
import type { Item } from "~/api/types";

type Listener = () => void;
export type StreamText = { parts: string[]; end: number; tail?: string };
const TEXT_TAIL_SIZE = 4096;
const textStreams = new WeakMap<Item, StreamText>();
type TextState = {
  seq: number;
  items: Map<string, Item>;
  changed: Map<string, Item>;
};

export const threadEvents = new Map<string, TextState>();
const rowListeners = new Map<string, Map<string, Set<Listener>>>();
const threadListeners = new Map<string, Set<Listener>>();
let pendingText = new Map<string, Set<string>>();
let textFrame: number | undefined;

export function resetThreadEvents(threadId: string, items: Item[], seq: number) {
  pendingText.delete(threadId);
  threadEvents.set(threadId, { seq, items: new Map(items.map((item) => [item.id, item])), changed: new Map() });
}

export function trackTextDelta(previous: Item, next: Item, delta: string) {
  if (previous.type !== "agent_message" && previous.type !== "reasoning") return;
  const stream = textStreams.get(previous);
  const parts = stream && stream.end === stream.parts.length
    ? stream.parts
    : [previous.text];
  parts.push(delta);
  const tail = previous.type === "reasoning"
    ? delta.length >= TEXT_TAIL_SIZE
      ? delta.slice(-TEXT_TAIL_SIZE)
      : ((stream?.tail ?? previous.text.slice(-TEXT_TAIL_SIZE)) + delta).slice(-TEXT_TAIL_SIZE)
    : undefined;
  textStreams.set(next, { parts, end: parts.length, tail });
}

export function streamText(item: Item): StreamText | undefined {
  return textStreams.get(item);
}

export function emitLiveText(threadId: string, item: Item) {
  const state = threadEvents.get(threadId);
  if (!state) return;
  // Keep the latest item available immediately for the next delta. Notify subscribers once before
  // paint, so a burst of deltas for the same row causes one React update.
  state.changed.set(item.id, item);
  if (!rowListeners.get(threadId)?.has(item.id) && !threadListeners.has(threadId)) return;
  let dirty = pendingText.get(threadId);
  if (!dirty) {
    dirty = new Set();
    pendingText.set(threadId, dirty);
  }
  dirty.add(item.id);
  if (textFrame !== undefined) return;
  textFrame = requestAnimationFrame(() => {
    textFrame = undefined;
    const ready = pendingText;
    pendingText = new Map();
    for (const [id, items] of ready) {
      if (!threadEvents.has(id)) continue;
      const rows = rowListeners.get(id);
      for (const itemId of items) rows?.get(itemId)?.forEach((listener) => listener());
      threadListeners.get(id)?.forEach((listener) => listener());
    }
  });
}

export function subscribeThreadText(threadId: string, listener: Listener) {
  const listeners = threadListeners.get(threadId) ?? new Set<Listener>();
  threadListeners.set(threadId, listeners);
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) threadListeners.delete(threadId);
  };
}

export function useLiveItem(threadId: string, item: Item) {
  const id = item.id;
  const subscribe = useCallback((listener: Listener) => {
    const rows = rowListeners.get(threadId) ?? new Map<string, Set<Listener>>();
    const listeners = rows.get(id) ?? new Set<Listener>();
    rowListeners.set(threadId, rows);
    rows.set(id, listeners);
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) rows.delete(id);
      if (rows.size === 0) rowListeners.delete(threadId);
    };
  }, [threadId, id]);
  const snapshot = useCallback(() => {
    const state = threadEvents.get(threadId);
    return state?.items.get(id) === item ? state.changed.get(id) ?? item : item;
  }, [threadId, id, item]);
  return useSyncExternalStore(subscribe, snapshot);
}
