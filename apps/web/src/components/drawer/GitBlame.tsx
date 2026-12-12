import { type CSSProperties, type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { client } from "~/api/client";
import type { GitBlameRange, GitCommitSummary } from "~/api/types";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { BLAME_MAX, BLAME_MIN, setBlameWidth } from "~/state/prefs";
import { errorMessage } from "~/state/toast";
import { evictFarthest } from "./GitHistory";
import { ROW_HEIGHT } from "./Review";

/** Lines per cached block; a request covers whole blocks. */
const BLOCK = 200;
/** The core answers at most 2,000 lines per request. */
const MAX_BLOCKS_PER_REQUEST = 10;
const KEEP_BLOCKS = 40;
const BLAME_VAR = "--arco-blame-width";
const BLAME_DEFAULT = "36ch";
/**
 * Room kept for the line numbers and the code beside the blame column, both while dragging and when
 * a width saved in a wide pane is shown in a narrow one. index.css narrows the column by it too.
 */
const CODE_MIN = 200;
/** Below this width a run shows only the author dot and the age; the subject would be a few letters. */
const NARROW = 160;
const HOVER_DELAY = 450;
const CARD_WIDTH = 320;
/** The width cells take: the chosen one, shrunk to leave the code its room in the pane (the root is the container). */
const CELL_WIDTH = `max(${BLAME_MIN}px, min(var(${BLAME_VAR}), 100cqw - ${CODE_MIN}px))`;

/** Attributes for the element that holds the blame rows; every cell reads its width from it. */
export function blameRootProps(width: number | null) {
  return {
    "data-blame-root": "",
    "data-blame-narrow": width !== null && width < NARROW ? "" : undefined,
    style: { [BLAME_VAR]: width === null ? BLAME_DEFAULT : `${width}px` } as CSSProperties,
  };
}

/**
 * Upper bounds in days of the age bar's shades, as in GitLens: changes within 90 days are hot
 * (orange), older ones cold (blue), and each side fades with age. The colors live in index.css.
 */
const AGE_DAYS = [1, 7, 30, 90, 180, 365, 730];
function ageLevel(seconds: number, now: number) {
  const days = (now - seconds) / 86_400;
  const level = AGE_DAYS.findIndex((limit) => days < limit);
  return level < 0 ? AGE_DAYS.length : level;
}

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ["year", 31_536_000], ["month", 2_592_000], ["week", 604_800], ["day", 86_400], ["hour", 3_600], ["minute", 60],
];
const formats = new Map<string, Intl.RelativeTimeFormat>();
function ago(seconds: number, style: Intl.RelativeTimeFormatStyle) {
  const lang = document.documentElement.lang;
  const key = `${lang}\n${style}`;
  let format = formats.get(key);
  if (!format) {
    format = new Intl.RelativeTimeFormat(lang || undefined, { numeric: "auto", style });
    formats.set(key, format);
  }
  const diff = seconds - Date.now() / 1000;
  for (const [unit, size] of UNITS) if (Math.abs(diff) >= size) return format.format(Math.round(diff / size), unit);
  return format.format(Math.round(diff), "second");
}

/** A steady color per author, from the email so renamed authors keep theirs. */
function authorColor(commit: GitCommitSummary) {
  const text = commit.authorEmail || commit.authorName;
  let hash = 0;
  for (let index = 0; index < text.length; index += 1) hash = (hash * 31 + text.charCodeAt(index)) | 0;
  return `oklch(0.6 0.12 ${Math.abs(hash) % 360})`;
}

function AuthorDot({ commit, className }: { commit: GitCommitSummary; className: string }) {
  return (
    <span aria-hidden style={{ backgroundColor: authorColor(commit) }}
      className={cn("flex shrink-0 items-center justify-center rounded-full font-sans font-semibold text-white", className)}>
      {(commit.authorName.trim()[0] ?? "?").toUpperCase()}
    </span>
  );
}

