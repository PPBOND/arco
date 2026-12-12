import { ArrowDownIcon, ArrowUpIcon, MinusIcon, PlusIcon } from "~/components/icons";
import { useEffect, useMemo, useState } from "react";
import { client } from "~/api/client";
import type { GitFileChange, GitReviewGap, GitReviewResult, GitReviewRow, ReviewNote } from "~/api/types";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { errorMessage } from "~/state/toast";
import { Button } from "../ui/button";
import { useHighlighter } from "../chat/highlight";
import { Spinner } from "../ui/primitives";
import { overlaps, ReviewCode, ReviewControls, ReviewGutter, ReviewLines, useReview } from "./Review";

type ContextRow = { row: GitReviewRow; group: string; context?: true };
type ContextGap = { gap: GitReviewGap; collapse?: true };
type ExpandedGap = { above: ContextRow[]; below: ContextRow[]; end: boolean };
const NO_CONTEXT: Record<number, ExpandedGap> = {};
const EMPTY_GAP: ExpandedGap = { above: [], below: [], end: false };
const CONTEXT_PAGE = 100;
const CONTEXT_BUDGET = 2_000;
const RECENT_REVIEWS = 3;
const recentReviews = new Map<string, GitReviewResult>();
const rowModels = new WeakMap<GitReviewRow[], { gaps: GitReviewGap[]; rows: (ContextRow | ContextGap)[]; width: string }>();

function isNoteRow(entry: ContextRow | ContextGap, note: ReviewNote) {
  return "row" in entry && (note.side === "old" ? entry.row.oldLine : entry.row.newLine) === note.startLine;
}

