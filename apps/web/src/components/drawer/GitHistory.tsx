import { ArrowLeftIcon, CopyIcon, HistoryIcon, RefreshCwIcon } from "~/components/icons";
import { type KeyboardEvent, type RefObject, type UIEvent, memo, startTransition, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import type { GitCommitResult, GitCommitSummary, GitFileChange, GitGraphRow, GitLogScope, GitRefLabel } from "~/api/types";
import type { GitGraphLine } from "~/api/bindings/GitGraphLine";
import { type Translate, useT } from "~/i18n";
import { relativeTime } from "~/lib/format";
import { cn, copyText } from "~/lib/utils";
import { errorMessage, toast } from "~/state/toast";
import { Button } from "../ui/button";
import { Spinner } from "../ui/primitives";
import { Counts } from "./ChangedFilesTree";

const PAGE = 100;
/** Pages kept in memory; the ones farthest from the viewport go first. */
const KEEP_PAGES = 30;
const ROW_HEIGHT = 28;
const OVERSCAN = 12;
const LANE_WIDTH = 12;
/** Graph lanes shown side by side; a wider graph scrolls sideways under them. */
const MAX_LANES = 14;
const MIN_LANES = 4;
const GRAPH_COLORS = ["#3b82f6", "#f59e0b", "#10b981", "#ec4899", "#8b5cf6", "#06b6d4", "#ef4444", "#84cc16"];
/** Fades the graph's cut edges when more lanes lie beyond them. */
const FADE = 10;
/** Sideways scrolling reports the lanes in view in steps of this many lanes. */
const LANE_STEP = 8;

/** `lanes` are the graph lanes the page's lines were drawn for. */
type Page = { commits: GitCommitSummary[]; graph: GitGraphRow[]; full: boolean; stamp: number; lanes: LaneWindow };
/** Graph lanes; a `count` of 0 asks for no graph lines. */
export type LaneWindow = { start: number; count: number };
/** The core draws at most this many lanes per request. */
const LANE_REQUEST = 64;

/**
 * Lanes to ask for: the most the core draws, centred on the shown ones and kept inside the graph.
 * A graph up to 64 lanes wide comes whole in one request; a wider one is fetched again only after
 * scrolling out of that range. The result always covers `shown` when `shown` lies within `widest`.
 */
function laneRequest(shown: LaneWindow, widest: number): LaneWindow {
  const center = shown.start + Math.floor(shown.count / 2);
  return { start: Math.max(0, Math.min(center - LANE_REQUEST / 2, widest - LANE_REQUEST)), count: LANE_REQUEST };
}

const covers = (drawn: LaneWindow, shown: LaneWindow) =>
  !shown.count || (drawn.start <= shown.start && shown.start + shown.count <= drawn.start + drawn.count);
type LogState = {
  key: string; snapshot: string | null; pages: Map<number, Page>; loaded: number;
  complete: boolean; truncated: boolean; started: boolean; error: string | null; stamp: number;
};

const emptyLog = (key: string): LogState => ({
  key, snapshot: null, pages: new Map(), loaded: 0, complete: false, truncated: false, started: false, error: null, stamp: 0,
});

/** Drops the pages farthest from `center` until at most `keep` remain. */
export function evictFarthest<T>(pages: Map<number, T>, center: number, keep: number) {
  if (pages.size <= keep) return;
  const far = [...pages.keys()].sort((a, b) => Math.abs(b - center) - Math.abs(a - center));
  for (const page of far.slice(0, pages.size - keep)) pages.delete(page);
}

/**
 * Pages of repository or file history, fetched only for the rows on screen. Rows from an older
 * snapshot, folder, file or scope are dropped; replies to requests made for those are ignored.
 */
export function useGitLog({ cwd, path, scope, revision, graph = false }: {
  cwd: string; path?: string; scope?: GitLogScope; revision: number;
  /** Rows come with graph lines; nothing is fetched until the list reports the lanes it shows. */
  graph?: boolean;
}) {
  const key = JSON.stringify([cwd, path ?? null, scope ?? null, revision]);
  const [stored, setState] = useState(() => emptyLog(key));
  const state = stored.key === key ? stored : emptyLog(key);
  const [range, setRangeState] = useState<[number, number]>([0, PAGE]);
  const current = useRef(key);
  current.current = key;
  const center = useRef(0);
  center.current = Math.floor((range[0] + range[1]) / 2 / PAGE);
  const inflight = useRef(new Set<string>());
  const [lanes, setLaneState] = useState<LaneWindow>({ start: 0, count: 0 });

  const fetchPage = useCallback((index: number, stamp: number, wanted: LaneWindow) => {
    const tag = `${key}\n${index}\n${stamp}\n${wanted.start}\n${wanted.count}`;
    if (inflight.current.has(tag)) return;
    inflight.current.add(tag);
    const graphLanes = wanted.count ? { laneStart: wanted.start, laneCount: wanted.count } : {};
    client()
      .request("workspace.gitLog", { cwd, path, scope, start: index * PAGE, count: PAGE, ...graphLanes })
      .then((result) => setState((previous) => {
        if (current.current !== key) return previous;
        const base = previous.key === key ? previous : emptyLog(key);
        const pages = base.snapshot === null || base.snapshot === result.snapshot ? new Map(base.pages) : new Map<number, Page>();
        pages.set(index, {
          commits: result.commits, graph: result.graph, full: result.commits.length >= PAGE || result.complete, stamp, lanes: wanted,
        });
        evictFarthest(pages, center.current, KEEP_PAGES);
        return {
          ...base, snapshot: result.snapshot, pages, loaded: result.loaded, complete: result.complete,
          truncated: result.truncated, started: true, error: null,
        };
      }))
      .catch((error: unknown) => setState((previous) => {
        if (current.current !== key) return previous;
        const base = previous.key === key ? previous : emptyLog(key);
        return { ...base, started: true, error: errorMessage(error) };
      }))
      .finally(() => inflight.current.delete(tag));
  }, [cwd, path, scope, key]);

  /** The widest graph row loaded, which sets how far the graph scrolls sideways. */
  const widest = useMemo(() => {
    let width = 1;
    for (const page of state.pages.values()) for (const graphRow of page.graph) width = Math.max(width, graphRow.width);
    return width;
  }, [state.pages]);

  useEffect(() => {
    if (state.error || (graph && !lanes.count)) return;
    const [first, end] = range;
    const wanted = new Set<number>();
    const last = Math.max(first + 1, state.complete ? Math.min(end, state.loaded) : end);
    for (let page = Math.floor(first / PAGE); page * PAGE < last; page += 1) wanted.add(page);
    if (!state.complete && end + PAGE / 2 >= state.loaded) wanted.add(Math.floor(state.loaded / PAGE));
    // Lanes past the widest row hold no lines, so they never call for another request.
    const shown = { start: lanes.start, count: Math.max(0, Math.min(lanes.start + lanes.count, widest) - lanes.start) };
    for (const page of wanted) {
      const have = state.pages.get(page);
      if (have?.full && have.stamp === state.stamp && (!graph || covers(have.lanes, shown))) continue;
      if (state.started && state.complete && page * PAGE >= state.loaded) continue;
      fetchPage(page, state.stamp, graph ? laneRequest(shown, widest) : lanes);
    }
  }, [range, state, lanes, graph, widest, fetchPage]);

  const setLanes = useCallback((start: number, count: number) => {
    setLaneState((previous) => previous.start === start && previous.count === count ? previous : { start, count });
  }, []);

  const setRange = useCallback((first: number, end: number) => {
    setRangeState((previous) => previous[0] === first && previous[1] === end ? previous : [first, end]);
  }, []);
  const retry = useCallback(() => setState((previous) => previous.key === key ? { ...previous, error: null } : previous), [key]);
  /** Asks again for the rows on screen, keeping them until the reply arrives. */
  const revalidate = useCallback(() => setState((previous) => previous.key === key ? { ...previous, stamp: previous.stamp + 1 } : previous), [key]);
  const { pages } = state;
  // Lines stay drawn for the lanes they were fetched for while lanes further out are fetched.
  const row = useCallback((index: number) => {
    const page = pages.get(Math.floor(index / PAGE));
    const offset = index % PAGE;
    const commit = page?.commits[offset];
    return commit ? { commit, graph: page.graph[offset] } : undefined;
  }, [pages]);
  const count = state.complete ? state.loaded : state.loaded + 1;
  return { key, state, count, row, setRange, retry, revalidate, lanes, setLanes, widest };
}

export type GitLog = ReturnType<typeof useGitLog>;

const laneX = (lane: number) => lane * LANE_WIDTH + LANE_WIDTH / 2 + 2;

/** One line of a row whose top edge is at `top`. */
function graphPath(line: GitGraphLine, top: number) {
  const from = laneX(line.from);
  const to = laneX(line.to);
  const half = ROW_HEIGHT / 2;
  const middle = top + half;
  const bottom = top + ROW_HEIGHT;
  if (line.part === "through") return `M${from} ${top}V${bottom}`;
  if (line.part === "top") {
    return from === to ? `M${from} ${top}V${middle}` : `M${from} ${top}C${from} ${top + half * 0.7} ${to} ${top + half * 0.3} ${to} ${middle}`;
  }
  return from === to
    ? `M${from} ${middle}V${bottom}`
    : `M${from} ${middle}C${from} ${top + half * 1.7} ${to} ${top + half * 1.3} ${to} ${bottom}`;
}


/** Edge fades for a graph cut on the left, the right or both. */
function graphFade(left: boolean, right: boolean) {
  if (!left && !right) return undefined;
  const start = left ? `transparent, #000 ${FADE}px` : "#000";
  const end = right ? `#000 calc(100% - ${FADE}px), transparent` : "#000";
  return `linear-gradient(to right, ${start}, ${end})`;
}

/** The graph of the rows on screen: one path per colour for the lines, and the nodes. */
type GraphShapes = { lines: [number, string][]; nodes: { index: number; lane: number; shade: number; merge: boolean }[] };

/**
 * The graph of the rows on screen as one layer over the list's first column. Sideways scrolling
 * moves the whole layer with a transform the list sets on `layer`, so it repaints nothing else and
 * renders no rows. Rows are drawn from `first`; lanes keep their place, lane 0 at the left.
 */
const GraphLayer = memo(function GraphLayer({ shapes, first, rows, width, total, fade, layer }: {
  shapes: GraphShapes; first: number; rows: number; width: number; total: number; fade: string | undefined;
  layer: RefObject<SVGSVGElement | null>;
}) {
  const height = rows * ROW_HEIGHT;
  return (
    <div aria-hidden data-git-graph className="pointer-events-none absolute left-0 overflow-hidden"
      style={{ top: first * ROW_HEIGHT, height, width, maskImage: fade }}>
      <svg ref={layer} width={total * LANE_WIDTH + 4} height={height} className="absolute top-0 left-0 will-change-transform">
        {shapes.lines.map(([shade, d]) => (
          <path key={shade} d={d} stroke={GRAPH_COLORS[shade]} strokeWidth={1.6} fill="none" strokeLinecap="round" />
        ))}
        {shapes.nodes.map((node) => (
          <circle key={node.index} data-git-node={node.index} data-git-lane={node.lane}
            cx={laneX(node.lane)} cy={(node.index - first) * ROW_HEIGHT + ROW_HEIGHT / 2} r={node.merge ? 3 : 3.5}
            fill={node.merge ? "var(--background)" : GRAPH_COLORS[node.shade]} stroke={GRAPH_COLORS[node.shade]} strokeWidth={1.6} />
        ))}
      </svg>
    </div>
  );
});

/** Arrows at the graph column's edges for nodes scrolled out of view, so every commit keeps a mark. */
function GraphArrows({ shapes, first, rows, width, shown, fit }: {
  shapes: GraphShapes; first: number; rows: number; width: number; shown: number; fit: number;
}) {
  const arrows = new Map<number, string>();
  let count = 0;
  for (const node of shapes.nodes) {
    const middle = (node.index - first) * ROW_HEIGHT + ROW_HEIGHT / 2;
    let d = "";
    if (node.lane < shown) d = `M7 ${middle - 4}L3 ${middle}L7 ${middle + 4}`;
    else if (node.lane >= shown + fit) d = `M${width - 7} ${middle - 4}L${width - 3} ${middle}L${width - 7} ${middle + 4}`;
    if (!d) continue;
    count += 1;
    arrows.set(node.shade, (arrows.get(node.shade) ?? "") + d);
  }
  if (!count) return null;
  return (
    <svg aria-hidden data-git-arrows={count} width={width} height={rows * ROW_HEIGHT} className="pointer-events-none absolute left-0"
      style={{ top: first * ROW_HEIGHT }}>
      {[...arrows].map(([shade, d]) => (
        <path key={shade} d={d} stroke={GRAPH_COLORS[shade]} strokeWidth={2} fill="none" strokeLinecap="round" strokeLinejoin="round" />
      ))}
    </svg>
  );
}

const REF_STYLE: Record<GitRefLabel["kind"], string> = {
  head: "border-info/40 bg-info/10 text-info-foreground",
  branch: "border-info/40 bg-info/10 text-info-foreground",
  remote: "border-border bg-muted text-muted-foreground",
  tag: "border-warning/40 bg-warning-surface text-warning-foreground",
};

/** Ref badges; with `compact`, narrow lists show the first ref and how many more there are. */
export function RefLabels({ refs, className, compact }: { refs: GitRefLabel[]; className?: string; compact?: boolean }) {
  if (!refs.length) return null;
  return (
    <span className={cn("flex min-w-0 items-center gap-1", className)} title={refs.map((ref) => ref.name).join("\n")}>
      {refs.map((ref, index) => (
        <span key={`${ref.kind}:${ref.name}`}
          className={cn(
            "min-w-0 max-w-40 truncate rounded border px-1 font-mono text-2xs leading-4",
            REF_STYLE[ref.kind], ref.current && "font-semibold ring-1 ring-info/60",
            compact && index > 0 && "@max-[36rem]:hidden",
          )}>
          {ref.name}
        </span>
      ))}
      {compact && refs.length > 1 ? (
        <span className="shrink-0 rounded border px-1 text-2xs leading-4 text-muted-foreground @min-[36rem]:hidden">+{refs.length - 1}</span>
      ) : null}
    </span>
  );
}

/** An earlier path, shortened in the middle so a renamed directory near the top and the file name both stay visible. */
function PathLabel({ path }: { path: string }) {
  const slash = path.lastIndexOf("/");
  return (
    <span className="flex max-w-[40%] shrink-0 font-mono text-2xs text-info-foreground">
      {slash > 0 ? <span className="min-w-0 truncate">{path.slice(0, slash)}</span> : null}
      <span className="shrink-0">{path.slice(Math.max(slash, 0))}</span>
    </span>
  );
}

function commitTitle(commit: GitCommitSummary, t: Translate) {
  const lines = [commit.subject, `${commit.authorName} <${commit.authorEmail}>`, new Date(commit.authorTime * 1000).toLocaleString(), commit.id];
  if (commit.path) lines.push(t("git.pathAtCommit", { path: commit.path }));
  return lines.join("\n");
}

type CommitRowProps = {
  index: number; commit: GitCommitSummary; lane: number | undefined;
  /** Width of the graph column, which the graph layer draws over, or null for a list without a graph. */
  graphWidth: number | null;
  active: boolean; now: number; onPick: (id: string, lane: number | undefined) => void;
};

/** One commit of the list. Rows only render again when what they show changes. */
const CommitRow = memo(function CommitRow({ index, commit, lane, graphWidth, active, now, onPick }: CommitRowProps) {
  const t = useT();
  return (
    <div role="listitem" style={{ height: ROW_HEIGHT }}>
      <button
        type="button"
        data-commit-row={index}
        data-commit-id={commit.id}
        aria-pressed={active}
        title={commitTitle(commit, t)}
        onClick={() => onPick(commit.id, lane)}
        className={cn(
          "flex h-full w-full items-center gap-2 pe-3 text-start text-xs outline-none hover:bg-accent focus-visible:bg-accent",
          graphWidth === null && "ps-3",
          active && "bg-info/15 hover:bg-info/20",
        )}
      >
        {graphWidth !== null ? <span aria-hidden className="shrink-0 self-stretch" style={{ width: graphWidth }} /> : null}
        <span className="flex min-w-0 flex-1 items-center gap-1.5">
          <RefLabels refs={commit.refs} className="max-w-[45%] shrink-0" compact />
          <span className="truncate">{commit.subject}</span>
          {commit.path ? <PathLabel path={commit.path} /> : null}
        </span>
        <span className="w-24 shrink-0 truncate text-muted-foreground @max-[30rem]:hidden">{commit.authorName}</span>
        <span className="w-16 shrink-0 truncate whitespace-nowrap text-end tabular-nums text-muted-foreground">{relativeTime(commit.authorTime * 1000, t, now)}</span>
        <span className="w-14 shrink-0 font-mono text-muted-foreground @max-[22rem]:hidden">{commit.id.slice(0, 7)}</span>
      </button>
    </div>
  );
});

/**
 * A windowed list of commits; only the rows on screen are rendered and requested. A graph wider
 * than its column scrolls sideways with a scroll bar under the column, Shift with the wheel, or a
 * sideways swipe; selecting a commit brings its node into view.
 */
export function CommitList({ log, graph, selected, onSelect }: {
  log: GitLog; graph: boolean; selected: string | null; onSelect: (id: string) => void;
}) {
  const t = useT();
  const area = useRef<HTMLDivElement>(null);
  const graphBar = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(600);
  const [width, setWidth] = useState(800);
  /** The first lane in view, rounded; the exact sideways offset is `graphX`. */
  const [laneStart, setLaneStart] = useState(0);
  const graphX = useRef(0);
  const graphLayer = useRef<SVGSVGElement>(null);
  const { state, count, row, setRange, setLanes, widest } = log;
  const first = Math.max(0, Math.floor(top / ROW_HEIGHT) - OVERSCAN);
  const end = Math.min(count, Math.ceil((top + height) / ROW_HEIGHT) + OVERSCAN);

  useLayoutEffect(() => {
    const element = area.current;
    if (!element) return;
    const update = () => {
      setHeight(element.clientHeight);
      setWidth(element.clientWidth);
      setTop(element.scrollTop);
    };
    const observer = new ResizeObserver(update);
    observer.observe(element);
    update();
    return () => observer.disconnect();
  }, []);
  useEffect(() => { setRange(first, end); }, [first, end, setRange]);

  // Lanes that fit beside the commit titles, at most MAX_LANES; a wider graph scrolls sideways.
  const fit = Math.max(MIN_LANES, Math.min(MAX_LANES, Math.floor((width * 0.3) / LANE_WIDTH)));
  const total = graph ? widest : 1;
  const wide = total > fit;
  const shown = wide ? Math.min(laneStart, total - fit) : 0;
  const graphWidth = graph ? Math.min(fit, total) * LANE_WIDTH + 4 : null;
  // The lanes in view, widened to steps of LANE_STEP so most sideways scrolling leaves the fetch
  // window alone, plus one lane either side for the lanes a pixel offset shows in part.
  const reported = Math.floor(Math.max(0, shown - 1) / LANE_STEP) * LANE_STEP;
  useEffect(() => { if (graph) setLanes(reported, fit + 2 + LANE_STEP); }, [graph, reported, fit, setLanes]);
  const moveGraph = (x: number) => {
    graphX.current = x;
    if (graphLayer.current) graphLayer.current.style.transform = `translateX(${-x}px)`;
  };
  // A layer mounted again, after an empty or failed page, starts at the current offset.
  useLayoutEffect(() => { if (graphLayer.current) graphLayer.current.style.transform = `translateX(${-graphX.current}px)`; });
  useEffect(() => {
    if (wide) return;
    moveGraph(0);
    setLaneStart(0);
  }, [wide]);

  const slideGraph = (event: UIEvent<HTMLDivElement>) => {
    const x = event.currentTarget.scrollLeft;
    moveGraph(x);
    // The pixels have moved; edge arrows can follow without holding up the scroll.
    startTransition(() => setLaneStart(Math.round(x / LANE_WIDTH)));
  };
  const shapes = useMemo<GraphShapes | null>(() => {
    if (!graph) return null;
    const lines = new Map<number, string>();
    const nodes: GraphShapes["nodes"] = [];
    for (let index = first; index < end; index += 1) {
      const entry = row(index);
      if (!entry?.graph) continue;
      const rowTop = (index - first) * ROW_HEIGHT;
      for (const line of entry.graph.lines) {
        const shade = line.color % GRAPH_COLORS.length;
        lines.set(shade, (lines.get(shade) ?? "") + graphPath(line, rowTop));
      }
      nodes.push({ index, lane: entry.graph.lane, shade: entry.graph.color % GRAPH_COLORS.length, merge: entry.commit.parents.length > 1 });
    }
    return { lines: [...lines], nodes };
  }, [graph, first, end, row]);
  /** Brings a commit's node into view, centred, when it is outside the graph column. */
  const reveal = (lane: number | undefined) => {
    const bar = graphBar.current;
    if (!bar || lane === undefined || graphWidth === null) return;
    const x = lane * LANE_WIDTH + LANE_WIDTH / 2 + 2 - bar.scrollLeft;
    if (x >= LANE_WIDTH / 2 && x <= graphWidth - LANE_WIDTH / 2) return;
    bar.scrollTo({ left: bar.scrollLeft + x - graphWidth / 2, behavior: "smooth" });
  };
  const latest = useRef({ onSelect, reveal });
  latest.current = { onSelect, reveal };
  const pick = useCallback((id: string, lane: number | undefined) => {
    latest.current.onSelect(id);
    latest.current.reveal(lane);
  }, []);

  function move(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const index = Number((event.target as HTMLElement).closest<HTMLElement>("[data-commit-row]")?.dataset.commitRow ?? -1);
    const next = row(index + (event.key === "ArrowDown" ? 1 : -1));
    if (index < 0 || !next) return;
    event.preventDefault();
    pick(next.commit.id, next.graph?.lane);
    const target = index + (event.key === "ArrowDown" ? 1 : -1);
    const element = area.current;
    if (!element) return;
    if (target * ROW_HEIGHT < element.scrollTop) element.scrollTop = target * ROW_HEIGHT;
    else if ((target + 1) * ROW_HEIGHT > element.scrollTop + element.clientHeight) element.scrollTop = (target + 1) * ROW_HEIGHT - element.clientHeight;
    requestAnimationFrame(() => element.querySelector<HTMLElement>(`[data-commit-row="${target}"]`)?.focus());
  }

  if (state.error && !state.pages.size) {
    return (
      <div className="flex flex-col items-center gap-3 px-6 py-10 text-center">
        <p className="text-sm text-muted-foreground">{t("git.loadFailed")}</p>
        <p className="max-w-full break-words text-xs text-destructive-foreground">{state.error}</p>
        <Button size="xs" variant="outline" onClick={log.retry}><RefreshCwIcon />{t("common.retry")}</Button>
      </div>
    );
  }
  if (state.started && state.complete && state.loaded === 0) {
    return <p className="p-6 text-center text-sm text-muted-foreground">{t("git.noCommits")}</p>;
  }

  // A minute's precision keeps the relative times right without rendering every row on each scroll.
  const now = Math.floor(Date.now() / 60_000) * 60_000;
  const fade = wide ? graphFade(shown > 0, shown + fit < total) : undefined;
  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
    <div ref={area} data-commit-list className="@container min-h-0 flex-1 overflow-auto" onScroll={(event) => setTop(event.currentTarget.scrollTop)} onKeyDown={move}
      onWheel={(event) => {
        const bar = graphBar.current;
        if (!bar) return;
        const across = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : 0;
        const sideways = event.shiftKey ? event.deltaY || event.deltaX : across;
        if (sideways) bar.scrollLeft += sideways;
      }}>
      <div role="list" className="relative" style={{ height: count * ROW_HEIGHT, paddingTop: first * ROW_HEIGHT }}>
        {Array.from({ length: Math.max(0, end - first) }, (_, offset) => {
          const index = first + offset;
          const entry = row(index);
          if (!entry) {
            return (
              <div key={index} role="listitem" style={{ height: ROW_HEIGHT }} className="flex items-center gap-2 px-3 text-xs text-muted-foreground">
                {index >= state.loaded && !state.error ? <><Spinner className="size-3.5" />{t("common.loading")}</> : null}
                {state.error && index >= state.loaded ? (
                  <><span className="truncate text-destructive-foreground">{state.error}</span>
                    <Button size="xs" variant="ghost" onClick={log.retry}>{t("common.retry")}</Button></>
                ) : null}
              </div>
            );
          }
          return (
            <CommitRow key={index} index={index} commit={entry.commit} lane={entry.graph?.lane} graphWidth={graphWidth}
              active={entry.commit.id === selected} now={now} onPick={pick} />
          );
        })}
        {shapes && graphWidth !== null ? (
          <>
            <GraphLayer shapes={shapes} first={first} rows={end - first} width={graphWidth} total={total} fade={fade} layer={graphLayer} />
            {wide ? <GraphArrows shapes={shapes} first={first} rows={end - first} width={graphWidth} shown={shown} fit={fit} /> : null}
          </>
        ) : null}
      </div>
    </div>
    {wide && graphWidth !== null ? (
      <div ref={graphBar} data-git-lanes onScroll={slideGraph}
        title={t("git.lanes", { from: shown + 1, to: shown + fit, total })}
        className="absolute bottom-0 left-0 h-1.5 overflow-x-auto overflow-y-hidden" style={{ width: graphWidth }}>
        <div style={{ width: total * LANE_WIDTH + 4, height: 1 }} />
      </div>
    ) : null}
    </div>
  );
}

