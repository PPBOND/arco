import { AlignLeftIcon, ArrowLeftIcon, CodeIcon, CopyIcon, EllipsisIcon, EyeIcon, FileIcon, FolderOpenIcon, GitCommitHorizontalIcon, HistoryIcon, MessageSquareTextIcon, RefreshCwIcon, XIcon } from "~/components/icons";
import { type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import type { WorkspaceFileResult } from "~/api/types";
import { useT } from "~/i18n";
import { basename, formatBytes } from "~/lib/format";
import { cn, copyText } from "~/lib/utils";
import { actions, useIsLocalDesktop, useStore } from "~/state/store";
import { usePrefs } from "~/state/prefs";
import { errorMessage, toast } from "~/state/toast";
import { splitHighlighted, useHighlighter } from "../chat/highlight";
import { ReviewMarkdown } from "../chat/Markdown";
import { Button } from "../ui/button";
import { ContextMenu, Menu, MenuCheckboxItem, MenuItem, MenuPopup, MenuTrigger, Tip } from "../ui/overlay";
import { Spinner } from "../ui/primitives";
import { ZoomableImage } from "../ui/ZoomableImage";
import { useHeaderChromeClass, useWindowDragProps } from "../WindowChrome";
import { type Blame, BlameCell, BlameHover, blameRootProps, useBlame } from "./GitBlame";
import { type CommitFile, CommitFileDiff } from "./CommitFileDiff";
import { CommitDetail, FileHistory, repoRelativePath } from "./GitHistory";
import { overlaps, ReviewCode, ReviewControls, ReviewGutter, ReviewLines, REVIEW_WINDOW_THRESHOLD, useReview } from "./Review";

const EXECUTABLE = /\.(?:exe|msi|dll|dmg|appimage|so|dylib|pkg|deb|rpm|iso)$/i;
const HIGHLIGHT_LIMIT = 64 * 1024;
const SELECTION_HIGHLIGHT = "arco-review-selection";

type LoadState = { loading: true } | { loading: false; result: WorkspaceFileResult; error: null } | { loading: false; result: null; error: string };

function dropTrailingEmpty(lines: string[]) {
  return lines.length > 1 && lines.at(-1) === "" ? lines.slice(0, -1) : lines;
}

/** Where blame is read from, and what to do with it, while the file is shown with blame. */
type BlameOptions = {
  cwd: string; path: string; revision: number; truncated: boolean;
  /** `review.snapshot` of the text on screen, which the blame must have been computed for. */
  fileSnapshot: string | null;
  onOpen: (id: string) => void; onReload: () => void;
};

/** `textLines` counts lines the way the core does: a final line break does not start another line. */
function BlameNotice({ blame, options, textLines }: { blame: Blame; options: BlameOptions; textLines: number }) {
  const t = useT();
  const { lineCount, error } = blame.state;
  if (error !== null) {
    return (
      <div role="alert" className="flex shrink-0 items-center gap-2 border-b bg-destructive/5 px-3 py-1 text-xs text-destructive-foreground">
        <span className="min-w-0 flex-1 truncate" title={error}>{t("git.blameFailed", { error })}</span>
        <Button size="xs" variant="ghost" onClick={blame.retry}>{t("common.retry")}</Button>
      </div>
    );
  }
  const changed = blame.state.stale || (!options.truncated && lineCount !== null && lineCount !== textLines);
  if (!changed) return null;
  return (
    <div role="status" className="flex shrink-0 items-center gap-2 border-b bg-warning-surface px-3 py-1 text-xs text-warning-foreground">
      <span className="min-w-0 flex-1">{t("git.blameChanged")}</span>
      <Button size="xs" variant="ghost" onClick={options.onReload}>{t("git.reload")}</Button>
    </div>
  );
}

function SourceView({ text, language, line, jump, area, lastLine, review, blameOptions, onTrace }: {
  text: string; language: string | undefined; line?: number;
  jump?: { index: number; request: number }; area: RefObject<HTMLDivElement | null>;
  lastLine: number; review: ReturnType<typeof useReview>; blameOptions?: BlameOptions;
  /** Opens the commit that last changed a 1-based line; the line's right-click menu offers it. */
  onTrace?: (line: number) => void;
}) {
  const t = useT();
  const highlight = useHighlighter();
  const clicked = useRef<{ line: number | null; selection: string }>({ line: null, selection: "" });
  const blame = useBlame({
    cwd: blameOptions?.cwd ?? "", path: blameOptions?.path ?? "", revision: blameOptions?.revision ?? 0,
    fileSnapshot: blameOptions?.fileSnapshot ?? null, enabled: !!blameOptions,
  });
  const blameWidth = usePrefs((s) => s.blameWidth);
  const blameRoot = useRef<HTMLDivElement>(null);
  const plain = useMemo(() => dropTrailingEmpty(text.split(/\r?\n/)), [text]);
  const html = useMemo(() => {
    if (!highlight || !language || text.length > HIGHLIGHT_LIMIT || plain.length > REVIEW_WINDOW_THRESHOLD) return null;
    const whole = highlight(text.replace(/\r\n/g, "\n"), language);
    const lines = whole === null ? null : dropTrailingEmpty(splitHighlighted(whole));
    return lines?.length === plain.length ? lines : null;
  }, [highlight, text, language, plain]);

  const gutter = `${String(plain.length).length + 1}ch`;
  return (
    <>
      {blameOptions ? <BlameNotice blame={blame} options={blameOptions} textLines={text === "" ? 0 : plain.length} /> : null}
      <ContextMenu
        disabled={!onTrace}
        content={() => {
          const { line: number, selection } = clicked.current;
          return (
            <>
              {number !== null && onTrace ? (
                <MenuItem onClick={() => onTrace(number)}>
                  <GitCommitHorizontalIcon />
                  {t("git.traceLine", { line: number })}
                </MenuItem>
              ) : null}
              {selection ? (
                <MenuItem onClick={() => void copyText(selection).then((ok) => ok && toast.success(t("common.copied")))}>
                  <CopyIcon />
                  {t("common.copy")}
                </MenuItem>
              ) : null}
            </>
          );
        }}
      >
        <div ref={blameRoot} {...(blameOptions ? blameRootProps(blameWidth) : undefined)}
          className="flex min-h-0 flex-1 flex-col" onContextMenuCapture={(event) => {
          const row = event.target instanceof Element ? event.target.closest("[data-review-row]") : null;
          clicked.current = {
            line: row ? Number(row.getAttribute("data-review-row")) + 1 : null,
            selection: window.getSelection()?.toString() ?? "",
          };
        }}>
          <ReviewLines
            area={area}
            count={plain.length}
            jump={jump}
            className="file-preview-scrollbar flex-1"
            onRange={blame.setRange}
            renderRow={(index, fixed) => {
              const number = index + 1;
              const target = number === line || overlaps(review.active, "source", number);
              return (
                <div className={cn("flex border-l-2 border-transparent", target && "border-info bg-info/15")}>
                  {blameOptions ? <BlameCell blame={blame} index={index} onOpen={blameOptions.onOpen} /> : null}
                  {number <= lastLine ? <ReviewGutter review={review} side="source" line={number} width={gutter} /> : (
                    <span style={{ width: gutter }} className="box-content shrink-0 select-none px-2 text-end text-muted-foreground/60">{number}</span>
                  )}
                  <ReviewCode text={plain[index] ?? ""} html={html?.[index]} highlight={highlight} language={language} fixed={fixed} />
                </div>
              );
            }}
          />
          {blameOptions ? <BlameHover blame={blame} root={blameRoot} /> : null}
        </div>
      </ContextMenu>
    </>
  );
}

function WorkspaceText({ result, cwd, path, line, language, mode, toSource, blame, onTrace }: {
  result: WorkspaceFileResult & { content: Extract<WorkspaceFileResult["content"], { kind: "text" }> };
  cwd: string; path: string; line?: number; language?: string; mode: "preview" | "source"; toSource: () => void;
  blame?: BlameOptions; onTrace?: (line: number) => void;
}) {
  const t = useT();
  const { content, review: info } = result;
  const review = useReview({ cwd, path, resolvedPath: result.resolvedPath, snapshot: info?.snapshot ?? "", notes: info?.notes ?? [] });
  const [noteJump, setNoteJump] = useState<{ index: number; request: number }>();
  const [page, setPage] = useState(0);
  const markdownArea = useRef<HTMLDivElement>(null);
  const lineJump = useMemo(() => line ? { index: line - 1, request: 0 } : undefined, [line]);
  useEffect(() => { setNoteJump(undefined); }, [line]);
  const markdown = mode === "preview" && content.language === "markdown";
  const textRange = review.draft?.textRange;
  const { cancel } = review;

  useEffect(() => {
    if (!textRange) return;
    if (!markdown) {
      cancel();
      return;
    }
    if (typeof Highlight === "undefined" || !CSS.highlights) return;
    CSS.highlights.set(SELECTION_HIGHLIGHT, new Highlight(textRange));
    return () => { CSS.highlights.delete(SELECTION_HIGHLIGHT); };
  }, [cancel, markdown, textRange]);

  function selectRenderedLines() {
    const selection = window.getSelection();
    if (!selection?.rangeCount || selection.isCollapsed || !selection.toString().trim()) return;
    const range = selection.getRangeAt(0);
    const root = range.commonAncestorContainer;
    if (!markdownArea.current?.contains(root)) return;
    const text = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let startLine = Infinity;
    let endLine = 0;
    let anchor: HTMLElement | null = null;
    for (let node = root.nodeType === Node.TEXT_NODE ? root : text.nextNode(); node; node = text.nextNode()) {
      if (!range.intersectsNode(node) || node.parentElement?.closest("[data-review-ui]")) continue;
      const selected = node.textContent?.slice(
        node === range.startContainer ? range.startOffset : 0,
        node === range.endContainer ? range.endOffset : undefined,
      );
      if (!selected?.trim()) continue;
      const part = node.parentElement?.closest<HTMLElement>("[data-review-start]");
      if (!part || !markdownArea.current.contains(part)) continue;
      startLine = Math.min(startLine, Number(part.dataset.reviewStart));
      endLine = Math.max(endLine, Number(part.dataset.reviewEnd));
      anchor = part;
    }
    if (anchor && info && startLine > 0 && endLine <= info.lastLine) {
      review.edit({ side: "source", startLine, endLine }, anchor, range.cloneRange());
    }
  }

  return (
    <>
      <ReviewControls review={review} onJump={(note) => {
        toSource();
        setNoteJump((previous) => ({ index: note.startLine - 1, request: (previous?.request ?? 0) + 1 }));
      }} />
      {content.language === "markdown" ? (
        <div ref={markdownArea} hidden={!markdown} className="file-preview-scrollbar min-h-0 flex-1 overflow-auto px-5 py-4 text-sm leading-relaxed" onMouseUp={selectRenderedLines}>
          <ReviewMarkdown text={content.text} visible={markdown} review={{
            page,
            wrap: (block, start, end, key) => {
              if (!info || !start || end > info.lastLine) return <div key={key}>{block}</div>;
              const active = !textRange && overlaps(review.active, "source", start, end);
              const marked = review.saved.some((note) => note.snapshot === review.snapshot && overlaps(note, "source", start, end));
              return (
                <div key={key} data-review-start={start} data-review-end={end}
                  className={cn("group/markdown-block relative rounded-sm border-s-2 border-transparent ps-2", active && "border-info bg-info/15", marked && !active && "border-info/60")}>
                  <Button
                    variant="ghost" size="icon-xs"
                    className={cn("absolute end-0 top-0 z-1 opacity-0 group-hover/markdown-block:opacity-100 focus-visible:opacity-100 pointer-coarse:opacity-100", marked && "opacity-100")}
                    aria-label={t("review.add") + " · " + t("review.lines", { lines: start === end ? String(start) : `${start}–${end}` })}
                    onClick={(event) => review.edit({ side: "source", startLine: start, endLine: end }, event.currentTarget)}
                  >
                    <MessageSquareTextIcon />
                  </Button>
                  <div className="pe-5">{block}</div>
                </div>
              );
            },
            footer: (pages) => {
              if (pages < 2) return null;
              const go = (next: number) => {
                if (textRange) cancel();
                setPage(next);
                markdownArea.current?.scrollTo(0, 0);
              };
              return (
                <div className="mt-4 flex items-center justify-between gap-2 border-t pt-2 text-xs text-muted-foreground">
                  <Button variant="ghost" size="xs" disabled={page === 0} onClick={() => go(page - 1)}>{t("files.previous")}</Button>
                  <span>{page + 1} / {pages}</span>
                  <Button variant="ghost" size="xs" disabled={page + 1 >= pages} onClick={() => go(page + 1)}>{t("files.next")}</Button>
                </div>
              );
            },
          }} />
        </div>
      ) : null}
      {!markdown ? (
        <SourceView text={content.text} language={language} line={noteJump ? noteJump.index + 1 : line}
          jump={noteJump ?? lineJump} area={review.area} lastLine={info?.lastLine ?? 0} review={review} blameOptions={blame} onTrace={onTrace} />
      ) : null}
      {content.truncated ? (
        <p className="shrink-0 border-t bg-background/95 px-4 py-1.5 text-xs text-muted-foreground">{t("preview.truncated")}</p>
      ) : null}
    </>
  );
}

/** Read-only preview of one workspace file: source with line numbers, rendered Markdown or an image. */
export function PreviewPanel({ cwd, path, line, onBack }: { cwd: string; path: string; line?: number; onBack?: () => void }) {
  const t = useT();
  const drag = useWindowDragProps();
  // Opened from the file list, the list sits at the window edge and keeps clear of the caption buttons instead.
  const edgeChrome = useHeaderChromeClass("drawer");
  const chromeClass = onBack ? "" : edgeChrome;
  const local = useIsLocalDesktop();
  const [state, setState] = useState<LoadState>({ loading: true });
  const [attempt, setAttempt] = useState(0);
  const [mode, setMode] = useState<"preview" | "source">("preview");
  const [blameOn, setBlameOn] = useState(false);
  const [history, setHistory] = useState(false);
  const [commit, setCommit] = useState<string | null>(null);
  const [commitFile, setCommitFile] = useState<CommitFile | null>(null);
  const gitStatus = useStore((s) => (cwd ? s.gitStatus[cwd] : undefined));

  useEffect(() => {
    let cancelled = false;
    setState({ loading: true });
    client()
      .request("workspace.readFile", { cwd, path })
      .then((result) => !cancelled && setState({ loading: false, result, error: null }))
      .catch((error: unknown) => !cancelled && setState({ loading: false, result: null, error: errorMessage(error) }));
    return () => {
      cancelled = true;
    };
  }, [cwd, path, attempt]);

  const result = state.loading ? null : state.result;
  const content = result?.content;
  const isMarkdown = content?.kind === "text" && content.language === "markdown";
  const name = basename(path) || path;
  const copyPath = () => void copyText(result?.resolvedPath ?? path).then((ok) => ok && toast.success(t("common.copied")));
  const language = content?.kind === "text" ? (content.language ?? path.split(".").at(-1)) : undefined;
  const wideAction = "@max-[340px]:hidden";
  const canOpenEditor = local && !EXECUTABLE.test(path);
  const revealFile = () => void actions.openExternal(cwd, "folder", path);
  const openEditor = () => void actions.openExternal(cwd, "editor", path, line);

  useEffect(() => {
    if (isMarkdown && line) setMode("source");
  }, [isMarkdown, line]);

  const loaded = !!result;
  useEffect(() => {
    if (loaded && cwd && !useStore.getState().gitStatus[cwd]) void actions.refreshGitStatus(cwd);
  }, [loaded, cwd]);
  const repoPath = result && gitStatus?.isRepo && gitStatus.root ? repoRelativePath(gitStatus.root, cwd, result.resolvedPath) : null;
  const blame = blameOn && repoPath && content?.kind === "text" ? {
    cwd, path: repoPath, revision: attempt, truncated: content.truncated, fileSnapshot: result?.review?.snapshot ?? null,
    onOpen: openCommit, onReload: () => setAttempt((n) => n + 1),
  } : undefined;
  function openCommit(id: string) {
    setCommit(id);
    setCommitFile(null);
  }
  /** Opens the change that last touched `number` of `path`, scrolled to that line. */
  async function traceLine(path: string, number: number) {
    try {
      const found = await client().request("workspace.gitBlame", { cwd, path, startLine: number, endLine: number });
      const snapshot = result?.review?.snapshot;
      if (snapshot && found.fileSnapshot !== undefined && found.fileSnapshot !== snapshot) {
        toast.info(t("git.lineChanged"));
        return;
      }
      const range = found.ranges[0];
      if (!range) return;
      if (!range.commit) {
        toast.info(t("git.lineUncommitted"));
        return;
      }
      setCommit(range.commit);
      setCommitFile({ path: range.sourcePath ?? path, line: range.sourceLine + number - range.startLine });
    } catch (error) {
      toast.error(errorMessage(error));
    }
  }
  const trace = repoPath && content?.kind === "text" ? (number: number) => void traceLine(repoPath, number) : undefined;
  const toggleBlame = () => {
    setBlameOn(!blameOn);
    setHistory(false);
    setCommit(null);
    if (!blameOn && isMarkdown) setMode("source");
  };
  const toggleHistory = () => {
    setHistory(!history);
    setCommit(null);
  };

  return (
    <>
      <div {...drag} className={cn("@container flex h-(--workspace-topbar-height) min-w-0 shrink-0 items-center gap-2 border-b ps-4 pe-2", chromeClass)}>
        {onBack ? (
          <Tip label={t("files.back")}>
            <Button size="icon-sm" variant="ghost" aria-label={t("files.back")} onClick={onBack}><ArrowLeftIcon /></Button>
          </Tip>
        ) : <FileIcon className="size-4 shrink-0 text-muted-foreground" />}
        <span className="min-w-0 truncate text-sm font-medium" title={result?.resolvedPath ?? path}>
          {name}
        </span>
        {result ? <span className={cn("shrink-0 rounded-md bg-muted px-1.5 py-0.5 text-2xs tabular-nums text-muted-foreground max-sm:hidden", wideAction)}>{formatBytes(result.sizeBytes)}</span> : null}
        <span className="flex-1" />
        {repoPath ? (
          <Tip label={t("git.fileHistory")}>
            <Button size="icon-sm" variant="ghost" className={wideAction} aria-label={t("git.fileHistory")} aria-pressed={history} data-pressed={history ? "" : undefined} onClick={toggleHistory}>
              <HistoryIcon />
            </Button>
          </Tip>
        ) : null}
        {repoPath && content?.kind === "text" ? (
          <Tip label={t("git.blame")}>
            <Button size="icon-sm" variant="ghost" className={wideAction} aria-label={t("git.blame")} aria-pressed={!!blame} data-pressed={blame ? "" : undefined} onClick={toggleBlame}>
              <GitCommitHorizontalIcon />
            </Button>
          </Tip>
        ) : null}
        {isMarkdown && !history ? (
          <Tip label={t(mode === "preview" ? "preview.source" : "preview.rendered")}>
            <Button size="icon-sm" variant="ghost" aria-label={t("preview.rendered")} aria-pressed={mode === "preview"} onClick={() => setMode(mode === "preview" ? "source" : "preview")}>
              {mode === "preview" ? <AlignLeftIcon /> : <EyeIcon />}
            </Button>
          </Tip>
        ) : null}
        {local ? (
          <Tip label={t("open.reveal")}>
            <Button size="icon-sm" variant="ghost" className={wideAction} aria-label={t("open.reveal")} onClick={revealFile}>
              <FolderOpenIcon />
            </Button>
          </Tip>
        ) : null}
        {canOpenEditor ? (
          <Tip label={t("open.editor")}>
            <Button size="icon-sm" variant="ghost" className={wideAction} aria-label={t("open.editor")} onClick={openEditor}>
              <CodeIcon />
            </Button>
          </Tip>
        ) : null}
        <Tip label={t("open.copyFilePath")}>
          <Button size="icon-sm" variant="ghost" className={wideAction} aria-label={t("open.copyFilePath")} onClick={copyPath}>
            <CopyIcon />
          </Button>
        </Tip>
        <Menu>
          <MenuTrigger render={<Button size="icon-sm" variant="ghost" className="@min-[340px]:hidden" aria-label={t("thread.more")} />}>
            <EllipsisIcon />
          </MenuTrigger>
          <MenuPopup align="end">
            {repoPath ? <MenuCheckboxItem checked={history} onCheckedChange={toggleHistory}><HistoryIcon />{t("git.fileHistory")}</MenuCheckboxItem> : null}
            {repoPath && content?.kind === "text" ? <MenuCheckboxItem checked={!!blame} onCheckedChange={toggleBlame}><GitCommitHorizontalIcon />{t("git.blame")}</MenuCheckboxItem> : null}
            {local ? <MenuItem onClick={revealFile}><FolderOpenIcon />{t("open.reveal")}</MenuItem> : null}
            {canOpenEditor ? <MenuItem onClick={openEditor}><CodeIcon />{t("open.editor")}</MenuItem> : null}
            <MenuItem onClick={copyPath}><CopyIcon />{t("open.copyFilePath")}</MenuItem>
          </MenuPopup>
        </Menu>
        <Tip label={t("common.close")}>
          <Button size="icon-sm" variant="ghost" aria-label={t("common.close")} onClick={actions.closeDrawer}>
            <XIcon />
          </Button>
        </Tip>
      </div>
      {commit && commitFile ? <CommitFileDiff cwd={cwd} id={commit} file={commitFile} onBack={() => setCommitFile(null)} /> : null}
      {commit ? (
        <div className={cn("flex min-h-0 flex-1 flex-col", commitFile && "hidden")}>
          <CommitDetail cwd={cwd} id={commit} onSelect={openCommit} onBack={() => setCommit(null)} openPath={commitFile?.path} onOpenFile={setCommitFile} />
        </div>
      ) : null}
      {history && repoPath ? (
        <div className={cn("flex min-h-0 flex-1 flex-col", commit && "hidden")}>
          <FileHistory cwd={cwd} path={repoPath} revision={attempt} selected={commit} onSelect={openCommit} />
        </div>
      ) : null}
      <div className={cn("min-h-0 flex-1", content?.kind === "text" ? "flex flex-col" : "file-preview-scrollbar overflow-auto", (commit || (history && repoPath)) && "hidden")}>
        {state.loading ? (
          <div className="flex justify-center py-10">
            <Spinner className="text-muted-foreground" />
          </div>
        ) : state.error !== null ? (
          <div className="flex flex-col items-center gap-3 px-6 py-10 text-center">
            <p className="text-sm text-muted-foreground">{t("preview.loadFailed")}</p>
            <p className="max-w-full break-words text-xs text-destructive-foreground">{state.error}</p>
            <Button size="xs" variant="outline" onClick={() => setAttempt((n) => n + 1)}>
              <RefreshCwIcon />
              {t("common.retry")}
            </Button>
          </div>
        ) : result && content?.kind === "text" ? (
          <WorkspaceText key={content.kind + (result.review?.snapshot ?? "")} result={{ ...result, content }} cwd={cwd} path={path}
            line={line} language={language} mode={isMarkdown ? mode : "source"} toSource={() => setMode("source")} blame={blame} onTrace={trace} />
        ) : content?.kind === "image" ? (
          <div className="flex min-h-full items-center justify-center p-4">
            <ZoomableImage
              src={`data:${content.mimeType};base64,${content.base64}`}
              alt={path}
              className="max-h-[75vh] max-w-full rounded-lg border object-contain"
            />
          </div>
        ) : content?.kind === "unsupported" ? (
          <div className="flex min-h-full items-center justify-center p-6">
            <div className="max-w-sm rounded-xl border bg-muted/40 px-4 py-6 text-center text-sm text-muted-foreground">{content.reason}</div>
          </div>
        ) : null}
      </div>
    </>
  );
}
