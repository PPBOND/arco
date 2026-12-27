import { create } from "zustand";
import type { ConversationRow } from "~/api/bindings/ConversationRow";
import type { ServerEvent } from "~/api/bindings/ServerEvent";
import type { TimelinePage } from "~/api/bindings/TimelinePage";
import type { TimelineRequest } from "~/api/bindings/TimelineRequest";
import { type Params, type Result, RpcFailure, THREAD_LOOKUP_LIMIT } from "~/api/protocol";
import type { Item } from "~/api/types";
import { prependHistory, readOlderBatch } from "./threadHistory";

// Once another model, account or agent has taken over, a conversation lies in several threads, or in
// several parts of one. `threads.open` reads only the thread that is open. This holds what came before.

/** What one of them said before the next one took over. */
export interface PastSegment {
  /** Its number in the conversation. A later segment has a higher one. */
  seq: number;
  threadId: string;
  model: string | null;
  /** Where it lies in its thread, without `end`. An older core tells neither and sends only texts. */
  start?: number;
  end?: number;
  /** What is loaded of it, up to its end. They are stand-ins, see `standIn`. */
  items: Item[];
  byId: Map<string, Item>;
  /** Whether it has items before these. */
  hasMore: boolean;
  /** Where its next page of texts ends, for an older core. */
  before: number | null;
  /** Its record was deleted or lost. */
  gone: boolean;
  /** How far to read back if this record returns. */
  removedCount?: number;
}

export interface PastHistory {
  revision: number;
  /** Where the present segment begins in the open thread. What is before that belongs to earlier ones. */
  first: number;
  /** Those that are loaded, the oldest first. */
  segments: PastSegment[];
  /** The one before them. Null if there is none, undefined if nobody has asked yet. */
  next: TimelinePage | null | undefined;
  /** Only missing members of loaded segments need attention on a list upsert. */
  missing?: ReadonlySet<string>;
}

export interface Past {
  /** The thread that the conversation goes on in. Another one than the open thread if that was succeeded. */
  active: string;
  /** Keep a succeeded thread read-only while its destination is deleted. */
  activeMissing?: boolean;
  /** Null if nothing came before, undefined while that is unknown. */
  history: PastHistory | null | undefined;
  loading: boolean;
  error: string | null;
}

const SPAN = 2 ** 32;
const prefix = (seq: number) => `past:${seq}:`;
/** Before every item of the open thread, whose ordinals begin at 0, and after all earlier segments. */
const place = (seq: number, ordinal: number) => (seq - 2 ** 20) * SPAN + ordinal;

const stored = new WeakMap<Item, Item>();

/**
 * Takes the place of an item in the timeline. IDs and turns are unique and ordinals increase only
 * within one thread, and the timeline needs that across the whole conversation.
 */
function standIn(seq: number, item: Item): Item {
  const made: Item = { ...item, id: prefix(seq) + item.id, turnId: item.turnId && prefix(seq) + item.turnId, ordinal: place(seq, item.ordinal) };
  // Nobody can answer it any more.
  if (made.type === "request") made.resolution ??= { type: "cancelled" };
  stored.set(made, item);
  return made;
}

/** The item as its own thread has it, which is how the core knows it. */
export function storedItem<T extends Item>(item: T): T {
  return (stored.get(item) as T | undefined) ?? item;
}

/** The segment of an ID that a stand-in has, whether for itself or for its turn. */
export function pastSegment(past: Past | undefined, id: string): PastSegment | undefined {
  const seq = /^past:(\d+):/.exec(id)?.[1];
  return seq === undefined ? undefined : past?.history?.segments.find((segment) => segment.seq === Number(seq));
}

/** The line at the end of a segment that says who took over. It has a place in the timeline as items have. */
export function takeoverItem({ seq, byId }: PastSegment): Item {
  const id = prefix(seq);
  let item = byId.get(id);
  if (!item) {
    item = { id, ordinal: place(seq, SPAN - 1), ts: null, turnId: null, type: "notice", level: "info", text: "", detail: null };
    byId.set(id, item);
  }
  return item;
}

