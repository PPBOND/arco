import type { RelayThreadOpenResult as Snapshot } from "../api/bindings/RelayThreadOpenResult";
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
  private readonly id: string;
  private readonly read: () => Promise<Snapshot>;
  private readonly update: (snapshot?: Snapshot) => void;
  private readonly failure: () => void;
  snapshotSeq = 0;

  constructor(id: string, read: () => Promise<Snapshot>, update: (s?: Snapshot) => void, failure: () => void) {
    this.id = id;
    this.read = read;
    this.update = update;
    this.failure = failure;
  }

  close() {
    this.stopped = true;
    clearTimeout(this.timer);
    this.events = [];
  }

  prepend(page: ThreadItemsResult, snapshotSeq: number) {
    const current = this.snapshot;
    if (!current || this.stopped || this.opening || snapshotSeq !== this.snapshotSeq) return;
    const ids = new Set(current.items.map(i => i.id));
    this.snapshot = { ...current, items: [...page.items.filter(i => !ids.has(i.id)), ...current.items], hasMore: page.hasMore };
    this.update(this.snapshot);
  }

  async reopen() {
    if (this.stopped) return;
    if (this.opening) { this.again = true; return; }
    this.opening = true;
    this.again = false;
    this.events = [];
    this.bytes = 0;
    try {
      const next = await this.read();
      if (this.stopped) return;
      if (next.thread.id !== this.id || !Number.isSafeInteger(next.seq)) throw Error();
      this.snapshot = next;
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
    if (change.type !== "text_delta") {
      // The snapshot contains the authoritative pending-action and turn guards.
      // An event arriving during an open may already be covered by its seq.
      if (!this.opening) { void this.reopen(); return; }
      this.events.push(event);
      this.bytes += JSON.stringify(change).length * 2;
    } else {
      this.events.push(event);
      this.bytes += change.delta.length * 2;
    }
    if (this.events.length > 512 || this.bytes > 2 * 1024 * 1024) {
      this.gap();
    } else if (!this.opening) {
      if (this.bytes >= 32768) this.flush();
      else this.timer ??= setTimeout(() => this.flush(), 16);
    }
  }

  private gap() {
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
    let items = page.items;
    let seq = page.seq;
    let last = items.length - 1;
    for (const entry of this.events) {
      if (entry.seq <= seq) continue;
      const e = entry.event;
      if (entry.seq !== seq + 1 || e.type !== "text_delta") return this.gap();
      if (items[last]?.id !== e.itemId) last = items.findIndex(i => i.id === e.itemId);
      const item = items[last];
      // Tool cards only show the summary. Consume their sequence without
      // reopening the thread or retaining terminal output in the browser.
      if (item?.type === "tool_call") { seq = entry.seq; continue; }
      if (!item || (item.type !== "agent_message" && item.type !== "reasoning")) return this.gap();
      if (items === page.items) items = items.slice();
      items[last] = { ...item, text: item.text + e.delta };
      seq = entry.seq;
    }
    this.events = [];
    this.bytes = 0;
    this.retries = 0;
    this.snapshot = { ...page, items, seq };
    if (publishSnapshot || items !== page.items) this.update(this.snapshot);
  }
}
