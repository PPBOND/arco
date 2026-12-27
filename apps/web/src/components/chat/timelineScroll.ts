// Scroll target and pane-ownership helpers for Timeline; nested-scroll and follow
// state concepts adapted from T3 Code (MIT).

export type FollowMode = "following" | "released";

export interface VisibleAnchor {
  readonly itemId: string;
  readonly offset: number;
  /** Where the row ends. It stays there when what comes before gives the row space or a name on top. */
  readonly bottom?: number;
  readonly row?: HTMLElement;
}

const UP_KEYS = new Set(["PageUp", "Home", "ArrowUp"]);
const DOWN_KEYS = new Set(["PageDown", "End", "ArrowDown"]);
const OVERLAY_SCROLLBAR_HIT_PX = 16;
const ANCHOR_THRESHOLD_PX = 4;

let lastInteractedScroller: HTMLElement | null = null;

export function markInteractedScroller(scroller: HTMLElement | null): void {
  lastInteractedScroller = scroller;
}

export function clearInteractedScroller(scroller: HTMLElement): void {
  if (lastInteractedScroller === scroller) lastInteractedScroller = null;
}

export function hasScrollableHistory(scroller: HTMLElement): boolean {
  return scroller.scrollTop > 1 && scroller.scrollHeight > scroller.clientHeight + 1;
}

/** Returns true when a vertical scroll gesture at `target` scrolls `timeline` rather than a nested scrollable container. */
export function isTimelineScrollTarget(
  target: EventTarget | null,
  timeline: HTMLElement,
  deltaY: number,
  wheel?: Pick<WheelEvent, "deltaX" | "shiftKey">,
): boolean {
  if (!(target instanceof Element) || !timeline.contains(target) || deltaY === 0) return false;
  if (wheel?.shiftKey || Math.abs(wheel?.deltaX ?? 0) > Math.abs(deltaY)) return false;

  for (let el: Element | null = target; el && el !== timeline; el = el.parentElement) {
    const style = getComputedStyle(el);
    if (style.overflowY !== "auto" && style.overflowY !== "scroll") continue;
    if (el.scrollHeight <= el.clientHeight + 1) continue;
    const canScroll = deltaY < 0 ? el.scrollTop > 0 : el.scrollTop < el.scrollHeight - el.clientHeight - 1;
    if (canScroll || style.overscrollBehaviorY === "contain" || style.overscrollBehaviorY === "none") {
      return false;
    }
  }
  return true;
}

export function isScrollbarHit(scroller: HTMLElement, clientX: number, target: EventTarget | null): boolean {
  if (target !== scroller) return false;
  const rect = scroller.getBoundingClientRect();
  const nativeWidth = scroller.offsetWidth - scroller.clientWidth;
  const gutter = nativeWidth > 0 ? nativeWidth : OVERLAY_SCROLLBAR_HIT_PX;
  const rtl = getComputedStyle(scroller).direction === "rtl";
  return rtl ? clientX - rect.left <= gutter : rect.right - clientX <= gutter;
}

function isEditableOrOverlayTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) {
    return true;
  }
  return Boolean(target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]'));
}

export function timelineScrollKeyDirection(
  event: KeyboardEvent,
  scroller: HTMLElement,
  isPrimary: boolean,
): "up" | "down" | null {
  if (event.defaultPrevented || event.isComposing || event.altKey) return null;

  let direction: "up" | "down" | null = null;
  if (event.key === " ") {
    if (!event.ctrlKey && !event.metaKey) direction = event.shiftKey ? "up" : "down";
  } else if (UP_KEYS.has(event.key)) {
    const allowedModifier =
      (!event.ctrlKey && !event.metaKey && !event.shiftKey) ||
      (event.key === "ArrowUp" && event.metaKey && !event.ctrlKey && !event.shiftKey) ||
      (event.key === "Home" && event.ctrlKey && !event.metaKey && !event.shiftKey);
    if (allowedModifier) direction = "up";
  } else if (DOWN_KEYS.has(event.key)) {
    const allowedModifier =
      (!event.ctrlKey && !event.metaKey && !event.shiftKey) ||
      (event.key === "ArrowDown" && event.metaKey && !event.ctrlKey && !event.shiftKey) ||
      (event.key === "End" && event.ctrlKey && !event.metaKey && !event.shiftKey);
    if (allowedModifier) direction = "down";
  }
  if (!direction) return null;

  if (isEditableOrOverlayTarget(event.target)) return null;
  if (document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) return null;

  const target = event.target;
  if (!(target instanceof Node)) return null;
  const deltaY = direction === "up" ? -1 : 1;
  if (scroller.contains(target)) {
    return isTimelineScrollTarget(target, scroller, deltaY) ? direction : null;
  }
  if (target === document.body || target === document.documentElement) {
    const owner = lastInteractedScroller?.isConnected ? lastInteractedScroller : null;
    if (owner === scroller || (!owner && isPrimary)) return direction;
  }
  return null;
}

export function findRowByItemId(scroller: HTMLElement, itemId: string): HTMLElement | null {
  const escaped = CSS.escape(itemId);
  return scroller.querySelector<HTMLElement>(`[data-row-id="${escaped}"], [data-row-id="group:${escaped}"]`);
}

export function captureVisibleAnchor(scroller: HTMLElement, content: HTMLElement | null, previous?: HTMLElement): VisibleAnchor | null {
  if (!content) return null;
  const scrollerTop = scroller.getBoundingClientRect().top;
  const threshold = scrollerTop + ANCHOR_THRESHOLD_PX;
  if (previous?.parentElement === content) {
    const bounds = previous.getBoundingClientRect();
    if (bounds.top <= threshold && bounds.bottom > threshold) {
      return anchorForRow(previous, bounds.top - scrollerTop);
    }
  }
  const children = content.children;
  let first = 0;
  let last = children.length - 1;
  // Timeline rows are contiguous, between the older-history control and the footer.
  while (first <= last && !children[first]!.hasAttribute("data-row-id")) first++;
  while (last > first && !children[last]!.hasAttribute("data-row-id")) last--;
  if (first > last) return null;

  while (first < last) {
    const middle = first + Math.floor((last - first) / 2);
    if (children[middle]!.getBoundingClientRect().bottom > threshold) last = middle;
    else first = middle + 1;
  }
  const row = children[first] as HTMLElement;
  const bounds = row.getBoundingClientRect();
  if (bounds.bottom <= threshold || bounds.top >= scrollerTop + scroller.clientHeight) return null;
  return anchorForRow(row, bounds.top - scrollerTop);
}

export function scrollAnchorDelta(scroller: HTMLElement, row: HTMLElement, offset: number): number {
  const { top, height } = row.getBoundingClientRect();
  const visibleOffset = -Math.max(0, height - ANCHOR_THRESHOLD_PX - 1);
  // A message that folded on remount may no longer contain the saved reading position.
  const target = offset < visibleOffset ? 0 : offset;
  return top - scroller.getBoundingClientRect().top - target;
}

function anchorForRow(row: HTMLElement, offset: number): VisibleAnchor | null {
  const rawId = row.dataset.rowId;
  if (!rawId) return null;
  const itemId = rawId.startsWith("group:") ? rawId.slice(6) : rawId;
  return { itemId, offset, row };
}
