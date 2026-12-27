import { MessageSquareTextIcon } from "~/components/icons";
import { type PointerEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import type { ReviewNote, ReviewSide } from "~/api/types";
import { useT } from "~/i18n";
import { cn, randomId } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { Spinner } from "../ui/primitives";
import { Button } from "../ui/button";
import { Popover, PopoverPopup } from "../ui/overlay";

export type ReviewRange = { side: ReviewSide; startLine: number; endLine: number; contextLine?: number };
type Point = { side: ReviewSide; line: number; group: string; contextLine?: number };
type Draft = ReviewRange & { id: string; text: string; anchor: HTMLElement; textRange?: Range; resolvedPath?: string };

function workspacePath(root: string, path: string) {
  if (!root || /^(?:[A-Za-z]:)?[/\\]/.test(path)) return path;
  const windows = /^[A-Za-z]:|^\\\\/.test(root);
  return root.replace(/[/\\]+$/, "") + (windows ? "\\" + path.replaceAll("/", "\\") : "/" + path);
}

export function useReview({ cwd, path, oldPath, snapshot, commit, notes, blocked: reason, repoRoot, resolvedPath }: {
  cwd: string; path: string; oldPath?: string; snapshot: string; notes: ReviewNote[]; blocked?: string;
  /** Full id of the commit whose changes are reviewed, rather than the work tree's. */
  commit?: string;
  repoRoot?: string; resolvedPath?: string;
}) {
  const [added, setAdded] = useState<ReviewNote[]>([]);
  const saved = useMemo(() => [...notes, ...added.filter((note) => !notes.some((entry) => entry.id === note.id))], [notes, added]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [selection, setSelection] = useState<ReviewRange | null>(null);
  const [notesOpen, setNotesOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const area = useRef<HTMLDivElement>(null);
  const afterSave = useRef<Draft | null>(null);
  const t = useT();
  const blocked = draft && draft.resolvedPath !== resolvedPath ? t("review.staleDraft") : reason;
  useEffect(() => { afterSave.current = null; }, [snapshot, blocked, path, cwd, commit, resolvedPath]);
  const drag = useRef<{ from: Point; range: ReviewRange | null; anchor: HTMLElement } | null>(null);

  function edit(range: ReviewRange, anchor: HTMLElement, textRange?: Range) {
    if (blocked) {
      toast.info(blocked);
      return;
    }
    if (pending) {
      if (draft && range.side === draft.side && range.startLine === draft.startLine && range.endLine === draft.endLine) return;
      afterSave.current = { ...range, anchor, textRange, resolvedPath, id: randomId(), text: "" };
      toast.info(t("common.save") + "…");
      return;
    }
    setError(null);
    setDraft((previous) => ({ ...range, anchor, textRange, resolvedPath, id: randomId(), text: previous?.text ?? "" }));
  }

  const cancel = useCallback(() => { setDraft(null); setError(null); }, []);

  function move(event: PointerEvent) {
    if (!drag.current) return;
    const hit = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-review-line]");
    if (!hit || !area.current?.contains(hit)) return;
    const { from } = drag.current;
    drag.current.anchor = hit;
    const to = Number(hit.dataset.reviewLine);
    const range = hit.dataset.reviewSide === from.side && hit.dataset.reviewGroup === from.group
      ? {
        side: from.side, startLine: Math.min(from.line, to), endLine: Math.max(from.line, to),
        contextLine: to < from.line && hit.dataset.reviewContext ? Number(hit.dataset.reviewContext) : from.contextLine,
      }
      : null;
    const previous = drag.current.range;
    if (previous?.startLine === range?.startLine && previous?.endLine === range?.endLine) return;
    drag.current.range = range;
    setSelection(range);
  }

  function finish(commit: boolean) {
    const selection = drag.current;
    drag.current = null;
    setSelection(null);
    if (commit && selection?.range) edit(selection.range, selection.anchor);
  }

  async function save() {
    if (!draft || pending || blocked || !draft.text.trim()) return;
    const route = useStore.getState().route;
    setPending(true);
    setError(null);
    try {
      const { anchor: _anchor, textRange: _textRange, ...fields } = draft;
      const note = await client().request("workspace.saveReview", { cwd, path, oldPath, snapshot, commit, ...fields });
      setAdded((current) => current.some((entry) => entry.id === note.id) ? current : [...current, note]);
      const next = afterSave.current;
      setDraft(next?.anchor.isConnected ? next : null);
      setNotesOpen(false);
      if (route.view === "thread") {
        actions.stageReview(route.threadId, { ...note, agentPath: workspacePath(repoRoot ?? cwd, resolvedPath ?? note.path), commit });
      }
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      afterSave.current = null;
      setPending(false);
    }
  }

  return {
    area, draft, edit, saved, snapshot, pending, blocked, error, save, notesOpen, setNotesOpen,
    active: selection ?? draft,
    change: (text: string) => setDraft((current) => current && { ...current, text }),
    cancel,
    stage: (note: ReviewNote) => {
      const route = useStore.getState().route;
      if (route.view === "thread") {
        actions.stageReview(route.threadId, { ...note, agentPath: workspacePath(repoRoot ?? cwd, resolvedPath ?? note.path), commit });
        setNotesOpen(false);
      }
    },
    gutter: {
      onPointerDown: (event: PointerEvent<HTMLButtonElement>, point: Point) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        const range = { side: point.side, startLine: point.line, endLine: point.line, contextLine: point.contextLine };
        drag.current = { from: point, range, anchor: event.currentTarget };
        setSelection(range);
      },
      onPointerMove: move,
      onPointerUp: (event: PointerEvent<HTMLButtonElement>) => { move(event); finish(true); },
      onPointerCancel: () => finish(false),
      onLostPointerCapture: () => { if (drag.current) finish(false); },
    },
  };
}

type Review = ReturnType<typeof useReview>;

export function overlaps(range: ReviewRange | null, side: ReviewSide, first: number, last = first) {
  return range?.side === side && range.startLine <= last && range.endLine >= first;
}

export function ReviewGutter({ review, side, line, group = "file", width, contextLine }: {
  review: Review; side: ReviewSide; line: number | null; group?: string; width: string; contextLine?: number;
}) {
  const t = useT();
  const style = { width };
  const gutterClass = "box-content shrink-0 select-none px-2 text-end tabular-nums";
  if (line === null) return <span aria-hidden style={style} className={gutterClass} />;
  const point = { side, line, group, contextLine };
  const notes = review.saved.filter((note) => note.snapshot === review.snapshot && overlaps(note, side, line));
  const marked = notes.length > 0;
  const selected = overlaps(review.active, side, line);
  const sideLabel = side === "source" ? "" : t(side === "old" ? "review.old" : "review.new");
  return (
    <button
      type="button"
      style={style}
      aria-label={t("review.line", { side: sideLabel, line })}
      title={marked ? notes.map((note) => note.text).join("\n").slice(0, 240) : t("review.lineHint")}
      data-review-line={line}
      data-review-side={side}
      data-review-group={group}
      data-review-context={contextLine}
      aria-pressed={selected}
      className={cn(
        gutterClass, "touch-none cursor-crosshair self-start rounded-sm text-muted-foreground/75 hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring",
        marked && "bg-info/20 font-semibold text-info-foreground",
        selected && "bg-info/30 text-foreground",
      )}
      onPointerDown={(event) => review.gutter.onPointerDown(event, point)}
      onPointerMove={review.gutter.onPointerMove}
      onPointerUp={review.gutter.onPointerUp}
      onPointerCancel={review.gutter.onPointerCancel}
      onLostPointerCapture={review.gutter.onLostPointerCapture}
      onClick={(event) => { if (event.detail === 0) review.edit({ side, startLine: line, endLine: line, contextLine }, event.currentTarget); }}
    >
      {line}
    </button>
  );
}

function rangeLabel(range: ReviewRange) {
  return range.startLine === range.endLine ? String(range.startLine) : `${range.startLine}–${range.endLine}`;
}

export function ReviewControls({ review, onJump, visible = true }: { review: Review; onJump: (note: ReviewNote) => void; visible?: boolean }) {
  const t = useT();
  const { draft } = review;
  const describe = (range: ReviewRange) => {
    const lines = t("review.lines", { lines: rangeLabel(range) });
    return range.side === "source" ? lines : `${t(range.side === "old" ? "review.old" : "review.new")} · ${lines}`;
  };
  return (
    <>
      {draft && visible ? (
        <Popover open>
          <PopoverPopup anchor={draft.anchor} className="w-[min(21rem,calc(100vw-1rem))] p-0">
            <form
              className="w-full space-y-2 p-3"
              onSubmit={(event) => { event.preventDefault(); void review.save(); }}
              onKeyDown={(event) => {
                if (event.key === "Escape" && !event.nativeEvent.isComposing && !review.pending) {
                  event.preventDefault();
                  event.stopPropagation();
                  review.cancel();
                }
              }}
            >
              <label className="flex items-center gap-1.5 text-xs font-medium" htmlFor={draft.id}>
                <MessageSquareTextIcon className="size-3.5 shrink-0 text-muted-foreground" />{t("review.add")} · {describe(draft)}
              </label>
              <textarea
                key={draft.id}
                id={draft.id}
                autoFocus
                rows={2}
                value={draft.text}
                maxLength={4096}
                readOnly={review.pending}
                className="block w-full resize-y rounded-md border bg-background px-2 py-1.5 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
                onChange={(event) => review.change(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    void review.save();
                  }
                }}
              />
              {review.blocked || review.error ? <p role="alert" className="break-words text-xs text-destructive-foreground">{review.blocked ?? review.error}</p> : null}
              <div className="flex justify-end gap-2">
                <Button type="button" variant="ghost" size="xs" disabled={review.pending} onClick={review.cancel}>{t("common.cancel")}</Button>
                <Button type="submit" size="xs" aria-busy={review.pending} disabled={review.pending || !!review.blocked || !draft.text.trim()}>
                  {review.pending && <Spinner className="size-3" />}{t("common.save")}
                </Button>
              </div>
            </form>
          </PopoverPopup>
        </Popover>
      ) : null}
      {review.saved.length ? (
        <div className="shrink-0 border-b bg-background">
          <Button
            variant="ghost" size="xs" className="m-1" aria-expanded={review.notesOpen}
            onClick={() => review.setNotesOpen(!review.notesOpen)}
          >
            <MessageSquareTextIcon />{t("review.count", { n: review.saved.length })}
          </Button>
          {review.notesOpen ? (
            <ul className="max-h-40 space-y-2 overflow-auto px-3 pb-2 text-xs">
              {review.saved.map((note) => {
                const stale = note.snapshot !== review.snapshot;
                return (
                  <li key={note.id} className="rounded-md border px-2 py-1.5">
                    <div className="flex flex-wrap items-center gap-1 font-mono text-muted-foreground">
                      {stale ? (
                        <span>{describe(note)} · {t("review.stale")}</span>
                      ) : (
                        <button type="button" className="text-info-foreground hover:underline" onClick={() => onJump(note)}>{describe(note)}</button>
                      )}
                      {note.side !== "source" ? <span className="break-all">{note.path}</span> : null}
                      <Button size="xs" variant="ghost-muted" className="ms-auto font-sans" onClick={() => review.stage(note)}>{t("review.toComposer")}</Button>
                    </div>
                    <p className="mt-1 whitespace-pre-wrap break-words">{note.text}</p>
                  </li>
                );
              })}
            </ul>
          ) : null}
        </div>
      ) : null}
    </>
  );
}

