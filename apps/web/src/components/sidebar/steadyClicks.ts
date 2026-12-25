import { type MouseEvent, useCallback, useEffect, useLayoutEffect, useRef } from "react";

/** How long a click can be on its way, and how long after a click a change of the list counts as
 *  its result. */
const SETTLES = 500;

export interface Place {
  top: number;
  /** When the row slid there without the user's doing. */
  slid: number;
}

/** Where the rows are now. One that is elsewhere than `before` has slid at `now`, unless the user
 *  moved it. */
export function settle(before: ReadonlyMap<string, Place>, tops: Iterable<readonly [string, number]>, now: number, own: boolean) {
  const places = new Map<string, Place>();
  for (const [key, top] of tops) {
    const old = before.get(key);
    const still = own || before.size === 0 ? -Infinity : now;
    places.set(key, { top, slid: old?.top === top ? old.slid : still });
  }
  return places;
}

/** A conversation that finishes can move the rows while a click is on its way. It was meant for
 *  the row that was there before, so the one that has just slid there ignores it. */
export function useSteadyClicks(tops: readonly (readonly [string, number])[]) {
  const places = useRef<ReadonlyMap<string, Place>>(new Map());
  const touched = useRef(-Infinity);
  useEffect(() => {
    const touch = () => {
      touched.current = performance.now();
    };
    window.addEventListener("pointerdown", touch, { capture: true, passive: true });
    return () => window.removeEventListener("pointerdown", touch, { capture: true });
  }, []);
  useLayoutEffect(() => {
    const now = performance.now();
    places.current = settle(places.current, tops, now, now - touched.current < SETTLES);
  }, [tops]);
  return useCallback((event: MouseEvent) => {
    const row = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-row]") : null;
    const place = places.current.get(row?.dataset.row ?? "");
    // The keyboard acts on the row that has the focus, wherever it is.
    const pointer = event.type !== "click" || event.detail > 0;
    if (!pointer || !place || performance.now() - place.slid >= SETTLES) return;
    event.preventDefault();
    event.stopPropagation();
  }, []);
}