type BlameState = {
  key: string; snapshot: string | null; blocks: Map<number, (GitBlameRange | undefined)[]>;
  commits: Map<string, GitCommitSummary>; lineCount: number | null; error: string | null;
  /** The core blamed another version of the file than the text on screen. */
  stale: boolean;
};

const emptyBlame = (key: string): BlameState => ({ key, snapshot: null, blocks: new Map(), commits: new Map(), lineCount: null, error: null, stale: false });

/**
 * Blame for the lines on screen of a work tree file. Blocks are cached under the snapshot the core
 * returns (HEAD plus the file's bytes); a new snapshot drops the old blocks, and replies for another
 * file or an earlier reload are ignored. `fileSnapshot` names the text on screen: a reply for other
 * bytes is not shown and stops further requests until the text is reloaded, so attributions never
 * land on lines they were not computed for.
 */
export function useBlame({ cwd, path, revision, fileSnapshot, enabled }: {
  cwd: string; path: string; revision: number; fileSnapshot: string | null; enabled: boolean;
}) {
  const key = JSON.stringify([cwd, path, revision, fileSnapshot, enabled]);
  const [stored, setState] = useState(() => emptyBlame(key));
  const state = stored.key === key ? stored : emptyBlame(key);
  const [range, setRangeState] = useState<[number, number]>([0, BLOCK]);
  const current = useRef(key);
  current.current = key;
  const center = useRef(0);
  center.current = Math.floor((range[0] + range[1]) / 2 / BLOCK);
  const inflight = useRef(new Set<string>());

  const fetchBlocks = useCallback((firstBlock: number, lastBlock: number) => {
    const tags: string[] = [];
    for (let block = firstBlock; block <= lastBlock; block += 1) tags.push(`${key}\n${block}`);
    for (const tag of tags) inflight.current.add(tag);
    client()
      .request("workspace.gitBlame", { cwd, path, startLine: firstBlock * BLOCK + 1, endLine: (lastBlock + 1) * BLOCK })
      .then((result) => setState((previous) => {
        if (current.current !== key) return previous;
        const base = previous.key === key ? previous : emptyBlame(key);
        if (fileSnapshot !== null && result.fileSnapshot !== undefined && result.fileSnapshot !== fileSnapshot) {
          return { ...base, stale: true };
        }
        // Dropping the commit summaries also drops the blocks that point at them, so those load again.
        const same = (base.snapshot === null || base.snapshot === result.snapshot) && base.commits.size < 4096;
        const blocks = same ? new Map(base.blocks) : new Map<number, (GitBlameRange | undefined)[]>();
        for (let block = firstBlock; block <= lastBlock; block += 1) blocks.set(block, new Array(BLOCK));
        for (const range of result.ranges) {
          for (let line = range.startLine - 1; line < range.startLine - 1 + range.lineCount; line += 1) {
            const block = blocks.get(Math.floor(line / BLOCK));
            if (block) block[line % BLOCK] = range;
          }
        }
        evictFarthest(blocks, center.current, KEEP_BLOCKS);
        const commits = same ? new Map(base.commits) : new Map<string, GitCommitSummary>();
        for (const commit of result.commits) commits.set(commit.id, commit);
        return { key, snapshot: result.snapshot, blocks, commits, lineCount: result.lineCount, error: null, stale: false };
      }))
      .catch((error: unknown) => setState((previous) => {
        if (current.current !== key) return previous;
        return { ...(previous.key === key ? previous : emptyBlame(key)), error: errorMessage(error) };
      }))
      .finally(() => { for (const tag of tags) inflight.current.delete(tag); });
  }, [cwd, path, key, fileSnapshot]);

  useEffect(() => {
    if (!enabled || state.error || state.stale) return;
    const [first, end] = range;
    const lastLine = state.lineCount === null ? end : Math.min(end, state.lineCount);
    let run: number | null = null;
    const lastBlock = Math.floor(Math.max(first, lastLine - 1) / BLOCK);
    for (let block = Math.floor(first / BLOCK); block <= lastBlock + 1; block += 1) {
      const missing = block <= lastBlock && !state.blocks.has(block) && !inflight.current.has(`${key}\n${block}`);
      if (missing && run === null) run = block;
      const full = run !== null && block - run >= MAX_BLOCKS_PER_REQUEST;
      if (run !== null && (!missing || full)) {
        fetchBlocks(run, block - 1);
        run = missing ? block : null;
      }
    }
  }, [enabled, range, state, key, fetchBlocks]);

  const setRange = useCallback((first: number, end: number) => {
    setRangeState((previous) => previous[0] === first && previous[1] === end ? previous : [first, end]);
  }, []);
  const retry = useCallback(() => setState((previous) => previous.key === key ? { ...previous, error: null } : previous), [key]);
  const line = (index: number) => state.blocks.get(Math.floor(index / BLOCK))?.[index % BLOCK];
  return { state, setRange, retry, line };
}

