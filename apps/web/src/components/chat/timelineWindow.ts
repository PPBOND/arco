import { type RefObject, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import { pageVisible } from "~/lib/desktopChrome";

const OVERSCAN = 440;
const WINDOW_MARGIN = OVERSCAN / 2;
const WINDOW_THRESHOLD = 36;
const MIN_TAIL_ROWS = 24;

export class RowHeights {
  readonly positions = new Map<string, number>();
  private readonly sizes: Float64Array;
  private readonly sums: Float64Array;

  constructor(readonly keys: string[], measured: Map<string, number>, estimate: (index: number) => number) {
    this.sizes = new Float64Array(keys.length);
    this.sums = new Float64Array(keys.length + 1);
    keys.forEach((key, index) => {
      this.positions.set(key, index);
      const height = measured.get(key) ?? estimate(index);
      this.sizes[index] = height;
      const position = index + 1;
      this.sums[position]! += height;
      const parent = position + (position & -position);
      if (parent < this.sums.length) this.sums[parent]! += this.sums[position]!;
    });
  }

  top(index: number) {
    let height = 0;
    for (let position = index; position > 0; position -= position & -position) height += this.sums[position]!;
    return height;
  }

  rowAt(top: number) {
    let index = 0;
    for (let step = 2 ** Math.floor(Math.log2(this.keys.length || 1)); step > 0; step >>= 1) {
      const next = index + step;
      if (next < this.sums.length && this.sums[next]! <= top) {
        top -= this.sums[next]!;
        index = next;
      }
    }
    return Math.min(index, Math.max(0, this.keys.length - 1));
  }

  measure(index: number, measured: number) {
    const change = Math.max(1, measured) - this.sizes[index]!;
    if (Math.abs(change) < 0.5) return false;
    this.sizes[index]! += change;
    for (let position = index + 1; position < this.sums.length; position += position & -position) this.sums[position]! += change;
    return true;
  }
}

export function useTimelineWindow(
  rows: { keys: string[]; estimate: (index: number) => number },
  floor: number,
  scroller: RefObject<HTMLDivElement | null>,
  content: RefObject<HTMLDivElement | null>,
  hasOlderControl: boolean,
  followTail: boolean,
  initialKey: string | undefined,
) {
  const origin = useRef<HTMLDivElement>(null);
  const originTop = useRef<number | null>(null);
  const reader = useRef<{ key: string; offset: number }>(undefined);
  const [, updateWindow] = useState(0);
  const [height, setHeight] = useState(800);
  const [measurements, setMeasurements] = useState(0);
  const cache = useRef(new Map<string, number>());
  const layout = useMemo(() => new RowHeights(rows.keys, cache.current, rows.estimate), [rows]);
  const count = rows.keys.length;
  const virtual = count - floor > WINDOW_THRESHOLD;
  const reading = reader.current;
  const key = initialKey ?? reading?.key;
  const view = Math.max(floor, key ? layout.positions.get(key) ?? floor : count - MIN_TAIL_ROWS);
  const viewTop = layout.top(view) + (!initialKey && reading && reading.key === rows.keys[view] ? reading.offset : 0);
  const start = virtual
    ? Math.max(floor, followTail
      ? Math.min(count - MIN_TAIL_ROWS, layout.rowAt(layout.top(count) - height - OVERSCAN))
      : layout.rowAt(viewTop - OVERSCAN))
    : floor;
  const end = virtual && !followTail
    ? Math.min(count, Math.max(view + 1, layout.rowAt(viewTop + height + OVERSCAN) + 1))
    : count;

  const reveal = useCallback((key: string) => {
    if (reader.current?.key === key && reader.current.offset === 0) return;
    reader.current = { key, offset: 0 };
    updateWindow((revision) => revision + 1);
  }, []);

  const update = useCallback((element: HTMLDivElement, top: number, force = false) => {
    if (!origin.current || count === 0) return false;
    if (force) originTop.current = null;
    originTop.current ??= top + origin.current.getBoundingClientRect().top - element.getBoundingClientRect().top;
    const position = layout.top(floor) + Math.max(0, top - originTop.current);
    if (!force && virtual && !followTail &&
        (start === floor || position >= layout.top(start) + WINDOW_MARGIN) &&
        (end === count || position + height <= layout.top(end) - WINDOW_MARGIN)) return false;

    const row = Math.max(floor, layout.rowAt(position));
    const next = { key: rows.keys[row]!, offset: position - layout.top(row) };
    if (reader.current?.key === next.key && Math.abs(reader.current.offset - next.offset) < 0.5) return false;
    reader.current = next;
    if (!virtual || followTail) return false;
    updateWindow((revision) => revision + 1);
    return true;
  }, [count, layout, floor, virtual, followTail, start, end, height, rows.keys]);

  useLayoutEffect(() => { originTop.current = null; }, [floor, count, hasOlderControl]);

  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const measureViewport = () => {
      originTop.current = null;
      if (pageVisible() && element.clientHeight > 0) setHeight(element.clientHeight);
    };
    measureViewport();
    const observer = new ResizeObserver(measureViewport);
    observer.observe(element);
    document.addEventListener("visibilitychange", measureViewport);
    return () => {
      observer.disconnect();
      document.removeEventListener("visibilitychange", measureViewport);
    };
  }, [scroller]);

  const observation = useRef<{
    root: HTMLDivElement; observer: ResizeObserver; rows: Set<Element>;
    first?: HTMLElement; last?: HTMLElement;
  }>(undefined);
  const current = useRef({ layout, virtual });
  useLayoutEffect(() => {
    current.current = { layout, virtual };
    const root = content.current;
    if (!root) return;
    if (observation.current?.root !== root) {
      observation.current?.observer.disconnect();
      const observer = new ResizeObserver((entries) => {
        const { layout, virtual } = current.current;
        let changed = false;
        for (const entry of entries) {
          if (!observation.current?.rows.has(entry.target)) continue;
          const key = (entry.target as HTMLElement).dataset.rowId;
          const index = key === undefined ? undefined : layout.positions.get(key);
          if (index === undefined || !key) continue;
          const size = entry.borderBoxSize[0]?.blockSize ?? entry.target.getBoundingClientRect().height;
          if (size <= 0 || !layout.measure(index, size)) continue;
          cache.current.set(key, size);
          changed = true;
        }
        if (changed && virtual) setMeasurements((revision) => revision + 1);
      });
      observation.current = { root, observer, rows: new Set() };
    }
    const { observer, rows: previous } = observation.current;
    const next = new Set<Element>();
    observation.current.first = undefined;
    observation.current.last = undefined;
    for (const child of root.children) {
      if (!(child instanceof HTMLElement) || !child.dataset.rowId) continue;
      observation.current.first ??= child;
      observation.current.last = child;
      next.add(child);
      if (!previous.has(child)) observer.observe(child);
    }
    for (const child of previous) if (!next.has(child)) observer.unobserve(child);
    observation.current.rows = next;
  }, [content, layout, start, end, virtual]);
  useLayoutEffect(() => () => {
    observation.current?.observer.disconnect();
    observation.current = undefined;
  }, []);

  const reconcileViewport = useCallback(() => {
    const element = scroller.current;
    const observed = observation.current;
    if (!virtual || followTail || initialKey || !element?.clientHeight || !pageVisible() ||
        !observed?.first || !observed.last) return;
    const viewport = element.getBoundingClientRect();
    const first = observed.first.getBoundingClientRect();
    const last = observed.last.getBoundingClientRect();
    const above = start > floor && first.top >= viewport.bottom;
    const below = end < count && last.bottom <= viewport.top;
    if (!above && !below) return;
    // A scroll correction or a resize can leave the reader in an unmounted spacer
    // without a scroll event that would otherwise recalculate the window.
    if (!update(element, element.scrollTop, true)) {
      element.scrollTop += (above ? first.top : last.top) - viewport.top;
    }
  }, [scroller, virtual, followTail, initialKey, start, floor, end, count, update]);

  return {
    origin, start, end, measurements, update, reveal, reconcileViewport,
    top: virtual ? layout.top(start) - layout.top(floor) : 0,
    bottom: virtual ? layout.top(count) - layout.top(end) : 0,
  };
}
