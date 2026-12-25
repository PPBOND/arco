import { ArchiveIcon, ArchiveRestoreIcon, ArrowLeftIcon, ChevronRightIcon, CornerDownRightIcon, ExternalLinkIcon, FolderGit2Icon, XIcon } from "~/components/icons";
import { type CSSProperties, useEffect, useMemo, useState } from "react";
import type { ItemOf, ThreadSummary } from "~/api/types";
import { useT } from "~/i18n";
import { arrangeChildren, ownWorktree } from "~/lib/childSessions";
import { relativeTime } from "~/lib/format";
import { stoppable } from "~/lib/turnRunning";
import { cn } from "~/lib/utils";
import { DRAWER_MIN, WORKSPACE_CHAT_MIN, clampDrawerWidth, setDrawerWidth, setWorkspaceChatWidth, usePrefs } from "~/state/prefs";
import { actions, useStore } from "~/state/store";
import { errorMessage } from "~/state/toast";
import { AgentIcon } from "./AgentIcon";
import { PaneResizeHandle } from "./PaneResizeHandle";
import { ChildOutcome, RefusedNote, callOfChild } from "./chat/ChildOutcome";
import { childTaskTitle } from "./chat/childActivity";
import { Timeline } from "./chat/Timeline";
import { ChangesPanel } from "./drawer/ChangesPanel";
import { FilesPanel } from "./drawer/FilesPanel";
import { GitChangesWorkspace } from "./drawer/GitChangesWorkspace";
import { PreviewPanel } from "./drawer/PreviewPanel";
import { SidePanel } from "./drawer/SidePanel";
import { useMediaQuery, useNow } from "./hooks";
import { RawLogPanel } from "./RawLogPanel";
import { Button } from "./ui/button";
import { Tip } from "./ui/overlay";
import { Spinner, StopMark } from "./ui/primitives";

const MAX_VIEWPORT_SHARE = 0.72;

function maxWidth() {
  return Math.max(DRAWER_MIN, Math.floor(window.innerWidth * MAX_VIEWPORT_SHARE));
}