function GitReviewContent({ cwd, repoRoot, latest, failure, visible }: {
  cwd: string; repoRoot: string; latest: GitReviewResult; failure?: string; visible: boolean;
}) {
  const t = useT();
  const highlight = useHighlighter();
  const [result, setResult] = useState(latest);
  const [expansion, setExpansion] = useState<{ snapshot: string; gaps: Record<number, ExpandedGap> }>();
  const [location, setLocation] = useState<{ snapshot: string; beforeRow: number; rows: ContextRow[] }>();
  const [loadingContext, setLoadingContext] = useState<number>();
  const [contextError, setContextError] = useState<string>();
  const language = result.path.split(".").at(-1);
  const oldPath = result.oldPath && result.oldPath !== result.path ? result.oldPath : undefined;
  const blocked = failure ?? (latest.snapshot === result.snapshot ? undefined : t("review.staleDraft"));
  const review = useReview({
    cwd, repoRoot, path: result.path, oldPath, snapshot: result.snapshot,
    notes: latest.snapshot === result.snapshot ? latest.notes : result.notes, blocked,
  });
  useEffect(() => {
    if (!review.draft && result !== latest) setResult(latest);
  }, [review.draft, result, latest]);
  const [target, setTarget] = useState<{ note: ReviewNote; request: number }>();
  const expanded = expansion?.snapshot === result.snapshot ? expansion.gaps : NO_CONTEXT;
  const located = location?.snapshot === result.snapshot ? location : undefined;
  const expandedCount = Object.values(expanded).reduce((sum, detail) => sum + detail.above.length + detail.below.length, 0);
  const { rows, width } = useMemo(() => {
    const reusable = expanded === NO_CONTEXT && !located;
    const cached = reusable ? rowModels.get(result.rows) : undefined;
    if (cached?.gaps === result.gaps) return cached;
    const entries: (ContextRow | ContextGap)[] = [];
    const gaps = new Map((result.gaps ?? []).map((gap) => [gap.beforeRow, gap]));
    let group = 0;
    let last = 0;
    const addGap = (index: number) => {
      const gap = gaps.get(index);
      if (!gap) return;
      const detail = expanded[index] ?? EMPTY_GAP;
      const below = detail.below.at(-1)?.row.oldLine ?? 0;
      const above = detail.above[0]?.row.oldLine ?? Infinity;
      const middle = located?.beforeRow === index
        ? located.rows.filter(({ row }) => (row.oldLine ?? 0) > below && (row.oldLine ?? 0) < above)
        : [];
      if (detail.below.length) entries.push({ gap, collapse: true });
      entries.push(...detail.below);
      if (!detail.end && (gap.count === null || detail.below.length + detail.above.length < gap.count)) entries.push({ gap });
      entries.push(...middle);
      if (middle.length) entries.push({ gap, collapse: true });
      entries.push(...detail.above);
      if (detail.above.length) entries.push({ gap, collapse: true });
    };
    result.rows.forEach((row, index) => {
      addGap(index);
      if (row.kind === "hunk") group = index;
      last = Math.max(last, row.oldLine ?? 0, row.newLine ?? 0);
      entries.push({ row, group: String(group) });
    });
    addGap(result.rows.length);
    const tail = entries.at(-1);
    if (tail && "row" in tail) last = Math.max(last, tail.row.oldLine ?? 0, tail.row.newLine ?? 0);
    const model = { gaps: result.gaps, rows: entries, width: `${Math.max(3, String(last).length)}ch` };
    if (reusable) rowModels.set(result.rows, model);
    return model;
  }, [result.rows, result.gaps, expanded, located]);

  const index = useMemo(() => target?.note.snapshot === result.snapshot
    ? rows.findIndex((entry) => isNoteRow(entry, target.note)) : -1, [rows, target, result.snapshot]);
  const jump = useMemo(() => target && index >= 0 ? { index, request: target.request } : undefined, [index, target]);

  async function loadContext(gap: GitReviewGap, offset: number, count: number) {
    setLoadingContext(gap.beforeRow);
    setContextError(undefined);
    try {
      const context = await client().request("workspace.gitReviewContext", {
        cwd, path: result.path, oldPath, snapshot: result.snapshot, oldLine: gap.oldLine + offset, newLine: gap.newLine + offset, count,
      });
      return context.map((row): ContextRow => ({ row, group: `context:${gap.beforeRow}:${offset}`, context: true }));
    } catch (error) {
      setContextError(errorMessage(error));
    } finally {
      setLoadingContext(undefined);
    }
  }

  async function expand(gap: GitReviewGap, direction: "above" | "below") {
    if (loadingContext !== undefined || blocked || review.draft || expandedCount >= CONTEXT_BUDGET) return;
    const detail = expanded[gap.beforeRow] ?? EMPTY_GAP;
    const remaining = (gap.count ?? Infinity) - detail.above.length - detail.below.length;
    const count = Math.min(CONTEXT_PAGE, remaining, CONTEXT_BUDGET - expandedCount);
    if (count <= 0) return;
    const offset = direction === "above" && gap.count !== null
      ? gap.count - detail.above.length - count
      : detail.below.length;
    setTarget(undefined);
    const added = await loadContext(gap, offset, count);
    if (!added) return;
    const next = direction === "above"
      ? { ...detail, above: [...added, ...detail.above] }
      : { ...detail, below: [...detail.below, ...added], end: added.length < count };
    setExpansion({ snapshot: result.snapshot, gaps: { ...expanded, [gap.beforeRow]: next } });
  }

  async function jumpToNote(note: ReviewNote) {
    if (note.snapshot !== result.snapshot || blocked) return;
    const select = () => setTarget((current) => ({ note, request: (current?.request ?? 0) + 1 }));
    if (rows.some((entry) => isNoteRow(entry, note))) {
      select();
      return;
    }
    if (loadingContext !== undefined || review.draft) return;
    const start = (gap: GitReviewGap) => note.side === "old" ? gap.oldLine : gap.newLine;
    const gap = result.gaps?.find((gap) => note.startLine >= start(gap) &&
      (gap.count === null || note.startLine - start(gap) < gap.count));
    if (!gap) {
      setContextError(t("changes.noText"));
      return;
    }
    const count = Math.min(CONTEXT_PAGE, gap.count ?? CONTEXT_PAGE);
    const offset = Math.max(0, Math.min(note.startLine - start(gap) - Math.floor(count / 2), (gap.count ?? Infinity) - count));
    const context = await loadContext(gap, offset, count);
    if (!context) return;
    if (!context.some((entry) => isNoteRow(entry, note))) {
      setContextError(t("changes.noText"));
      return;
    }
    setLocation({ snapshot: result.snapshot, beforeRow: gap.beforeRow, rows: context });
    select();
  }
  const hasRows = !result.binary && result.rows.length > 0;

  return (
    <>
      {oldPath ? <p className="break-all border-b px-3 py-1.5 font-mono text-xs text-muted-foreground">{oldPath} → {result.path}</p> : null}
      {blocked ? <p role={review.draft ? undefined : "status"} className="border-b px-3 py-2 text-xs text-warning-foreground">{blocked}</p> : null}
      {contextError ? <p role="alert" className="border-b px-3 py-2 text-xs text-warning-foreground">{contextError}</p> : null}
      <ReviewControls review={review} visible={visible} onJump={(note) => void jumpToNote(note)} />
      {!hasRows ? (
        <p className="px-3 py-2 text-xs text-muted-foreground">{t(result.binary ? "changes.binary" : "changes.noText")}</p>
      ) : (
        <ReviewLines
          count={rows.length}
          area={review.area}
          jump={jump}
          className="flex-1"
          renderRow={(index, fixed) => {
            const entry = rows[index]!;
            if ("gap" in entry) {
              const { gap } = entry;
              const disabled = loadingContext !== undefined || !!blocked || !!review.draft || expandedCount >= CONTEXT_BUDGET;
              const up = t("changes.expandUp");
              const down = t("changes.expandDown");
              const collapse = t("changes.collapseContext");
              return (
                <div data-git-gap className="flex h-5 items-center gap-1 border-y border-border/60 bg-accent/50 px-2">
                  {entry.collapse ? (
                    <Button size="icon-xs" variant="ghost" className="h-5 w-7" aria-label={collapse} title={collapse}
                      disabled={loadingContext !== undefined || !!review.draft} onClick={() => {
                        setExpansion({ snapshot: result.snapshot, gaps: { ...expanded, [gap.beforeRow]: EMPTY_GAP } });
                        if (located?.beforeRow === gap.beforeRow) setLocation(undefined);
                        setTarget(undefined);
                        setContextError(undefined);
                      }}><MinusIcon /></Button>
                  ) : null}
                  {!entry.collapse && gap.count !== null ? <Button size="icon-xs" variant="ghost" className="h-5 w-7" aria-label={up} title={up} disabled={disabled} onClick={() => void expand(gap, "above")}><PlusIcon /><ArrowUpIcon /></Button> : null}
                  {!entry.collapse && (gap.beforeRow !== result.gaps?.[0]?.beforeRow || gap.oldLine !== 1 || gap.newLine !== 1)
                    ? <Button size="icon-xs" variant="ghost" className="h-5 w-7" aria-label={down} title={down} disabled={disabled} onClick={() => void expand(gap, "below")}><PlusIcon /><ArrowDownIcon /></Button> : null}
                  {loadingContext === gap.beforeRow ? <Spinner className="size-3" /> : null}
                </div>
              );
            }
            const { row, group, context } = entry;
            if (row.kind === "hunk" || row.kind === "meta") {
              return <div className="border-b border-border/60 px-2 text-muted-foreground">{row.text}</div>;
            }
            const selected = (row.oldLine !== null && overlaps(review.active, "old", row.oldLine)) ||
              (row.newLine !== null && overlaps(review.active, "new", row.newLine));
            return (
              <div className={cn(
                "flex border-s-2 border-transparent",
                row.kind === "added" && "border-diff-addition-foreground/60 bg-diff-addition",
                row.kind === "removed" && "border-diff-deletion-foreground/60 bg-diff-deletion",
                selected && "outline-1 -outline-offset-1 outline-info/60",
              )}>
                <ReviewGutter review={review} side="old" line={row.oldLine} width={width} group={group} contextLine={context ? row.newLine ?? undefined : undefined} />
                <ReviewGutter review={review} side="new" line={row.newLine} width={width} group={group} contextLine={context ? row.oldLine ?? undefined : undefined} />
                <span aria-hidden className={cn("w-4 shrink-0 select-none text-center", row.kind === "added" ? "text-diff-addition-foreground" : "text-diff-deletion-foreground")}>
                  {row.kind === "added" ? "+" : row.kind === "removed" ? "−" : " "}
                </span>
                <ReviewCode text={row.text} highlight={highlight} language={language} fixed={fixed} />
              </div>
            );
          }}
        />
      )}
      {result.truncated ? <p className="border-t px-3 py-1.5 text-xs text-muted-foreground">{t("changes.truncated")}</p> : null}
    </>
  );
}