/** How much of the history is known so far, for the list's toolbar. */
export function commitCount(log: GitLog, t: Translate) {
  const { state } = log;
  if (!state.started) return "";
  if (state.truncated) return t("git.truncated", { n: state.loaded.toLocaleString() });
  return t(state.complete ? "git.commits" : "git.commitsMore", { n: state.loaded.toLocaleString() });
}

/** Commits that changed one file, following renames; `path` is relative to the repository root. */
export function FileHistory({ cwd, path, revision, selected, onSelect }: {
  cwd: string; path: string; revision: number; selected: string | null; onSelect: (id: string) => void;
}) {
  const t = useT();
  const log = useGitLog({ cwd, path, revision });
  return (
    <>
      <div className="flex shrink-0 items-center gap-2 border-b px-3 py-1.5 text-xs text-muted-foreground">
        <HistoryIcon className="size-3.5 shrink-0" />
        <span className="min-w-0 flex-1 truncate font-mono" title={path}>{path}</span>
        <span className="shrink-0 tabular-nums">{commitCount(log, t)}</span>
      </div>
      <CommitList key={log.key} log={log} graph={false} selected={selected} onSelect={onSelect} />
    </>
  );
}

const STATUS: Record<string, [string, string]> = {
  modified: ["M", "text-warning-foreground"], added: ["A", "text-success-foreground"],
  deleted: ["D", "text-destructive-foreground"], renamed: ["R", "text-info-foreground"],
};

