import type { RelayThreadOpenResult as Snapshot } from "../api/bindings/RelayThreadOpenResult";
import type { RelayActions } from "../api/bindings/RelayActions";
import type { ServerEvent } from "../api/bindings/ServerEvent";
import type { ThreadItemsResult } from "../api/bindings/ThreadItemsResult";

type Event = Extract<ServerEvent, { event: "thread.event" }>["data"];

// One instance per selected thread and authenticated connection. While a
// snapshot is in flight, retain only a bounded suffix of live changes.
export class ThreadStream {
  private snapshot?: Snapshot;
  private opening = false;
  private again = false;
  private stopped = false;
  private events: Event[] = [];
  private bytes = 0;
  private timer?: ReturnType<typeof setTimeout>;
  private retries = 0;
  private positions = new Map<string, number>();
  private actionRevision = 0;
  private refreshing?: object;
  private readonly actions: () => Promise<RelayActions>;
  private readonly id: string;
  private readonly read: () => Promise<Snapshot>;
  private readonly update: (snapshot?: Snapshot, checking?: boolean) => void;
  private readonly failure: () => void;
  snapshotSeq = 0;

  constructor(id: string, read: () => Promise<Snapshot>, update: (s?: Snapshot, checking?: boolean) => void, failure: () => void,
    actions: () => Promise<RelayActions>) {
    this.id = id;
    this.read = read;
    this.update = update;
    this.failure = failure;
    this.actions = actions;
  }

  close() {
    this.stopped = true;
    clearTimeout(this.timer);
    this.events = [];
  }

  prepend(page: ThreadItemsResult, snapshotSeq: number) {
    const current = this.snapshot;
    if (!current || this.stopped || this.opening || snapshotSeq !== this.snapshotSeq) return;
    const items = [...page.items.filter(i => !this.positions.has(i.id)), ...current.items];
    this.positions = new Map(items.map((item, i) => [item.id, i]));
    this.snapshot = { ...current, items, hasMore: page.hasMore };
    this.update(this.snapshot, !!this.refreshing);
    return true;
  }

  async reopen() {
    if (this.stopped) return;
    if (this.opening) { this.again = true; return; }
    this.opening = true;
    this.refreshing = undefined;
    if (this.snapshot) this.update(this.snapshot, true);
    this.snapshot = undefined;
    this.again = false;
    this.events = [];
    this.bytes = 0;
    try {
      const next = await this.read();
      if (this.stopped) return;
      if (next.thread.id !== this.id || !Number.isSafeInteger(next.seq)) throw Error();
      this.snapshot = next;
      this.positions = new Map(next.items.map((item, i) => [item.id, i]));
      this.snapshotSeq = next.seq;
      this.opening = false;
      if (this.again) { this.gap(); return; }
      this.flush(true);
    } catch {
      this.opening = false;
      if (!this.stopped) { this.update(undefined); this.failure(); }
    }
  }

  push(event: Event) {
    if (this.stopped || event.threadId !== this.id || this.again) return;
    const change = event.event;
    this.events.push(event);
    if (change.type === "text_delta") this.bytes += change.delta.length * 2;
    else if (this.opening) this.bytes += JSON.stringify(change).length * 2;
    else return this.flush();
    if (this.events.length > 512 || this.bytes > 2 * 1024 * 1024) {
      this.gap();
    } else if (!this.opening) {
      if (this.bytes >= 32768) this.flush();
      else this.timer ??= setTimeout(() => this.flush(), 16);
    }
  }

  // Never restore a turn or approval from a reply overtaken by a newer guard change. Until the new
  // ones are here the old ones stay on screen, and the host refuses them if they are over.
  async refreshActions() {
    if (!this.snapshot || this.stopped || this.opening) return;
    this.actionRevision++;
    this.update(this.snapshot, true);
    if (this.refreshing) return;
    const token = this.refreshing = {};
    try {
      while (this.snapshot && !this.stopped && !this.opening) {
        const revision = this.actionRevision;
        const actions = await this.actions();
        if (this.stopped || token !== this.refreshing || !this.snapshot) return;
        if (revision !== this.actionRevision) continue;
        if (actions.incarnation !== this.snapshot.incarnation) return this.gap();
        this.snapshot = { ...this.snapshot, turnId: actions.turnId, pendingActions: actions.pendingActions };
        this.update(this.snapshot);
        return;
      }
    } catch {
      if (!this.stopped && token === this.refreshing && this.snapshot) {
        this.snapshot = { ...this.snapshot, turnId: undefined, pendingActions: [] };
        this.update(this.snapshot);
        this.failure();
      }
    } finally {
      if (token === this.refreshing) this.refreshing = undefined;
    }
  }

  private gap() {
    this.snapshot = undefined;
    this.update(undefined);
    if (this.opening) { this.again = true; return; }
    if (++this.retries > 2) { this.close(); this.failure(); return; }
    void this.reopen();
  }

  private flush(publishSnapshot = false) {
    clearTimeout(this.timer);
    this.timer = undefined;
    const page = this.snapshot;
    if (!page || this.stopped || this.opening) return;
    const next = { ...page };
    let guards = false;
    for (const entry of this.events) {
      if (entry.seq <= next.seq) continue;
      const e = entry.event;
      if (!Number.isSafeInteger(entry.seq) || entry.seq !== next.seq + 1) return this.gap();
      next.seq = entry.seq;
      switch (e.type) {
        case "text_delta": {
          const index = this.positions.get(e.itemId);
          // A command that still runs can be older than the loaded page.
          if (index === undefined && next.hasMore) continue;
          if (index === undefined) return this.gap();
          const item = next.items[index]!;
          if (item.type === "tool_call") continue;
          if (item.type !== "agent_message" && item.type !== "reasoning") return this.gap();
          if (next.items === page.items) next.items = page.items.slice();
          next.items[index] = { ...item, text: item.text + e.delta };
          break;
        }
        case "item_added":
        case "item_updated": {
          const item = e.item;
          const index = this.positions.get(item.id);
          if (item.type === "request") {
            const pending = (next.pendingRequests ?? []).filter(p => p.id !== item.id &&
              (p.type !== "request" || p.requestId !== item.requestId));
            if (!item.resolution) pending.push(item);
            next.pendingRequests = pending.sort((a, b) => a.ordinal - b.ordinal);
            guards = true;
          }
          if (item.type === "turn_end" || item.type === "user_message") guards = true;
          // A resolved request may be older than the visible history page.
          if (index === undefined && next.hasMore && item.ordinal < (next.items[0]?.ordinal ?? 0)) break;
          if (index === undefined) {
            if (item.ordinal <= (next.items.at(-1)?.ordinal ?? 0)) return this.gap();
            this.positions.set(item.id, next.items.length);
          } else if (next.items[index]!.ordinal !== item.ordinal) return this.gap();
          if (next.items === page.items) next.items = page.items.slice();
          next.items[index ?? next.items.length] = item;
          break;
        }
        case "summary":
          if (e.thread.id !== this.id) return this.gap();
          next.thread = e.thread;
          guards = true;
          break;
        case "usage": next.usage = e.usage; break;
        case "queue": next.queue = e.messages; break;
        case "options": next.options = e.options; break;
        case "commands": next.commands = e.commands; break;
        default: return this.gap();
      }
      publishSnapshot = true;
    }
    this.events = [];
    this.bytes = 0;
    this.retries = 0;
    this.snapshot = next;
    if (guards) void this.refreshActions();
    else if (publishSnapshot) this.update(next, !!this.refreshing);
  }
}
