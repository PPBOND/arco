import type { ThreadsListResult } from "../api/bindings/ThreadsListResult";

/** Rebuild the loaded window from the fresh first page, following only its cursors. */
export async function readThreadPages(
  read: (cursor?: string) => Promise<ThreadsListResult>,
  depth: number,
  current: () => boolean,
  threads: ThreadsListResult["threads"] = [],
) {
  const seen = new Set<string>();
  let cursor: string | undefined;
  for (let pages = 1; ; pages++) {
    const page = await read(cursor);
    if (!current()) return;
    threads.push(...page.threads);
    const nextCursor = page.nextCursor;
    if (nextCursor && seen.has(nextCursor)) throw new Error("Repeated thread cursor");
    if (!nextCursor || pages >= depth) return { threads, nextCursor, pages };
    seen.add(nextCursor);
    cursor = nextCursor;
  }
}

/** One outstanding page per folder. A new filter cancels queued work and
 * invalidates running responses without borrowing additional request slots. */
export class ProjectPages {
  private active = 0;
  private generation = 0;
  private readonly pending = new Map<string, Promise<void>>();
  private readonly queue: Array<{ run: () => void; cancel: () => void }> = [];

  get version() { return this.generation; }

  reset() {
    this.generation++;
    this.pending.clear();
    for (const job of this.queue.splice(0)) job.cancel();
  }

  request(path: string, load: (current: () => boolean) => Promise<void>): Promise<void> {
    const pending = this.pending.get(path);
    if (pending) return pending;
    const generation = this.generation;
    const current = () => generation === this.generation;
    const task = new Promise<void>((resolve, reject) => {
      this.queue.push({
        cancel: resolve,
        run: () => {
          this.active++;
          void Promise.resolve().then(() => current() ? load(current) : undefined).then(resolve, reject).finally(() => {
            if (current()) this.pending.delete(path);
            this.active--;
            this.pump();
          });
        },
      });
    });
    this.pending.set(path, task);
    this.pump();
    return task;
  }

  private pump() {
    while (this.active < 4 && this.queue.length) this.queue.shift()!.run();
  }
}
