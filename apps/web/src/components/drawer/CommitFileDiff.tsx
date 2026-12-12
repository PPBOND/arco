import { ArrowLeftIcon, RefreshCwIcon } from "~/components/icons";
import { useEffect, useMemo, useState } from "react";
import { client } from "~/api/client";
import type { GitCommitDiffResult, ReviewNote } from "~/api/types";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { useStore } from "~/state/store";
import { errorMessage } from "~/state/toast";
import { useHighlighter } from "../chat/highlight";
import { Button } from "../ui/button";
import { Spinner } from "../ui/primitives";
import { DiffLegend, overlaps, ReviewCode, ReviewControls, ReviewGutter, ReviewLines, useReview } from "./Review";

/** A file opened from a commit; `line` is a line of the commit's version to scroll to. */
export type CommitFile = { path: string; oldPath?: string | null; line?: number };

type DiffState = { key: string; result: GitCommitDiffResult | null; error: string | null };

/** One file's changes in a commit. Notes go on lines of either side and name the commit. */
export function CommitFileDiff({ cwd, id, file, onBack }: { cwd: string; id: string; file: CommitFile; onBack: () => void }) {
  const t = useT();
  const key = JSON.stringify([cwd, id, file.path, file.oldPath]);
  const [attempt, setAttempt] = useState(0);
  const [state, setState] = useState<DiffState>({ key, result: null, error: null });
  const { result, error } = state.key === key ? state : { result: null, error: null };

  useEffect(() => {
    let cancelled = false;
    client()
      .request("workspace.gitCommitDiff", { cwd, id, path: file.path, oldPath: file.oldPath ?? undefined })
      .then((result) => !cancelled && setState({ key, result, error: null }))
      .catch((error: unknown) => !cancelled && setState({ key, result: null, error: errorMessage(error) }));
    return () => { cancelled = true; };
  }, [cwd, id, file.path, file.oldPath, key, attempt]);

  return (
    <div data-commit-file-diff className="@container flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="flex h-8 min-w-0 shrink-0 items-center gap-1.5 border-b px-1.5">
        <Button size="xs" variant="ghost" onClick={onBack}><ArrowLeftIcon />{t("git.back")}</Button>
        <span className="min-w-0 flex-1 truncate text-left font-mono text-xs" dir="rtl" title={file.path}><bdi>{file.path}</bdi></span>
        {result?.rows.length ? <DiffLegend /> : null}
        <span className="shrink-0 font-mono text-2xs text-muted-foreground" title={id}>{id.slice(0, 7)}</span>
      </div>
      {error !== null ? (
        <div className="flex flex-col items-center gap-3 px-3 py-6 text-center text-xs">
          <p className="max-w-full break-words text-destructive-foreground">{error}</p>
          <Button size="xs" variant="outline" onClick={() => setAttempt((n) => n + 1)}><RefreshCwIcon />{t("common.retry")}</Button>
        </div>
      ) : !result ? <Spinner className="mx-auto my-3 size-3.5 text-muted-foreground" /> : (
        <CommitDiffRows key={key} cwd={cwd} id={id} result={result} line={file.line} />
      )}
    </div>
  );
}

function CommitDiffRows({ cwd, id, result, line }: { cwd: string; id: string; result: GitCommitDiffResult; line?: number }) {
  const t = useT();
  const highlight = useHighlighter();
  const repoRoot = useStore((s) => s.gitStatus[cwd]?.root) ?? undefined;
  const oldPath = result.oldPath && result.oldPath !== result.path ? result.oldPath : undefined;
  const review = useReview({ cwd, repoRoot, path: result.path, oldPath, snapshot: id, commit: id, notes: result.notes });
  const [target, setTarget] = useState<{ note: ReviewNote; request: number }>();
  const { rows } = result;
  const { groups, width } = useMemo(() => {
    let group = 0;
    let last = 0;
    const groups = rows.map((row, index) => {
      if (row.kind === "hunk") group = index;
      last = Math.max(last, row.oldLine ?? 0, row.newLine ?? 0);
      return String(group);
    });
    return { groups, width: `${Math.max(3, String(last).length)}ch` };
  }, [rows]);
  const traced = useMemo(() => line === undefined ? -1 : rows.findIndex((row) => row.newLine === line), [rows, line]);
  const jump = useMemo(() => {
    if (target) {
      const { note, request } = target;
      const index = rows.findIndex((row) => (note.side === "old" ? row.oldLine : row.newLine) === note.startLine);
      return index >= 0 ? { index, request } : undefined;
    }
    return traced >= 0 ? { index: traced, request: 0 } : undefined;
  }, [rows, target, traced]);
  const language = result.path.split(".").at(-1);

  if (!rows.length) {
    return (
      <p className="px-3 py-2 text-xs text-muted-foreground">
        {t(result.binary ? "changes.binary" : result.truncated ? "changes.truncated" : "changes.noText")}
      </p>
    );
  }
  return (
    <>
      {oldPath ? <p className="break-all border-b px-3 py-1.5 font-mono text-xs text-muted-foreground">{oldPath} → {result.path}</p> : null}
      <ReviewControls review={review} onJump={(note) => setTarget((current) => ({ note, request: (current?.request ?? 0) + 1 }))} />
      <ReviewLines
        count={rows.length}
        area={review.area}
        jump={jump}
        className="flex-1"
        renderRow={(index, fixed) => {
          const row = rows[index]!;
          if (row.kind === "hunk" || row.kind === "meta") {
            return <div className="border-b border-border/60 px-2 text-muted-foreground">{row.text}</div>;
          }
          const group = groups[index];
          const selected = (row.oldLine !== null && overlaps(review.active, "old", row.oldLine)) ||
            (row.newLine !== null && overlaps(review.active, "new", row.newLine));
          return (
            <div className={cn(
              "flex border-s-2 border-transparent",
              row.kind === "added" && "border-diff-addition-foreground/60 bg-diff-addition",
              row.kind === "removed" && "border-diff-deletion-foreground/60 bg-diff-deletion",
              (selected || index === traced) && "outline-1 -outline-offset-1 outline-info/60",
            )}>
              <ReviewGutter review={review} side="old" line={row.oldLine} width={width} group={group} />
              <ReviewGutter review={review} side="new" line={row.newLine} width={width} group={group} />
              <span aria-hidden className={cn("w-4 shrink-0 select-none text-center", row.kind === "added" ? "text-diff-addition-foreground" : "text-diff-deletion-foreground")}>
                {row.kind === "added" ? "+" : row.kind === "removed" ? "−" : " "}
              </span>
              <ReviewCode text={row.text} highlight={highlight} language={language} fixed={fixed} />
            </div>
          );
        }}
      />
      {result.truncated ? <p className="shrink-0 border-t px-3 py-1.5 text-xs text-muted-foreground">{t("changes.truncated")}</p> : null}
    </>
  );
}