export type Blame = ReturnType<typeof useBlame>;

/** Drags the blame column's edge; the width changes live through a CSS variable and is saved on release. */
function startResize(event: React.PointerEvent<HTMLSpanElement>) {
  if (event.button !== 0) return;
  const root = event.currentTarget.closest<HTMLElement>("[data-blame-root]");
  const cell = event.currentTarget.parentElement;
  if (!root || !cell) return;
  event.preventDefault();
  event.stopPropagation();
  const { pointerId, clientX: x } = event;
  const start = cell.getBoundingClientRect().width;
  const max = Math.max(BLAME_MIN, Math.min(BLAME_MAX, root.clientWidth - CODE_MIN));
  let width = start;
  let moved = false;
  const before = root.style.getPropertyValue(BLAME_VAR);
  const narrowBefore = root.hasAttribute("data-blame-narrow");
  const previousCursor = document.body.style.cursor;
  document.body.style.cursor = "col-resize";
  root.dataset.blameResizing = "";
  const move = (next: PointerEvent) => {
    if (next.pointerId !== pointerId) return;
    const value = Math.round(Math.max(BLAME_MIN, Math.min(max, start + next.clientX - x)));
    if (value === width) return;
    moved = true;
    width = value;
    root.style.setProperty(BLAME_VAR, `${width}px`);
    root.toggleAttribute("data-blame-narrow", width < NARROW);
  };
  const end = (next: PointerEvent) => {
    if (next.pointerId !== pointerId) return;
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", end);
    window.removeEventListener("pointercancel", end);
    document.body.style.cursor = previousCursor;
    delete root.dataset.blameResizing;
    if (!moved) return;
    if (next.type === "pointerup") {
      setBlameWidth(width);
    } else {
      root.style.setProperty(BLAME_VAR, before);
      root.toggleAttribute("data-blame-narrow", narrowBefore);
    }
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", end);
  window.addEventListener("pointercancel", end);
}

/** A long subject wraps onto at most this many lines (about 100 characters at the default width). */
const SUBJECT_LINES = 3;
const SUBJECT_CLAMP = ["line-clamp-1", "line-clamp-2", "line-clamp-3"];

/**
 * Rows a run's label may use, counted from its first row by commit rather than by range: the core
 * splits one run into several ranges at request blocks and where source lines are not contiguous.
 */
function labelRows(blame: Blame, index: number, commit: string) {
  let rows = 1;
  while (rows <= SUBJECT_LINES && blame.line(index + rows)?.commit === commit) rows += 1;
  return rows;
}

/**
 * What the first row of a run says about its commit. It hangs over the run's empty rows below,
 * never past its `lines`: the subject wraps onto the free lines, and the author follows it.
 */
function RunLabel({ commit, lines }: { commit: GitCommitSummary; lines: number }) {
  const subjectLines = Math.min(SUBJECT_LINES, Math.max(1, lines - 1));
  return (
    <span style={{ maxHeight: lines * ROW_HEIGHT }}
      className="absolute inset-x-0 top-0 grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-x-1.5 overflow-hidden px-2">
      <AuthorDot commit={commit} className="mt-[3px] size-3.5 text-[0.5625rem]" />
      <span data-blame-subject className={cn("col-start-2 whitespace-normal break-words text-foreground/85", SUBJECT_CLAMP[subjectLines - 1])}>
        {commit.subject}
      </span>
      <span className="col-start-3 row-start-1 tabular-nums">{ago(commit.authorTime, "narrow")}</span>
      {lines > 1 ? <span className="col-span-2 col-start-2 truncate">{commit.authorName}</span> : null}
    </span>
  );
}

/**
 * The blame column of one source row. The first row of each run labels the commit; every row
 * carries an age bar on its edge, and the edge drags to resize the column.
 */
export function BlameCell({ blame, index, onOpen }: { blame: Blame; index: number; onOpen: (id: string) => void }) {
  const t = useT();
  const range = blame.line(index);
  const previous = index > 0 ? blame.line(index - 1) : undefined;
  const first = !!range && (!previous || previous.commit !== range.commit);
  const lane = "flex min-w-0 flex-1 items-start gap-1.5 overflow-hidden whitespace-nowrap border-e-[3px] px-2 text-start font-sans";
  let content;
  if (!range) {
    content = <span aria-hidden className={cn(lane, "border-e-transparent")} />;
  } else if (!range.commit) {
    content = (
      <span data-blame-uncommitted title={t("git.uncommitted")} className={cn(lane, "border-e-warning/70 italic text-warning-foreground/80")}>
        {first ? <span className="truncate">{t("git.uncommitted")}</span> : null}
      </span>
    );
  } else {
    const commit = blame.state.commits.get(range.commit);
    const id = range.commit;
    content = (
      <button type="button" data-blame-commit={id} data-blame-index={index} onClick={() => onOpen(id)}
        data-blame-age={commit ? ageLevel(commit.authorTime, Date.now() / 1000) : undefined}
        aria-label={commit ? `${commit.subject} · ${commit.authorName} · ${ago(commit.authorTime, "long")}` : id}
        className={cn(lane, "cursor-pointer border-e-transparent text-muted-foreground focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring",
          first && commit && "relative overflow-visible")}>
        {first && commit ? <RunLabel commit={commit} lines={labelRows(blame, index, id)} />
          : first ? <span className="truncate font-mono">{id.slice(0, 8)}</span> : null}
      </button>
    );
  }
  return (
    <span style={{ width: CELL_WIDTH }}
      className={cn("relative flex shrink-0 select-none self-stretch", first && index > 0 && "border-t border-border/60")}>
      {content}
      <span aria-hidden data-blame-handle onPointerDown={startResize} onDoubleClick={() => setBlameWidth(null)}
        className="absolute inset-y-0 -end-1 z-[1] w-2 cursor-col-resize touch-none" />
    </span>
  );
}

type Card = { commit: string; index: number; rect: DOMRect };

/**
 * Hover behaviour of a blame column: the rows of the hovered commit light up together, and after a
 * pause a card shows the commit. It listens on `root` and marks only the rows of that commit, so
 * hovering neither re-renders the rows nor restyles the rest of the page.
 */
export function BlameHover({ blame, root }: { blame: Blame; root: RefObject<HTMLElement | null> }) {
  const [card, setCard] = useState<Card | null>(null);
  /** Marks again the rows of the hovered commit, for rows whose blame arrived or changed meanwhile. */
  const relight = useRef<() => void>(() => {});

  useEffect(() => { relight.current(); }, [blame.state]);

  useEffect(() => {
    const element = root.current;
    if (!element) return;
    let timer: number | undefined;
    let current: HTMLElement | null = null;
    let lit: Element[] = [];
    relight.current = () => light(current?.isConnected ? current.dataset.blameCommit ?? null : null);
    const light = (commit: string | null) => {
      for (const row of lit) row.removeAttribute("data-blame-lit");
      lit = [];
      if (commit === null) return;
      for (const cell of element.querySelectorAll(`[data-blame-commit="${CSS.escape(commit)}"]`)) {
        const row = cell.closest("[data-review-row]");
        if (!row) continue;
        row.setAttribute("data-blame-lit", "");
        lit.push(row);
      }
    };
    const hideCard = () => { window.clearTimeout(timer); setCard(null); };
    const clear = () => { hideCard(); current = null; light(null); };
    const over = (event: PointerEvent) => {
      if (event.pointerType === "touch" || element.dataset.blameResizing !== undefined) return;
      const cell = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-blame-commit]") : null;
      if (cell === current) return;
      hideCard();
      const commit = cell?.dataset.blameCommit ?? null;
      if (commit !== (current?.dataset.blameCommit ?? null)) light(commit);
      current = cell;
      if (!cell) return;
      timer = window.setTimeout(() => {
        if (current !== cell || !cell.isConnected || !commit) return;
        setCard({ commit, index: Number(cell.dataset.blameIndex), rect: cell.getBoundingClientRect() });
      }, HOVER_DELAY);
    };
    element.addEventListener("pointerover", over);
    element.addEventListener("pointerleave", clear);
    element.addEventListener("pointerdown", hideCard);
    element.addEventListener("scroll", clear, true);
    return () => {
      window.clearTimeout(timer);
      relight.current = () => {};
      light(null);
      element.removeEventListener("pointerover", over);
      element.removeEventListener("pointerleave", clear);
      element.removeEventListener("pointerdown", hideCard);
      element.removeEventListener("scroll", clear, true);
    };
  }, [root]);

  return card ? createPortal(<BlameCard blame={blame} card={card} />, document.body) : null;
}