/** The single right-side inspector slot. Each drawer kind renders its own header and body. */
export function RightDrawer({ threadId, gitCwd, gitOpen }: { threadId: string; gitCwd: string | undefined; gitOpen: boolean }) {
  const drawer = useStore((s) => s.rightDrawer);
  const saved = usePrefs((s) => s.drawerWidth);
  const chatWidth = usePrefs((s) => s.workspaceChatWidth);
  const desktop = useMediaQuery("(min-width: 48rem)");
  const [gitMounted, setGitMounted] = useState(false);
  useEffect(() => { if (gitOpen) setGitMounted(true); }, [gitOpen]);
  const keepGit = !!gitCwd && (gitMounted || gitOpen);
  if (!drawer && !keepGit) return null;

  // Beside files, diffs and Git the conversation shrinks to half the width it shows at (its column
  // capped by the chat width setting) and the view takes the rest; closing the view gives it back.
  const workspace = gitOpen || drawer?.kind === "preview" || drawer?.kind === "changes" || (drawer?.kind === "files" && !!drawer.file);
  const chat = chatWidth === null
    ? `max(${WORKSPACE_CHAT_MIN}px, min(100%, var(--chat-content-max-width)) / 2)`
    : `${chatWidth}px`;
  const workspaceWidth = `max(${DRAWER_MIN}px, 100% - ${chat})`;
  const size = gitOpen
    ? { "--git-drawer-width": workspaceWidth } as CSSProperties
    : !desktop ? undefined
    : workspace ? { width: workspaceWidth }
    : { width: saved, maxWidth: `max(${DRAWER_MIN}px, ${MAX_VIEWPORT_SHARE * 100}vw)` };

  return (
    <>
      {drawer && !gitOpen ? <div className="fixed inset-0 z-40 bg-black/40 md:hidden" aria-hidden onClick={actions.closeDrawer} /> : null}
      <aside
        data-right-drawer={drawer?.kind === "files" && drawer.file ? "preview" : drawer?.kind}
        style={size}
        className={cn(
          "min-h-0 min-w-0 flex-col bg-background",
          !drawer ? "hidden" : gitOpen
            ? "relative flex shrink-0 @min-[48rem]/thread:w-(--git-drawer-width) @min-[48rem]/thread:border-l @min-[48rem]/thread:pl-px @max-[48rem]/thread:h-[42%] @max-[48rem]/thread:border-t"
            : "fixed inset-y-0 right-0 z-40 flex w-[min(100vw,32rem)] animate-drawer-in border-l pt-[env(safe-area-inset-top)] shadow-xl md:relative md:inset-auto md:z-auto md:shrink-0 md:pt-0 md:pl-px md:shadow-none",
        )}
      >
        {drawer ? <PaneResizeHandle
          side="right"
          className={cn(
            "left-0 z-10 w-1.5 hover:bg-transparent after:pointer-events-none after:absolute after:top-1/2 after:left-0 after:h-8 after:w-px after:-translate-y-1/2 after:rounded-full after:bg-muted-foreground/40 hover:after:bg-ring",
            gitOpen && "@max-[48rem]/thread:hidden!",
          )}
          resolveWidth={(width, containerWidth) => workspace
            ? Math.max(DRAWER_MIN, Math.min(containerWidth - WORKSPACE_CHAT_MIN, Math.round(width)))
            : Math.min(maxWidth(), clampDrawerWidth(width))}
          onResize={(width, containerWidth) => workspace ? setWorkspaceChatWidth(containerWidth - width) : setDrawerWidth(width)}
          onReset={() => workspace ? setWorkspaceChatWidth(null) : setDrawerWidth(480)}
        /> : null}
        {keepGit ? <GitChangesWorkspace key={gitCwd} cwd={gitCwd} active={gitOpen} initialPath={gitOpen && drawer?.kind === "changes" ? drawer.path : undefined} /> : null}
        {!drawer || gitOpen ? null : drawer.kind === "raw" ? (
          <RawLogPanel threadId={threadId} />
        ) : drawer.kind === "changes" ? (
          <ChangesPanel key={JSON.stringify([threadId, drawer.turnId, drawer.path])} threadId={threadId} turnId={drawer.turnId} path={drawer.path} />
        ) : drawer.kind === "files" ? (
          <FilesPanel key={drawer.cwd} cwd={drawer.cwd} focus={drawer.focus} file={drawer.file} />
        ) : drawer.kind === "children" ? (
          <ChildSessionsList key={drawer.parentId} parentId={drawer.parentId} />
        ) : drawer.kind === "preview" ? (
          <PreviewPanel key={`${drawer.cwd}\n${drawer.path}`} cwd={drawer.cwd} path={drawer.path} line={drawer.line} />
        ) : drawer.kind === "side" ? (
          <SidePanel key={threadId} threadId={threadId} />
        ) : (
          <ChildSessionPeek key={drawer.threadId} threadId={drawer.threadId} fromParentId={drawer.fromParentId} launchParentId={drawer.launchParentId} />
        )}
      </aside>
    </>
  );
}