type DetailState = { id: string; result: GitCommitResult | null; error: string | null };

/** One commit, read when it is opened: message, author, parents, refs and changed files. */
export function CommitDetail({ cwd, id, onSelect, onBack, openPath, onOpenFile }: {
  cwd: string; id: string; onSelect?: (id: string) => void; onBack?: () => void;
  /** The file whose changes are shown beside the list. */
  openPath?: string; onOpenFile: (file: GitFileChange) => void;
}) {
  const t = useT();
  const [state, setState] = useState<DetailState>({ id, result: null, error: null });
  const [attempt, setAttempt] = useState(0);
  const shown = state.id === id ? state : { id, result: null, error: null };

  useEffect(() => {
    let cancelled = false;
    client()
      .request("workspace.gitCommit", { cwd, id })
      .then((result) => !cancelled && setState({ id, result, error: null }))
      .catch((error: unknown) => !cancelled && setState({ id, result: null, error: errorMessage(error) }));
    return () => { cancelled = true; };
  }, [cwd, id, attempt]);

  const { result, error } = shown;
  const [subject, ...body] = result?.message.replace(/\s+$/, "").split("\n") ?? [];
  const sameCommitter = result && result.committer.name === result.author.name && result.committer.email === result.author.email;
  const copyId = () => void copyText(id).then((ok) => ok && toast.success(t("common.copied")));

  return (
    <div data-commit-detail={id} className="flex min-h-0 flex-1 flex-col">
      {onBack ? (
        <div className="flex shrink-0 items-center gap-1 border-b px-1.5 py-1">
          <Button size="xs" variant="ghost" onClick={onBack}><ArrowLeftIcon />{t("git.back")}</Button>
        </div>
      ) : null}
      <div className="min-h-0 flex-1 overflow-auto px-3 py-3 text-xs">
        {error !== null ? (
          <div className="flex flex-col items-center gap-3 py-6 text-center">
            <p className="max-w-full break-words text-destructive-foreground">{error}</p>
            <Button size="xs" variant="outline" onClick={() => setAttempt((n) => n + 1)}><RefreshCwIcon />{t("common.retry")}</Button>
          </div>
        ) : !result ? <Spinner className="mx-auto mt-4 text-muted-foreground" /> : (
          <>
            <p className="whitespace-pre-wrap break-words text-sm font-medium">{subject}</p>
            {body.join("\n").trim() ? <p className="mt-2 whitespace-pre-wrap break-words text-muted-foreground">{body.join("\n").replace(/^\n+/, "")}</p> : null}
            <RefLabels refs={result.refs} className="mt-2 flex-wrap" />
            <dl className="mt-3 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
              <dt className="text-muted-foreground">{t("git.author")}</dt>
              <dd className="min-w-0 break-words" title={result.author.email}>{result.author.name} · {new Date(result.author.time * 1000).toLocaleString()}</dd>
              {sameCommitter ? null : (
                <>
                  <dt className="text-muted-foreground">{t("git.committer")}</dt>
                  <dd className="min-w-0 break-words" title={result.committer.email}>{result.committer.name} · {new Date(result.committer.time * 1000).toLocaleString()}</dd>
                </>
              )}
              <dt className="text-muted-foreground">{t("git.commit")}</dt>
              <dd className="flex min-w-0 items-center gap-1 font-mono">
                <span className="truncate" title={id}>{id.slice(0, 12)}</span>
                <button type="button" aria-label={t("git.copyId")} title={t("git.copyId")} onClick={copyId}
                  className="inline-flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground">
                  <CopyIcon className="size-3" />
                </button>
              </dd>
              {result.parents.length ? (
                <>
                  <dt className="text-muted-foreground">{t("git.parents")}</dt>
                  <dd className="flex min-w-0 flex-wrap gap-1 font-mono">
                    {result.parents.map((parent) => onSelect ? (
                      <button key={parent} type="button" title={parent} className="text-info-foreground hover:underline" onClick={() => onSelect(parent)}>{parent.slice(0, 7)}</button>
                    ) : <span key={parent} title={parent}>{parent.slice(0, 7)}</span>)}
                  </dd>
                </>
              ) : null}
            </dl>
            <p className="mt-4 mb-1 font-medium">{t("git.filesChanged", { n: result.files.length.toLocaleString() })}</p>
            <ul className="-mx-1.5 space-y-px" onKeyDown={(event) => {
              const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
              const index = Number((event.target as HTMLElement).closest<HTMLElement>("[data-commit-file]")?.dataset.commitFile ?? -1);
              const next = result.files[index + step];
              if (!step || index < 0 || !next) return;
              event.preventDefault();
              onOpenFile(next);
              event.currentTarget.querySelector<HTMLElement>(`[data-commit-file="${index + step}"]`)?.focus();
            }}>
              {result.files.map((file, index) => {
                const [letter, color] = STATUS[file.status] ?? ["M", "text-muted-foreground"];
                const open = file.path === openPath;
                const slash = file.path.lastIndexOf("/");
                return (
                  <li key={file.path}>
                    <button type="button" data-commit-file={index} aria-current={open || undefined} onClick={() => onOpenFile(file)}
                      title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}
                      className={cn("flex h-6 w-full min-w-0 items-center gap-1.5 rounded px-1.5 text-start hover:bg-accent", open && "bg-accent")}>
                      <span className={cn("w-3 shrink-0 font-mono font-semibold", color)}>{letter}</span>
                      <span className="min-w-0 truncate font-mono">{file.path.slice(slash + 1)}</span>
                      <span className="min-w-0 flex-1 basis-0 truncate text-left text-2xs text-muted-foreground" dir="rtl">
                        <bdi>{file.oldPath ? `${file.oldPath} → ` : ""}{slash > 0 ? file.path.slice(0, slash) : ""}</bdi>
                      </span>
                      <Counts additions={file.additions} deletions={file.deletions} />
                    </button>
                  </li>
                );
              })}
            </ul>
            {result.filesTruncated ? <p className="mt-2 text-muted-foreground">{t("git.filesTruncated")}</p> : null}
          </>
        )}
      </div>
    </div>
  );
}

/** The file's path relative to the repository root, or null when it lies outside `root`. */
export function repoRelativePath(root: string, cwd: string, resolvedPath: string) {
  const clean = (path: string) => path.replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "");
  const absolute = /^(?:[A-Za-z]:\/|\/)/.test(clean(resolvedPath)) ? clean(resolvedPath) : `${clean(cwd)}/${clean(resolvedPath)}`;
  const base = clean(root);
  const windows = /^[A-Za-z]:\//.test(base);
  const inside = windows ? absolute.toLowerCase().startsWith(`${base.toLowerCase()}/`) : absolute.startsWith(`${base}/`);
  if (!inside) return null;
  const relative = absolute.slice(base.length + 1).split("/").filter((part) => part && part !== ".");
  return relative.includes("..") || !relative.length ? null : relative.join("/");
}