function BlameCard({ blame, card }: { blame: Blame; card: Card }) {
  const t = useT();
  const commit = blame.state.commits.get(card.commit);
  if (!commit) return null;
  const sourcePath = blame.line(card.index)?.sourcePath;
  const { rect } = card;
  const left = Math.max(8, Math.min(rect.right + 8, window.innerWidth - CARD_WIDTH - 8));
  const below = rect.top < window.innerHeight * 0.6;
  const style: CSSProperties = { left, width: CARD_WIDTH, ...(below ? { top: rect.top } : { bottom: window.innerHeight - rect.bottom }) };
  return (
    <div role="tooltip" style={style}
      className="pointer-events-none fixed z-[70] flex flex-col gap-2 rounded-lg border bg-popover p-3 text-popover-foreground text-xs leading-snug shadow-lg not-dark:bg-clip-padding">
      <div className="flex items-center gap-2">
        <AuthorDot commit={commit} className="size-7 text-xs" />
        <div className="min-w-0 flex-1">
          <div className="truncate font-medium">{commit.authorName}</div>
          <div className="truncate text-muted-foreground">{commit.authorEmail}</div>
        </div>
      </div>
      <div className="line-clamp-4 whitespace-pre-wrap break-words text-[0.8125rem] text-foreground">{commit.subject}</div>
      <div className="flex flex-wrap items-center gap-x-1.5 text-muted-foreground tabular-nums">
        <span className="rounded bg-muted px-1 font-mono text-foreground/80">{commit.id.slice(0, 8)}</span>
        <span>{ago(commit.authorTime, "long")}</span>
        <span aria-hidden>·</span>
        <span>{new Date(commit.authorTime * 1000).toLocaleString(document.documentElement.lang || undefined)}</span>
      </div>
      {sourcePath ? <div className="truncate text-muted-foreground">{t("git.pathAtCommit", { path: sourcePath })}</div> : null}
    </div>
  );
}