function ChildSessionsList({ parentId }: { parentId: string }) {
  const t = useT();
  const now = useNow(30_000);
  const threads = useStore((s) => s.threads);
  const parent = useStore((s) => s.threads[parentId] ?? s.open[parentId]?.summary);
  const items = useStore((s) => s.open[parentId]?.items);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const epoch = useStore((s) => s.catalogEpoch);
  const [unfolded, setUnfolded] = useState(unfoldedParent === parentId);
  const children = useMemo(() => Object.values(threads).filter((thread) => thread.parent?.threadId === parentId), [threads, parentId]);
  const { kept, archived } = useMemo(() => arrangeChildren(children), [children]);
  const calls = useMemo(() => {
    const byChild = new Map<string, NonNullable<ReturnType<typeof callOfChild>>>();
    for (const item of items ?? []) {
      if (item.type !== "tool_call") continue;
      for (const childId of item.childThreadIds) byChild.set(childId, item);
    }
    return byChild;
  }, [items]);

  useEffect(() => {
    let current = true;
    setLoading(true);
    setError("");
    actions
      .fetchChildren(parentId)
      .catch((e: unknown) => { if (current) setError(errorMessage(e)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [parentId, attempt, epoch]);

  return (
    <>
      <div className="flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 border-b ps-4 pe-2">
        <CornerDownRightIcon className="size-4 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1 truncate text-sm font-medium">
          {t("drawer.children", { n: Math.max(children.length, parent?.childCount ?? 0) })}
        </span>
        {loading ? <Spinner className="size-3.5 shrink-0 text-muted-foreground" /> : null}
        <Tip label={t("common.close")}>
          <Button size="icon-sm" variant="ghost" aria-label={t("common.close")} onClick={actions.closeDrawer}>
            <XIcon />
          </Button>
        </Tip>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-2">
        {error && <div role="alert" className="flex items-center gap-2 px-2 py-3 text-sm text-error">
          <span className="min-w-0 flex-1 wrap-anywhere">{error}</span>
          <Button size="sm" variant="ghost" onClick={() => setAttempt((n) => n + 1)}>{t("common.retry")}</Button>
        </div>}
        {children.length === 0 && !loading && !error ? <p className="px-2 py-6 text-center text-sm text-muted-foreground">{t("drawer.noChildren")}</p> : null}
        {kept.map((child) => <ChildRow key={child.id} child={child} parent={parent} parentId={parentId} call={calls.get(child.id)} now={now} />)}
        {archived.length > 0 ? (
          <button
            type="button"
            aria-expanded={unfolded}
            onClick={() => {
              unfoldedParent = unfolded ? null : parentId;
              setUnfolded(!unfolded);
            }}
            className="flex h-8.5 w-full cursor-pointer items-center gap-2.5 rounded-md px-2 text-left text-xs text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            <ChevronRightIcon className={cn("size-4 shrink-0 transition-transform", unfolded && "rotate-90")} />
            {t("sidebar.archived")} {archived.length}
          </button>
        ) : null}
        {unfolded ? archived.map((child) => <ChildRow key={child.id} child={child} parent={parent} parentId={parentId} call={calls.get(child.id)} now={now} />) : null}
      </div>
    </>
  );
}

/** The conversation whose archived children the list shows, also after a look at one of them. */
let unfoldedParent: string | null = null;

function ChildRow({ child, parent, parentId, call, now }: {
  child: ThreadSummary; parent: ThreadSummary | undefined; parentId: string; call: ItemOf<"tool_call"> | undefined; now: number;
}) {
  const t = useT();
  const dataDir = useStore((s) => s.app?.dataDir);
  const worktree = ownWorktree(child, parent, dataDir);
  const title = childTaskTitle(child, call);
  const stops = stoppable(child);
  const action = stops ? t("item.stopChild") : child.archived ? t("thread.unarchive") : t("thread.archive");
  return (
    <div className="flex min-w-0 items-center gap-0.5">
      <button
        type="button"
        onClick={() => actions.openChildDrawer(child.id, parentId)}
        className="flex h-10 min-w-0 flex-1 cursor-pointer items-center gap-2.5 rounded-md px-2 text-left outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >
        <AgentIcon agentId={child.agentId} className="size-4 shrink-0" />
        <span className="min-w-0 flex-1 truncate text-sm" title={title}>{title}</span>
        {child.parent && !child.parent.callId ? (
          <span className="shrink-0 text-2xs text-muted-foreground/80">
            {child.parent.delegated ? t("drawer.child") : t(`drawer.link.${child.parent.confidence}`)}
          </span>
        ) : null}
        {worktree ? <span title={worktree.path} className="shrink-0 text-muted-foreground"><FolderGit2Icon className="size-3.5" aria-label={t("worktree.badge")} /></span> : null}
        <ChildOutcome
          parentId={parentId}
          childId={child.id}
          child={child}
          call={call}
          callRunning={call?.status === "in_progress" && !!parent && (parent.live || parent.status !== "idle")}
        />
        <span className="w-13 shrink-0 truncate text-right text-xs tabular-nums text-muted-foreground">{relativeTime(child.updatedAt, t, now)}</span>
      </button>
      <Tip label={action}>
        <Button
          size="icon-sm"
          variant="ghost-muted"
          aria-label={`${action} · ${title}`}
          onClick={() => void (stops ? actions.interrupt(child.id) : actions.updateThread(child.id, { archived: !child.archived }))}
        >
          {stops ? <StopMark /> : child.archived ? <ArchiveRestoreIcon className="size-4" /> : <ArchiveIcon className="size-4" />}
        </Button>
      </Tip>
    </div>
  );
}

function ChildSessionPeek({ threadId, fromParentId, launchParentId }: { threadId: string; fromParentId?: string; launchParentId?: string }) {
  const t = useT();
  const summary = useStore((s) => s.threads[threadId] ?? s.open[threadId]?.summary);
  const options = useStore((s) => s.open[threadId]?.options);
  const inference = options?.filter((o) => (o.category === "model" || o.category === "thought_level") && o.currentValue)
    .map((o) => o.choices.find((c) => c.value === o.currentValue)?.name ?? o.currentValue).join(" · ");
  const agentId = summary?.agentId ?? threadId.split(":")[0]!;
  const parentId = summary?.parent?.threadId ?? launchParentId ?? fromParentId ?? "";
  const parent = useStore((s) => s.threads[parentId] ?? s.open[parentId]?.summary);
  const items = useStore((s) => s.open[parentId]?.items);
  const call = useMemo(() => items && callOfChild(items, threadId), [items, threadId]);
  const title = childTaskTitle(summary, call) || t("drawer.child");

  useEffect(() => {
    if (!launchParentId || launchParentId !== parentId || parentId === threadId) return;
    actions.retain(parentId);
    return () => actions.release(parentId);
  }, [launchParentId, parentId, threadId]);

  useEffect(() => {
    actions.retain(threadId);
    return () => actions.release(threadId);
  }, [threadId]);

  return (
    <>
      <div className="flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 border-b ps-2 pe-2">
        {fromParentId ? (
          <Tip label={t("drawer.backToList")}>
            <Button size="icon-sm" variant="ghost" aria-label={t("drawer.backToList")} onClick={() => actions.openChildrenDrawer(fromParentId)}>
              <ArrowLeftIcon />
            </Button>
          </Tip>
        ) : (
          <span className="w-2" />
        )}
        <AgentIcon agentId={agentId} className="size-4" />
        <span className="min-w-0 flex-1 truncate text-sm font-medium" title={title}>
          {title}
        </span>
        {inference && <span className="max-w-[42%] truncate text-xs text-muted-foreground" title={inference}>{inference}</span>}
        <ChildOutcome parentId={parentId} childId={threadId} child={summary} call={call}
          callRunning={call?.status === "in_progress" && !!parent && (parent.live || parent.status === "running" || parent.status === "awaiting_input")} />
        <Button
          size="xs"
          variant="ghost-muted"
          onClick={() => {
            actions.closeDrawer();
            actions.navigate({ view: "thread", threadId });
          }}
        >
          <ExternalLinkIcon />
          <span className="max-sm:hidden">{t("drawer.openFull")}</span>
        </Button>
        <Tip label={t("common.close")}>
          <Button size="icon-sm" variant="ghost" aria-label={t("common.close")} onClick={actions.closeDrawer}>
            <XIcon />
          </Button>
        </Tip>
      </div>
      <RefusedNote thread={summary} className="m-2" />
      <Timeline threadId={threadId} />
    </>
  );
}
