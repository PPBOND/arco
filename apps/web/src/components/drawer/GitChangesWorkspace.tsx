import { FileDiffIcon, GitBranchIcon, PanelRightCloseIcon, PanelRightOpenIcon, RefreshCwIcon, SearchIcon, XIcon } from "~/components/icons";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { client } from "~/api/client";
import { RpcFailure } from "~/api/protocol";
import type { GitLogScope, GitStatusResult } from "~/api/types";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { FILE_TREE_MIN, setGitSideWidth, usePrefs } from "~/state/prefs";
import { actions, useStore } from "~/state/store";
import { errorMessage } from "~/state/toast";
import { OpenFileButton } from "../OpenFileButton";
import { PaneResizeHandle } from "../PaneResizeHandle";
import { Button } from "../ui/button";
import { Input, Spinner } from "../ui/primitives";
import { Segmented } from "../ui/segmented";
import { useHeaderChromeClass, useWindowDragProps } from "../WindowChrome";
import { ChangedFilesTree } from "./ChangedFilesTree";
import { type CommitFile, CommitFileDiff } from "./CommitFileDiff";
import { CommitDetail, CommitList, commitCount, useGitLog } from "./GitHistory";
import { GitReview } from "./GitReview";
import { DiffLegend } from "./Review";

type Tab = "changes" | "history";

/** The diff or commit list keeps at least this much room beside a side pane. */
const MAIN_MIN = 240;

/** The file list or commit detail beside the main view; its left edge drags to resize it. */
function GitSidePane({ pane, fallback, visible, children }: {
  pane: "gitTreeWidth" | "gitCommitWidth"; fallback: string; visible: boolean; children: ReactNode;
}) {
  const t = useT();
  const saved = usePrefs((s) => s[pane]);
  const width = saved === null ? fallback : `min(${saved}px, max(${FILE_TREE_MIN}px, calc(100% - ${MAIN_MIN}px)))`;
  return (
    <aside data-git-tree={pane === "gitTreeWidth" ? "" : undefined} data-git-commit={pane === "gitCommitWidth" ? "" : undefined}
      style={{ width }} className={cn("relative shrink-0 flex-col border-s", visible ? "flex" : "hidden")}>
      <PaneResizeHandle
        side="right"
        className="start-0 z-10 w-1.5 hover:bg-ring/15 active:bg-ring/20 after:pointer-events-none after:absolute after:top-1/2 after:left-1/2 after:h-7 after:w-0.5 after:-translate-1/2 after:rounded-full after:bg-muted-foreground/40 hover:after:bg-ring"
        label={t(pane === "gitTreeWidth" ? "files.resizeTree" : "drawer.resize")}
        resolveWidth={(next, containerWidth) => Math.max(FILE_TREE_MIN, Math.min(containerWidth - MAIN_MIN, next))}
        onResize={(next) => setGitSideWidth(pane, next)}
        onReset={() => setGitSideWidth(pane, null)}
      />
      {children}
    </aside>
  );
}

/** Opens the commit a full or short id, branch or tag names, even one the list has not loaded. */
function CommitFinder({ cwd, onFound }: { cwd: string; onFound: (id: string) => void }) {
  const t = useT();
  const [value, setValue] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function find() {
    const id = value.trim();
    if (!id || pending) return;
    setPending(true);
    setError(null);
    try {
      onFound((await client().request("workspace.gitCommit", { cwd, id })).id);
    } catch (err) {
      setError(err instanceof RpcFailure && err.code === "not_found" ? t("git.gotoMissing", { name: id }) : errorMessage(err));
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <form data-commit-finder className="relative min-w-0 max-w-56 flex-1 basis-32" onSubmit={(event) => { event.preventDefault(); void find(); }}>
        {pending
          ? <Spinner className="pointer-events-none absolute start-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          : <SearchIcon className="pointer-events-none absolute start-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />}
        <Input
          type="search"
          value={value}
          maxLength={255}
          spellCheck={false}
          autoComplete="off"
          aria-label={t("git.goto")}
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? "commit-finder-error" : undefined}
          placeholder={t("git.goto")}
          title={t("git.goto")}
          className="h-6 ps-7 text-xs sm:h-6 sm:text-xs aria-invalid:border-destructive aria-invalid:focus-visible:ring-destructive/24"
          onChange={(event) => { setValue(event.target.value); setError(null); }}
          onKeyDown={(event) => {
            if (event.key === "Escape" && value && !event.nativeEvent.isComposing) {
              event.stopPropagation();
              setValue("");
              setError(null);
            }
          }}
        />
      </form>
      {error ? <span id="commit-finder-error" role="alert" title={error} className="min-w-0 flex-1 truncate text-destructive-foreground">{error}</span> : null}
    </>
  );
}

