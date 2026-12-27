export const THREAD_PAGE_SIZE = 200;
const MAX_REQUEST_ITEMS = 1_000;

interface HistoryItem {
  id: string;
  ordinal: number;
}

// A page may already contain events still in transit. Only the rows it supplied are ahead.
export const itemPageSeq = new WeakMap<HistoryItem, number>();

/** Changes outside the loaded range can overtake an older page. Keep only their sequence
 * numbers during the read. On overflow a page older than the discarded changes must retry. */
export class PageChanges {
  private readonly missed = new Map<string, number>();
  private discarded = 0;

  note(id: string, seq: number) {
    if (this.missed.size >= 512) {
      this.missed.clear();
      this.discarded = seq;
    }
    this.missed.set(id, seq);
  }

  stale(items: HistoryItem[], seq?: number) {
    return this.missed.size > 0 && items.some((item) => {
      const through = seq ?? itemPageSeq.get(item);
      return through !== undefined && through < (this.missed.get(item.id) ?? this.discarded);
    });
  }
}

interface Page<T> {
  items: T[];
  hasMore: boolean;
  seq?: number;
}

interface Batch<T> {
  pages: T[][];
  hasMore: boolean;
}

/**
 * Ordinary pagination grows the loaded snapshot by at least half until the end of history.
 * The UI still reveals one screenful at a time. Copying the accumulated items and building the
 * timeline once per geometric batch costs O(n) in total instead of one full scan per page.
 */
export async function readOlderBatch<T extends HistoryItem>({
  before,
  loadedCount,
  through,
  fetchPage,
  isCurrent,
  isKnown,
}: {
  before: number;
  loadedCount: number;
  through?: number;
  fetchPage: (before: number, limit: number) => Promise<Page<T>>;
  isCurrent: () => boolean;
  isKnown: (id: string) => boolean;
}): Promise<Batch<T> | null> {
  const needed = Math.max(THREAD_PAGE_SIZE, Math.ceil(loadedCount / 2));
  const pages: T[][] = [];
  const seen = new Set<string>();
  let remaining = needed;
  let hasMore = true;
  let cursor = before;

  while (hasMore && (remaining > 0 || (through !== undefined && cursor > through))) {
    if (!isCurrent()) return null;
    const distance = through === undefined ? 0 : cursor - through;
    const limit = Math.min(MAX_REQUEST_ITEMS, Math.max(remaining, distance, 1));
    const page = await fetchPage(cursor, limit);
    if (!isCurrent()) return null;

    hasMore = page.hasMore;
    const older: T[] = [];
    let next = cursor;
    for (const item of page.items) {
      if (item.ordinal >= cursor) continue;
      next = Math.min(next, item.ordinal);
      if (seen.has(item.id) || isKnown(item.id)) continue;
      seen.add(item.id);
      if (page.seq !== undefined) itemPageSeq.set(item, page.seq);
      older.push(item);
    }
    if (older.length > 0) {
      pages.push(older);
      remaining -= older.length;
    }
    if (next === cursor) break;
    cursor = next;
  }
  return { pages, hasMore };
}

export function prependHistory<T extends HistoryItem>(
  current: T[],
  pages: readonly T[][],
  known: Map<string, T>,
): T[] {
  const next: T[] = [];
  for (let page = pages.length - 1; page >= 0; page -= 1) {
    for (const item of pages[page]!) {
      if (known.has(item.id)) continue;
      known.set(item.id, item);
      next.push(item);
    }
  }
  if (next.length === 0) return current;
  for (const item of current) next.push(item);
  return next;
}