export const ROW_HEIGHT = 20;
/** What the red and green rows of a diff mean; sits at the end of the file's header row. */
export function DiffLegend() {
  const t = useT();
  return (
    <span className="flex shrink-0 items-center gap-1 text-2xs @max-[26rem]:hidden">
      <span className="rounded bg-diff-deletion px-1.5 py-0.5 text-diff-deletion-foreground">− {t("changes.before")}</span>
      <span className="rounded bg-diff-addition px-1.5 py-0.5 text-diff-addition-foreground">+ {t("changes.after")}</span>
    </span>
  );
}

export const REVIEW_WINDOW_THRESHOLD = 200;
const OVERSCAN = 16;

export function ReviewCode({ text, html, highlight, language, fixed }: {
  text: string;
  html?: string;
  highlight?: ((text: string, language: string | undefined) => string | null) | null;
  language?: string;
  fixed: boolean;
}) {
  const markup = useMemo(() => html ?? (text.length <= 512 ? highlight?.(text, language) : null), [html, highlight, language, text]);
  const className = cn("min-w-0 whitespace-pre pe-4", !fixed && "code-wrap-line");
  return markup
    ? <span className={className} dangerouslySetInnerHTML={{ __html: markup }} />
    : <span className={className}>{text || " "}</span>;
}