export const canLoadEarlier = (history: PastHistory | null | undefined) =>
  !!history && (!!history.segments[0]?.hasMore || history.next !== null);

/** An older core sends texts alone. They count down from the end of the segment, where the first page lies. */
function textItems(seq: number, loaded: number, rows: ConversationRow[]): Item[] {
  return rows.map(({ role, text }, index) => {
    const ordinal = SPAN / 2 - loaded - rows.length + index;
    const at = { id: `text-${ordinal}`, ordinal, ts: null, turnId: null };
    return standIn(seq, role === "User" ? { ...at, type: "user_message", content: [{ type: "text", text }] }
      : role.startsWith("Assistant") ? { ...at, type: "agent_message", text, streaming: false }
      : { ...at, type: "notice", level: "info", text, detail: null });
  });
}

/** What is still the same after a segment was read again keeps its object, so its row is not drawn again. */
function keepSame(fresh: PastSegment, held: PastSegment): PastSegment {
  const items = fresh.items.map((item) => {
    const known = held.byId.get(item.id);
    return known && JSON.stringify(known) === JSON.stringify(item) ? known : item;
  });
  return { ...fresh, items, byId: new Map(items.map((item) => [item.id, item])) };
}

function removed(segment: PastSegment): PastSegment {
  return { ...segment, gone: true, removedCount: segment.removedCount ?? segment.items.length,
    items: [], byId: new Map(), hasMore: false, before: null };
}

/** `after` is the segment that follows. */
function begin({ page, model, start, end }: TimelinePage, after: { threadId: string; start?: number }): PastSegment {
  const { segment: seq, threadId, before } = page;
  const segment = { seq, threadId, model, byId: new Map<string, Item>(), gone: false };
  if (start === undefined || end === undefined) {
    const items = textItems(seq, 0, page.rows);
    for (const item of items) segment.byId.set(item.id, item);
    return { ...segment, items, before, hasMore: before !== null };
  }
  // What a thread holds between two segments that follow each other in it belongs to the earlier one.
  const until = after.threadId === threadId ? Math.max(end, after.start ?? end) : end;
  return { ...segment, start, end: until, items: [], before: null, hasMore: until > start };
}

type Asked = "conversations.activeMember" | "conversations.timeline" | "threads.items" | "threads.lookup";

export interface PastSource {
  request: <M extends Asked>(method: M, params: Params<M>) => Promise<Result<M>>;
  /** What the reader is told of a failure. */
  explain: (error: unknown) => string;
  /** So many items make a page, without their pictures. Else a page grows with what is loaded. */
  pageSize?: number;
}

/** The relay page has an error's code alone. */
const codeOf = (error: unknown) => (error instanceof RpcFailure ? error.code : error instanceof Error ? error.message : "");
const isChanged = (error: unknown) => (error instanceof RpcFailure ? error.message === "Timeline changed" : codeOf(error) === "busy");
/** What an older core answers to a method that it does not know, or not for this device. Everything else is a failure. */
const isUnknown = (error: unknown) => ["not_found", "bad_request", "unauthorized"].includes(codeOf(error));