/** Repository history with the commit graph; the side pane opens with the first selected commit. */
function GitHistoryView({ cwd, status, revision, visible, sideVisible, selected, setSelected, onReveal }: {
  cwd: string; status: GitStatusResult | undefined; revision: number; visible: boolean; sideVisible: boolean;
  selected: string | null; setSelected: (id: string) => void; onReveal: () => void;
}) {
  const t = useT();
  const [scope, setScope] = useState<GitLogScope>("head");
  const [file, setFile] = useState<CommitFile | null>(null);
  const select = (id: string) => {
    setSelected(id);
    setFile(null);
  };
  const log = useGitLog({ cwd, scope, revision, graph: true });
  const { revalidate } = log;
  const seenStatus = useRef(status);

  useEffect(() => {
    if (seenStatus.current === status) return;
    seenStatus.current = status;
    if (status) revalidate();
  }, [status, revalidate]);

  if (status && !status.isRepo) {
    return <p className={cn("p-6 text-center text-sm text-muted-foreground", !visible && "hidden")}>{t("git.notRepo")}</p>;
  }
  return (
    <div data-git-history className={cn("flex min-h-0 flex-1", !visible && "hidden")}>
      {selected && file ? <CommitFileDiff cwd={cwd} id={selected} file={file} onBack={() => setFile(null)} /> : null}
      <div className={cn("@container flex min-h-0 min-w-0 flex-1 flex-col", file && "hidden")}>
        <div className="flex shrink-0 items-center gap-2 border-b px-3 py-1.5 text-xs">
          <Segmented
            value={scope}
            onChange={setScope}
            label={t("git.scope")}
            className="shrink-0 [&>button]:h-6 [&>button]:px-2"
            options={[
              { value: "head", label: t("git.scopeHead") },
              { value: "all", label: t("git.scopeAll") },
            ]}
          />
          <CommitFinder cwd={cwd} onFound={(id) => { select(id); onReveal(); }} />
          <span className="flex-1" />
          <span className="shrink-0 whitespace-nowrap tabular-nums text-muted-foreground @max-[30rem]:hidden">{commitCount(log, t)}</span>
        </div>
        <CommitList key={log.key} log={log} graph selected={selected} onSelect={select} />
      </div>
      <GitSidePane pane="gitCommitWidth" fallback="clamp(13rem,40%,24rem)" visible={sideVisible && !!selected}>
        {selected ? <CommitDetail cwd={cwd} id={selected} onSelect={select} openPath={file?.path} onOpenFile={setFile} /> : null}
      </GitSidePane>
    </div>
  );
}