export function GitReview({ cwd, repoRoot, file, revision, visible }: {
  cwd: string; repoRoot: string; file: GitFileChange; revision: number; visible: boolean;
}) {
  const key = JSON.stringify([cwd, file.path, file.oldPath]);
  const [result, setResult] = useState(() => recentReviews.get(key));
  const [error, setError] = useState<string>();
  const t = useT();
  const [loading, setLoading] = useState(false);
  useEffect(() => {
    if (!visible) return;
    let active = true;
    setLoading(true);
    const cached = recentReviews.get(key);
    client().request("workspace.gitReview", {
      cwd, path: file.path, oldPath: file.oldPath ?? undefined, knownSnapshot: cached?.snapshot,
    })
      .then((next) => {
        if (!active) return;
        if (cached?.snapshot === next.snapshot) next = { ...next, rows: cached.rows, gaps: cached.gaps };
        recentReviews.delete(key);
        recentReviews.set(key, next);
        if (recentReviews.size > RECENT_REVIEWS) recentReviews.delete(recentReviews.keys().next().value!);
        setResult(next);
        setError(undefined);
      })
      .catch((err: unknown) => { if (active) setError(errorMessage(err)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [cwd, key, file.path, file.oldPath, revision, visible]);
  if (result) return <GitReviewContent cwd={cwd} repoRoot={repoRoot} latest={result} failure={loading ? t("common.loading") : error} visible={visible} />;
  if (error) return <p className="break-words px-3 py-2 text-xs text-destructive-foreground">{error}</p>;
  return <Spinner className="mx-auto my-3 size-3.5 text-muted-foreground" />;
}