/** Reads and holds the earlier segments of the conversations at the other end of `request`. */
export function createPast({ request, explain, pageSize }: PastSource) {
  /** By open thread. A thread that never had a successor or a predecessor is not here. */
  const usePast = create<Record<string, Past>>(() => ({}));

  const { getState: get, setState: set } = usePast;

  /** So many conversations keep their earlier segments after the reader has left them. */
  const KEPT = 6;

  function patch(threadId: string, change: Partial<Past>) {
    const { [threadId]: before, ...others } = get();
    const past: Past = { active: threadId, history: undefined, loading: false, error: null, ...before, ...change };
    set({ ...Object.fromEntries(Object.entries(others).slice(1 - KEPT)), [threadId]: past }, true);
  }

  /** `null` if there is no such segment. The transport makes an empty object of that. */
  async function readPage(params: TimelineRequest): Promise<TimelinePage | null> {
    const page = await request("conversations.timeline", params);
    return page && "page" in page ? page : null;
  }

  /** The segment `seq` or the last one before it, without its texts where the core tells its range. */
  const readRange = (threadId: string, at?: { revision: number; segment: number }) => readPage({ threadId, ...at, boundsOnly: true });

  /** One page more of a segment, or null if nobody waits for it any more. A page that leads no further back
   * is the last one, whatever the core says, or the reading would never end. */
  async function readSegment(threadId: string, revision: number, segment: PastSegment, isCurrent: () => boolean): Promise<PastSegment | null> {
    const { seq, start, end, items, byId } = segment;
    if (start === undefined || end === undefined) {
      const page = await readPage({ threadId, revision, segment: seq, before: segment.before ?? undefined });
      if (!isCurrent()) return null;
      const before = page?.page.before ?? null;
      const hasMore = before !== null && (segment.before === null || before < segment.before);
      return { ...segment, items: prependHistory(items, [textItems(seq, items.length, page?.page.rows ?? [])], byId), before, hasMore };
    }
    const before = items[0] ? storedItem(items[0]).ordinal : end;
    const fetchPage = async (before: number, limit: number) => {
      const page = await request("threads.items", {
        threadId: segment.threadId, before, limit, deferTerminalOutput: true, ...(pageSize ? { deferImages: true } : {}),
      });
      const own = page.items.filter((item) => item.ordinal >= start);
      return { items: own, hasMore: page.hasMore && own.length === page.items.length && (own[0]?.ordinal ?? start) > start };
    };
    const batch = await (pageSize
      ? fetchPage(before, pageSize).then((page) => (isCurrent() ? { pages: [page.items], hasMore: page.hasMore } : null))
      : readOlderBatch<Item>({ before, loadedCount: items.length, fetchPage, isCurrent, isKnown: (id) => byId.has(prefix(seq) + id) })
    ).catch((error: unknown) => {
      if (codeOf(error) === "not_found") return "gone" as const;
      throw error;
    });
    if (!batch) return null;
    if (batch === "gone") return removed(segment);
    const longer = prependHistory(items, batch.pages.map((page) => page.map((item) => standIn(seq, item))), byId);
    return { ...segment, items: longer, hasMore: batch.hasMore && longer.length > items.length };
  }

  /** One page more. Null if the history was replaced meanwhile. */
  async function readBack(threadId: string, history: PastHistory, isCurrent: () => boolean): Promise<PastHistory | null> {
    const { revision, first } = history;
    let { segments, next } = history;
    if (segments[0] && !segments[0].hasMore && next === undefined) {
      next = await readRange(threadId, { revision, segment: segments[0].seq - 1 });
      if (!isCurrent()) return null;
    }
    let oldest: PastSegment | null | undefined = segments[0];
    if (oldest?.hasMore) {
      segments = segments.slice(1);
    } else {
      if (!next) return isCurrent() ? { ...history, next } : null;
      oldest = begin(next, segments[0] ?? { threadId, start: first });
      if (history.missing?.has(oldest.threadId)) oldest = removed(oldest);
      next = next.next === null ? null : undefined;
    }
    // The first page of texts came with the segment itself.
    if (oldest.hasMore && !(oldest.start === undefined && oldest !== history.segments[0])) {
      oldest = await readSegment(threadId, revision, oldest, isCurrent);
    }
    if (!oldest || !isCurrent()) return null;
    // Asked now, the top of the conversation does not offer more where there is none.
    if (!oldest.hasMore && next === undefined) {
      next = await readRange(threadId, { revision, segment: oldest.seq - 1 }).catch(() => undefined);
    }
    const missing = oldest.gone ? new Set(history.missing).add(oldest.threadId) : history.missing;
    return isCurrent() ? { ...history, segments: [oldest, ...segments], next, missing } : null;
  }

  /** Reads as much of a segment as was loaded of it before, and no more if it has grown. */
  async function reread(threadId: string, revision: number, begun: PastSegment, held: PastSegment, isCurrent: () => boolean): Promise<PastSegment | null> {
    if (held.gone && begun.start === undefined && !begun.items.length && !begun.hasMore) return held;
    let segment: PastSegment | null = begun;
    const count = held.gone ? Math.max(held.removedCount ?? 0, 1) : held.items.length;
    while (segment?.hasMore && segment.items.length < count) {
      segment = await readSegment(threadId, revision, segment, isCurrent);
    }
    if (segment?.gone && held.gone) return held;
    return segment && keepSame(segment, held);
  }

  /** Goes on with what a new revision has of the loaded segments, from the latest one back. A rollback can
   * leave a segment its range and take or replace its items, so they are read again. What is loaded stays
   * on the screen until then. What cannot be read goes, and the reader can load it. Null if the loaded
   * segments were dropped or renewed by someone else meanwhile, and then nothing more is read. */
  async function renew(threadId: string, page: TimelinePage, current: () => boolean, restore = true): Promise<PastHistory | null> {
    const held = get()[threadId]?.history;
    const { revision, first } = page;
    const same = held?.revision === revision;
    if (same && (!restore || !held.missing?.size)) return held;
    // Another page of the old revision can still arrive. It is replaced as well.
    const isCurrent = () => current() && get()[threadId]?.history?.revision === held?.revision;
    const segments: PastSegment[] = [];
    const missing = new Set<string>();
    let next: TimelinePage | null | undefined = page;
    const loaded = held?.segments ?? [];
    for (let index = loaded.length - 1; index >= 0; index--) {
      const segment = loaded[index]!;
      if (same && !segment.gone) {
        segments.push(segment);
        next = undefined;
        continue;
      }
      try {
        if (same && !next) next = await readRange(threadId, { revision, segment: segment.seq });
        if (!isCurrent() || !next) break;
        const begun = begin(next, segments.at(-1) ?? { threadId, start: first });
        if (begun.seq !== segment.seq || begun.threadId !== segment.threadId) break;
        const fresh = await reread(threadId, revision, begun, segment, isCurrent);
        if (!fresh) return null;
        if (fresh.gone) missing.add(fresh.threadId);
        segments.push(fresh);
        next = undefined;
        if (fresh.hasMore) break;
        if (!same) next = await readRange(threadId, { revision, segment: fresh.seq - 1 });
      } catch {
        break;
      }
      if (!isCurrent()) return null;
    }
    segments.reverse();
    if (same && segments.length === loaded.length && segments.length && !segments[0]!.hasMore) {
      next = held.next;
      if (next && held.missing?.has(next.page.threadId)) next = await readRange(threadId, { revision, segment: next.page.segment });
    }
    return isCurrent() ? { revision, first, segments, next, missing } : null;
  }

  // Deletions do not advance the revision. Check member IDs, including a cached page of
  // texts from an older host. A failed or unsupported lookup proves no deletion.
  const verifying = new Map<string, Set<string>>();
  async function verifyMembers(threadId: string, history: PastHistory, current: () => boolean) {
    const members = new Set(history.segments.map((segment) => segment.threadId));
    if (history.next) members.add(history.next.page.threadId);
    members.delete(threadId);
    const ids = [...members];
    verifying.set(threadId, members);
    try {
      for (let at = 0; at < ids.length; at += THREAD_LOOKUP_LIMIT) {
        const threadIds = ids.slice(at, at + THREAD_LOOKUP_LIMIT);
        const result = await request("threads.lookup", { threadIds }).catch(() => null);
        if (!current() || get()[threadId]?.history !== history) return false;
        if (!result?.threads) {
          for (const id of threadIds) members.delete(id);
          continue;
        }
        for (const thread of result.threads) members.delete(thread.id);
      }
      if (members.size) hideMembers(threadId, history, members);
      return !!history.missing && [...history.missing].some((id) => !members.has(id));
    } finally {
      if (verifying.get(threadId) === members) verifying.delete(threadId);
    }
  }

  async function check(threadId: string, current: () => boolean, verify: boolean) {
    const held = get()[threadId]?.history;
    const restore = verify && !!held && await verifyMembers(threadId, held, current);
    if (!current()) return;
    let active: unknown;
    try {
      active = await request("conversations.activeMember", { threadId });
    } catch (error) {
      if (!current()) return;
      if (!isUnknown(error)) {
        // Not knowing is not the same as nothing. The reader can ask again, and opening the thread does.
        if (get()[threadId]?.history === undefined) patch(threadId, { error: explain(error) });
        return;
      }
      active = null;
    }
    if (!current()) return;
    const past = get()[threadId];
    if (typeof active !== "string") {
      if (past?.activeMissing) return;
      // A reconnect can miss the removal. A null route alone can also mean membership ended.
      if (verify && past && past.active !== threadId) {
        const found = await request("threads.lookup", { threadIds: [past.active] }).catch(() => null);
        if (!current()) return;
        if (found?.threads?.length === 0) {
          patch(threadId, { activeMissing: true });
          return;
        }
      }
      if (past && !past.history?.segments.length) {
        const { [threadId]: _, ...others } = get();
        set(others, true);
      }
      return;
    }
    if (past?.active !== active || past.activeMissing) patch(threadId, { active, activeMissing: false, error: null });
    if (active !== threadId) return;
    try {
      const page = await readRange(threadId);
      if (!current()) return;
      const history = page && await renew(threadId, page, current, restore);
      if (current() && (!page || history) && get()[threadId]?.history !== history) patch(threadId, { history, error: null });
    } catch (error) {
      if (current() && !get()[threadId]?.history) patch(threadId, { error: explain(error) });
    }
  }

  const checks = new Map<string, Promise<void>>();
  const loads = new Map<string, Promise<boolean>>();
  const scheduled = new Map<string, { timer: ReturnType<typeof setTimeout>; verify: boolean }>();

  function cancelScheduled(id: string) {
    clearTimeout(scheduled.get(id)?.timer);
    scheduled.delete(id);
  }

  /** Asks where the conversation goes on and what came before this thread. Both can change while no one looks. */
  function checkPast(threadId: string, force = false, verify = force): Promise<void> {
    const running = checks.get(threadId);
    if (running && !force) return running;
    if (force) {
      cancelScheduled(threadId);
      if (loads.delete(threadId) && get()[threadId]) patch(threadId, { loading: false });
    }
    const current = (): boolean => checks.get(threadId) === asked;
    const asked = Promise.resolve().then(() => current() ? check(threadId, current, verify) : undefined).finally(() => {
      if (current()) checks.delete(threadId);
    });
    checks.set(threadId, asked);
    return asked;
  }

  /** Coalesce a burst and ask once after any pre-receipt check. A takeover can also
   * leave and return to the same thread before either notification arrives. */
  function schedule(id: string, shown: (id: string) => boolean, verify = false) {
    if (!shown(id)) return;
    const pending = scheduled.get(id);
    if (pending) {
      pending.verify ||= verify;
      return;
    }
    const timer = setTimeout(async () => {
      await checks.get(id);
      const next = scheduled.get(id);
      if (next?.timer !== timer) return;
      scheduled.delete(id);
      if (shown(id)) void checkPast(id, false, next.verify);
    }, 200);
    scheduled.set(id, { timer, verify });
  }

  // A deletion does not advance the timeline revision. Discard cached texts, including the
  // first page of an older host's next segment, without disturbing other members.
  function hideMembers(id: string, history: PastHistory, ids: ReadonlySet<string>) {
    let next = history.next;
    const nextRemoved = next && ids.has(next.page.threadId);
    if (!nextRemoved && !history.segments.some((segment) => ids.has(segment.threadId))) return false;
    const missing = new Set(history.missing);
    const segments = history.segments.map((segment) => {
      if (!ids.has(segment.threadId)) return segment;
      missing.add(segment.threadId);
      return removed(segment);
    });
    if (next && nextRemoved) {
      missing.add(next.page.threadId);
      next = { ...next, page: { ...next.page, rows: [], before: null } };
    }
    loads.delete(id);
    patch(id, { history: { ...history, next, segments, missing }, loading: false });
    return true;
  }

  function removeMembers(ids: ReadonlySet<string>) {
    for (const id of ids) {
      cancelScheduled(id);
      verifying.delete(id);
      checks.delete(id);
      loads.delete(id);
    }
    for (const [id, { history, active }] of Object.entries(get())) {
      if (ids.has(id)) {
        const { [id]: _, ...others } = get();
        set(others, true);
        continue;
      }
      const affected = history && hideMembers(id, history, ids);
      if (ids.has(active)) patch(id, { activeMissing: true });
      if (ids.has(active) || (checks.has(id) && (affected || history === undefined))) void checkPast(id, true);
    }
  }

  function handlePastEvent(event: ServerEvent, shown: (id: string) => boolean) {
    switch (event.event) {
      case "thread.event": {
        const { threadId, event: change } = event.data;
        if (change.type === "summary") {
          schedule(threadId, shown);
        } else if (change.type === "item_added" &&
          (change.item.type === "user_message" || change.item.type === "agent_message" || change.item.type === "turn_end")) {
          const past = get()[threadId];
          if (past && past.active !== threadId) schedule(threadId, shown);
        }
        break;
      }
      case "thread.completed":
        schedule(event.data.thread.id, shown);
        break;
      case "threads.upserted":
        for (const thread of event.data.threads) {
          schedule(thread.id, shown);
          // A restore can overtake a lookup that still omitted the member.
          for (const members of verifying.values()) members.delete(thread.id);
        }
        for (const [id, { history, active, activeMissing }] of Object.entries(get())) {
          // A handoff names the previous and new members. Undo names only the restored one.
          if (active !== id && (activeMissing || event.data.threads.length > 1 || checks.has(id)) &&
              event.data.threads.some((thread) => thread.id === active)) schedule(id, shown);
          const missing = history?.missing;
          if (missing?.size && event.data.threads.some((thread) => missing.has(thread.id))) schedule(id, shown, true);
        }
        break;
      case "threads.removed":
        removeMembers(new Set(event.data.threadIds));
        break;
    }
  }

  async function read(threadId: string, current: () => boolean): Promise<boolean> {
    if (!current()) return false;
    if (checks.has(threadId) || get()[threadId]?.history === undefined) await checkPast(threadId);
    for (let renewed = false; ;) {
      if (!current()) return false;
      const history = get()[threadId]?.history;
      // That nothing came before is an answer as well.
      if (!history) return !get()[threadId]?.error;
      try {
        const longer = await readBack(threadId, history, () => current() && get()[threadId]?.history === history);
        if (!longer || !current()) continue;
        patch(threadId, { history: longer });
        // An empty segment gives the reader nothing to go on with.
        if (longer.segments[0]?.items.length || !canLoadEarlier(longer)) return true;
      } catch (error) {
        if (!current()) return false;
        if (isChanged(error) && !renewed) {
          renewed = true;
          const page = await readRange(threadId).catch(() => undefined);
          if (!current() || get()[threadId]?.history !== history) continue;
          if (page !== undefined) {
            const fresh = page && await renew(threadId, page, current);
            if (current() && (!page || fresh)) patch(threadId, { history: fresh });
            continue;
          }
        }
        patch(threadId, { error: explain(error) });
        return false;
      }
    }
  }

  /** Loads what comes before the loaded segments, one page at a time. Answers whether that went well. */
  function loadEarlier(threadId: string): Promise<boolean> {
    const running = loads.get(threadId);
    if (running) return running;
    patch(threadId, { loading: true, error: null });
    const current = (): boolean => loads.get(threadId) === load;
    const load = Promise.resolve().then(() => read(threadId, current)).finally(() => {
      if (!current()) return;
      loads.delete(threadId);
      if (get()[threadId]) patch(threadId, { loading: false });
    });
    loads.set(threadId, load);
    return load;
  }

  /** Finds an item that the open thread holds before the present segment, and loads back to it if need be. */
  async function findPast(threadId: string, itemId: string, ordinal: number): Promise<Item | undefined> {
    for (;;) {
      const history = get()[threadId]?.history;
      const segment = history?.segments.find(({ threadId: id, start = 0, end = 0 }) => id === threadId && start <= ordinal && ordinal < end);
      const item = segment?.byId.get(prefix(segment.seq) + itemId);
      if (item || segment?.hasMore === false || !canLoadEarlier(history) || !await loadEarlier(threadId)) return item;
    }
  }

  return { usePast, checkPast, handlePastEvent, loadEarlier, findPast };
}