export function GitChangesWorkspace({ cwd, active, initialPath }: { cwd: string; active: boolean; initialPath?: string }) {
  const t = useT();
  const drag = useWindowDragProps();
  const chrome = useHeaderChromeClass("drawer", true);
  const status = useStore((s) => s.gitStatus[cwd]);
  const [selectedPath, setSelectedPath] = useState(initialPath);
  const [treeVisible, setTreeVisible] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [revision, setRevision] = useState(0);
  const [tab, setTab] = useState<Tab>("changes");
  const [historyMounted, setHistoryMounted] = useState(false);
  const [commit, setCommit] = useState<string | null>(null);
  const files = status?.files;

  useEffect(() => {
    if (active) void actions.refreshGitStatus(cwd);
  }, [active, cwd]);
  useEffect(() => {
    if (!initialPath) return;
    setSelectedPath(initialPath);
    setTab("changes");
  }, [initialPath]);
  useEffect(() => {
    if (tab === "history") setHistoryMounted(true);
  }, [tab]);

  const refresh = async () => {
    setRefreshing(true);
    await actions.refreshGitStatus(cwd);
    setRevision((value) => value + 1);
    setRefreshing(false);
  };
  const file = files?.find((entry) => entry.path === selectedPath) ?? files?.[0];
  const sideControl = t(treeVisible ? (tab === "history" ? "git.hideDetail" : "changes.hideTree") : (tab === "history" ? "git.showDetail" : "changes.showTree"));

  return (
    <section data-git-workspace className={cn("min-h-0 min-w-0 flex-1 flex-col", active ? "flex" : "hidden")}>
      <header {...drag} className={cn("flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 border-b px-3", chrome)}>
        <FileDiffIcon className="size-4 shrink-0 text-muted-foreground" />
        <Segmented
          value={tab}
          onChange={setTab}
          label={t("changes.gitTitle")}
          className="shrink-0 [&>button]:h-6 [&>button]:px-2"
          options={[
            { value: "changes", label: t("git.changes") },
            { value: "history", label: t("git.history") },
          ]}
        />
        {status?.branch ? <span className="flex min-w-0 items-center gap-1 truncate font-mono text-xs text-muted-foreground"><GitBranchIcon className="size-3 shrink-0" />{status.branch}</span> : null}
        <span className="flex-1" />
        <Button size="icon-sm" variant="ghost" aria-label={t("changes.refresh")} title={t("changes.refresh")} disabled={refreshing} onClick={() => void refresh()}>
          {refreshing ? <Spinner /> : <RefreshCwIcon />}
        </Button>
        {tab === "changes" || commit ? (
          <Button size="icon-sm" variant="ghost" aria-label={sideControl} title={sideControl} aria-expanded={treeVisible} onClick={() => setTreeVisible(!treeVisible)}>
            {treeVisible ? <PanelRightCloseIcon /> : <PanelRightOpenIcon />}
          </Button>
        ) : null}
        <Button size="icon" variant="ghost" aria-label={t("common.close")} title={t("common.close")} onClick={actions.closeDrawer}><XIcon className="size-5" /></Button>
      </header>
      {historyMounted ? <GitHistoryView cwd={cwd} status={status} revision={revision} visible={tab === "history"} sideVisible={treeVisible}
        selected={commit} setSelected={setCommit} onReveal={() => setTreeVisible(true)} /> : null}
      <div className={cn("flex min-h-0 flex-1", tab !== "changes" && "hidden")}>
        <div data-git-diff className="@container flex min-h-0 min-w-0 flex-1 flex-col">
          {file ? (
            <>
              <div className="flex h-8 min-w-0 shrink-0 items-center gap-2 border-b ps-3 pe-1.5">
                <span className="min-w-0 flex-1 truncate text-left font-mono text-xs" dir="rtl" title={file.path}><bdi>{file.path}</bdi></span>
                <DiffLegend />
                {file.status !== "deleted" ? <OpenFileButton cwd={status?.root ?? cwd} path={file.path} /> : null}
              </div>
              <GitReview key={file.path} cwd={cwd} repoRoot={status?.root ?? cwd} file={file} revision={revision} visible={active && tab === "changes"} />
            </>
          ) : status ? <p className="p-6 text-center text-sm text-muted-foreground">{t("changes.clean")}</p> : <Spinner className="mx-auto mt-6" />}
        </div>
        <GitSidePane pane="gitTreeWidth" fallback="clamp(11rem,32%,20rem)" visible={treeVisible}>
          <div className="shrink-0 border-b px-3 py-2 text-xs font-medium">{t("changes.workingTree", { n: files?.length ?? 0 })}</div>
          <div className="min-h-0 flex-1 overflow-auto p-2">
            <ChangedFilesTree files={files} selected={file?.path} onSelect={setSelectedPath} />
          </div>
        </GitSidePane>
      </div>
    </section>
  );
}