export function ReviewLines({ count, jump, area, className, renderRow, onRange }: {
  count: number;
  jump?: { index: number; request: number };
  area: React.RefObject<HTMLDivElement | null>;
  className?: string;
  renderRow: (index: number, fixed: boolean) => ReactNode;
  /** Called with the rendered rows, `first` inclusive and `end` exclusive. */
  onRange?: (first: number, end: number) => void;
}) {
  const fixed = count > REVIEW_WINDOW_THRESHOLD;
  const [topRow, setTopRow] = useState(0);
  const [viewportRows, setViewportRows] = useState(21);
  const first = fixed ? Math.max(0, topRow - OVERSCAN) : 0;
  const end = fixed ? Math.min(count, topRow + viewportRows + 1 + OVERSCAN) : count;

  useEffect(() => { onRange?.(first, end); }, [onRange, first, end]);

  useEffect(() => {
    const element = area.current;
    if (!element || !fixed) return;
    const update = () => {
      setViewportRows(Math.ceil(element.clientHeight / ROW_HEIGHT));
      setTopRow(Math.floor(element.scrollTop / ROW_HEIGHT));
    };
    const observer = new ResizeObserver(update);
    observer.observe(element);
    update();
    return () => observer.disconnect();
  }, [area, fixed]);

  useEffect(() => {
    const element = area.current;
    if (!element || !jump || jump.index < 0 || jump.index >= count) return;
    if (fixed) {
      element.scrollTop = Math.max(0, (jump.index + 0.5) * ROW_HEIGHT - element.clientHeight / 2);
      setTopRow(Math.floor(element.scrollTop / ROW_HEIGHT));
    } else {
      element.querySelector(`[data-review-row="${jump.index}"]`)?.scrollIntoView({ block: "center" });
    }
  }, [area, fixed, count, jump]);

  return (
    <div ref={area} className={cn("min-h-0 overflow-auto", className)} onScroll={fixed ? (event) => setTopRow(Math.floor(event.currentTarget.scrollTop / ROW_HEIGHT)) : undefined}>
      <div className={cn("font-mono text-xs leading-5", fixed ? "min-w-max" : "code-wrap-block min-w-max")}
        style={fixed ? { paddingTop: first * ROW_HEIGHT, paddingBottom: (count - end) * ROW_HEIGHT } : undefined}>
        {Array.from({ length: Math.max(0, end - first) }, (_, offset) => {
          const index = first + offset;
          return <div key={index} data-review-row={index} style={fixed ? { height: ROW_HEIGHT } : undefined}>{renderRow(index, fixed)}</div>;
        })}
      </div>
    </div>
  );
}
