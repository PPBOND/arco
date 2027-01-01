import { TeamCards } from "./TeamCards";
import {
  ArchiveIcon,
  ArchiveRestoreIcon,
  BracesIcon,
  ChevronRightIcon,
  CircleAlertIcon,
  CodeIcon,
  CopyIcon,
  CornerDownRightIcon,
  CornerLeftUpIcon,
  FileSearchIcon,
  FolderGit2Icon,
  FolderOpenIcon,
  GitBranchIcon,
  GitDiffIcon,
  GitForkIcon,
  HandIcon,
  MoreHorizontalIcon,
  PencilIcon,
  PencilOffIcon,
  PinIcon,
  PinOffIcon,
  SquareArrowOutUpRightIcon,
  SquarePenIcon,
  SquareTerminalIcon,
  UnplugIcon,
} from "~/components/icons";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ContentBlock, ThreadSummary } from "~/api/types";
import { useT } from "~/i18n";
import { harnessOf } from "~/lib/agents";
import { basename, tildePath } from "~/lib/format";
import { ownWorktree, parentSession } from "~/lib/childSessions";
import { cn, copyText, isMac } from "~/lib/utils";
import { type OpenThread, actions, hasFullAccess, useFullAccess, useStore } from "~/state/store";
import { rememberAgentOption, usePrefs } from "~/state/prefs";
import { toast } from "~/state/toast";
import { AgentIcon } from "../AgentIcon";
import { useEditedFiles } from "../drawer/ChangesPanel";
import { RightDrawer } from "../RightDrawer";
import { MobileSidebarButton } from "../Shell";
import { isQuickChatFolder, isScratchOrTempPath } from "../sidebar/Sidebar";
import { Button } from "../ui/button";
import { Menu, MenuItem, MenuPopup, MenuSeparator, MenuTrigger, Tip } from "../ui/overlay";
import { WorkingMark } from "../ui/Activity";
import { childInHand } from "~/lib/sidebarPlaces";
import { Badge, Spinner } from "../ui/primitives";
import { RpcFailure } from "~/api/protocol";
import { RefusedNote } from "./ChildOutcome";
import { Composer } from "./Composer";
import { useHistoryOptions } from "./useHistoryOptions";
import { hasModelChoices } from "./historyOptions";
import { RequestItem } from "./Items";
import { SignInCard } from "./NewThread";
import { prepare } from "./OptionPicker";
import { sourceLabel } from "./sourceLabel";
import { SucceededNote, useSuccessor } from "./Takeover";
import { Timeline, isPendingRequest } from "./Timeline";
import { atWork, guidedChild, steerableThread, turnRunning } from "~/lib/turnRunning";

let expandChildrenOnLoad = new URLSearchParams(location.search).get("expand") === "children";

export function ThreadView({ threadId }: { threadId: string }) {
  const t = useT();
  const thread = useStore((s) => s.open[threadId]);
  const summary = useStore((s) => s.threads[threadId] ?? s.open[threadId]?.summary);
  const drawer = useStore((s) => s.rightDrawer);
  const cwd = summary?.cwd;
  const repo = useStore((s) => cwd ? s.gitStatus[cwd]?.isRepo : undefined);
  const gitCwd = cwd && repo !== false ? cwd : undefined;
  const gitOpen = !!gitCwd && drawer?.kind === "changes" && !drawer.turnId;
  const [failure, setFailure] = useState<unknown>(null);
  const [attempt, setAttempt] = useState(0);
  const agent = useStore((s) => s.agents.find((a) => a.id === (summary?.agentId ?? threadId.split(":")[0])));

  const successor = useSuccessor(threadId);
  // Text that is not sent yet stays within reach where the conversation goes on elsewhere.
  const unsent = useStore((s) => {
    const draft = s.drafts[threadId];
    return !!draft && !!(draft.text || draft.attachments.length || draft.reviews.length || draft.replies.length);
  });

  useLayoutEffect(() => {
    let active = true;
    setFailure(null);
    actions.retain(threadId);
    void actions.openThread(threadId).catch((error: unknown) => {
      if (active) setFailure(error ?? true);
    });
    return () => {
      active = false;
      actions.release(threadId, true);
    };
  }, [threadId, attempt]);

  const firstChild = useStore((s) => {
    if (!expandChildrenOnLoad) return undefined;
    for (const item of s.open[threadId]?.items ?? []) if (item.type === "tool_call" && item.childThreadIds[0]) return item.childThreadIds[0];
    return undefined;
  });
  useEffect(() => {
    if (!firstChild || !expandChildrenOnLoad) return;
    expandChildrenOnLoad = false;
    actions.openChildDrawer(firstChild);
  }, [firstChild]);

  return (
    <div className="@container/thread relative flex min-h-0 min-w-0 flex-1">
      <div className={cn("flex min-h-0 min-w-0 flex-1", gitOpen && "@max-[48rem]/thread:flex-col")}>
        <div className={cn(
          "flex min-h-0 min-w-0 flex-1 flex-col",
          drawer && (gitOpen
            ? "@min-[48rem]/thread:[--thread-rail-width:10px] @min-[48rem]/thread:[--thread-rail-end:8px]"
            : "md:[--thread-rail-width:10px] md:[--thread-rail-end:8px]"),
        )}>
          {summary ? <ThreadHeader thread={thread} threadId={threadId} /> : <BareHeader />}
          {failure && !thread ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 px-(--workspace-gutter) text-sm text-muted-foreground">
              {needsAuth(failure) && agent ? (
                <SignInCard agent={agent} onDone={() => setAttempt((n) => n + 1)} />
              ) : (
                <>
                  <span>{t("thread.notFound")}</span>
                  {failure instanceof RpcFailure ? <span className="max-w-lg text-center text-xs">{failure.message}</span> : null}
                  <Button size="sm" variant="outline" onClick={() => setAttempt((n) => n + 1)}>
                    {t("common.retry")}
                  </Button>
                </>
              )}
            </div>
          ) : (
            <>
              <Timeline threadId={threadId} dockRequests isPrimary />
              <div className="flex max-h-[calc(100%_-_var(--workspace-topbar-height))] shrink-0 flex-col px-(--workspace-gutter) pb-[calc(0.75rem+env(safe-area-inset-bottom))]">
                {thread ? (
                  <>
                    <DockedRequests thread={thread} />
                    {successor ? <SucceededNote active={successor.activeMissing ? undefined : successor.active} /> : null}
                    {successor && !unsent && !atWork(summary) ? null : <div className="shrink-0"><ThreadComposer thread={thread} succeeded={!!successor} /></div>}
                  </>
                ) : null}
              </div>
            </>
          )}
        </div>
        <RightDrawer threadId={threadId} gitCwd={gitCwd} gitOpen={gitOpen} />
      </div>
    </div>
  );
}

const rawLogShortcut = isMac ? "⌘⇧L" : "Ctrl+Shift+L";
const changesShortcut = isMac ? "⌘⇧D" : "Ctrl Shift D";

function editable(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) return null;
  if (target.isContentEditable) return target;
  return target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement ? target : null;
}

/** Questions and approvals the agent is waiting on sit above the composer, outside the scroller,
 * so reading back through the thread never hides them. */
export function DockedRequests({ thread, shortcuts = true }: { thread: OpenThread; shortcuts?: boolean }) {
  const pending = useMemo(() => thread.pendingRequests.filter(isPendingRequest), [thread.pendingRequests]);
  const threadId = thread.summary.id;
  const first = pending[0];

  const onKey = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (first?.body.type !== "permission" || event.defaultPrevented || event.nativeEvent.isComposing || event.repeat) return;
    if (editable(event.target) || event.metaKey || event.ctrlKey || event.altKey || !/^[1-9]$/.test(event.key)) return;
    if (!(event.target instanceof Node) || !event.currentTarget.contains(event.target)) return;
    if (document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) return;
    const option = first.body.options[Number(event.key) - 1];
    if (!option) return;
    event.preventDefault();
    void actions.respond(threadId, first.requestId, { type: "selected", optionId: option.id });
  };

  if (pending.length === 0) return null;
  return (
    <div className="mx-auto mb-2 flex min-h-0 max-h-[45vh] w-full max-w-(--chat-content-max-width) flex-col gap-2 overflow-y-auto">
      {pending.map((item, index) => (
        <div key={item.id} data-item-id={item.id} data-docked-request tabIndex={-1} onKeyDown={shortcuts && index === 0 ? onKey : undefined} className="rounded-xl focus-visible:outline-2 focus-visible:outline-ring">
          <RequestItem item={item} threadId={threadId} shortcuts={shortcuts && index === 0} />
        </div>
      ))}
    </div>
  );
}

function BareHeader() {
  return (
    <header className="flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 px-(--workspace-gutter)">
      <MobileSidebarButton />
      <Spinner className="size-3.5 text-muted-foreground" />
    </header>
  );
}

function InlineTitle({ threadId, title, editing, onEditingChange }: { threadId: string; title: string; editing: boolean; onEditingChange: (editing: boolean) => void }) {
  const t = useT();
  const settled = useRef(false);
  useEffect(() => {
    if (editing) settled.current = false;
  }, [editing]);
  const finish = (value: string | null) => {
    if (settled.current) return;
    settled.current = true;
    const next = value?.trim();
    if (next && next !== title) void actions.updateThread(threadId, { title: next });
    onEditingChange(false);
  };
  if (editing) {
    return (
      <input
        autoFocus
        defaultValue={title}
        aria-label={t("thread.renameTitle")}
        data-no-drag
        onFocus={(event) => event.currentTarget.select()}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            finish(event.currentTarget.value);
          } else if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            finish(null);
          }
        }}
        onBlur={(event) => finish(event.currentTarget.value)}
        className="-mx-1 h-6 min-w-0 flex-1 rounded-sm bg-transparent px-1 text-sm font-medium text-foreground outline-none ring-2 ring-ring/40"
      />
    );
  }
  return (
    <h1
      data-no-drag
      onDoubleClick={() => onEditingChange(true)}
      title={t("thread.renameDblClick")}
      className="min-w-0 cursor-default truncate text-sm font-medium text-foreground select-none"
    >
      {title}
    </h1>
  );
}

function SubSessionsPill({ summary }: { summary: ThreadSummary }) {
  const t = useT();
  const threads = useStore((s) => s.threads);
  const children = useMemo(() => Object.values(threads).filter((thread) => thread.parent?.threadId === summary.id), [threads, summary.id]);
  const drawer = useStore((s) => s.rightDrawer);
  const count = Math.max(summary.childCount, children.length);
  if (count === 0) return null;
  const active =
    (drawer?.kind === "children" && drawer.parentId === summary.id) ||
    (drawer?.kind === "child" && children.some((child) => child.id === drawer.threadId));
  // Each of them is named at the step that started it.
  const running = children.some((child) => child.status === "running");
  // The card of a child that needs the user can be far up in the conversation.
  const first = childInHand(children, summary.id);
  const urgent = first?.status === "awaiting_input" ? "status.awaiting_input" : first?.unseenFailureId ? "item.failed" : null;
  const label = [t("thread.subSessions", { n: count }), urgent && t(urgent)].filter(Boolean).join(" · ");
  return (
    <Tip label={label}>
      <Button
        size="sm"
        variant="ghost-muted"
        aria-pressed={active}
        className={cn("h-9 tabular-nums sm:h-8 @max-[30rem]/header:px-1.5", active && "bg-accent text-foreground")}
        aria-label={urgent ? label : undefined}
        onClick={() => {
          if (active) actions.closeDrawer();
          else if (count === 1 && children.length === 1) actions.openChildDrawer(children[0]!.id, summary.id);
          else actions.openChildrenDrawer(summary.id);
        }}
      >
        {urgent === "status.awaiting_input" ? <HandIcon className="size-5 text-warning-foreground" />
          : urgent ? <CircleAlertIcon className="size-5 text-error" />
          : running ? <WorkingMark still className="size-5" /> : <CornerDownRightIcon className="size-5" />}
        {count}
      </Button>
    </Tip>
  );
}

/** The folder of its own that a child works in. A click opens it where the user may do that. */
function WorktreePill({ path, name, opens }: { path: string; name: string; opens: boolean }) {
  const t = useT();
  const label = `${t("worktree.badge")} ${name}`;
  return (
    <Tip label={path}>
      <Button size="sm" variant="ghost-muted" aria-label={label} className={cn("h-9 sm:h-8", !opens && "cursor-default")}
        onClick={opens ? () => void actions.openExternal(path, "folder") : undefined}>
        <FolderGit2Icon className="size-5" />
        <span className="@max-[44rem]/header:hidden">{label}</span>
      </Button>
    </Tip>
  );
}

function ChangesPill({ threadId, cwd }: { threadId: string; cwd: string | null }) {
  const t = useT();
  const status = useStore((s) => (cwd ? s.gitStatus[cwd] : undefined));
  const edited = useEditedFiles(status?.isRepo ? undefined : threadId);
  const active = useStore((s) => s.rightDrawer?.kind === "changes" && !s.rightDrawer.turnId);
  const files = status?.isRepo ? status.files : edited;
  const [additions, deletions] = useMemo(() => {
    let additions = 0;
    let deletions = 0;
    for (const file of files) {
      additions += file.additions ?? 0;
      deletions += file.deletions ?? 0;
    }
    return [additions, deletions];
  }, [files]);
  const count = files.length;
  if (!status?.isRepo && count === 0) return null;
  const label = count === 0 ? t("changes.clean") : t("changes.pill", { n: count });
  return (
    <Tip label={`${label} · ${changesShortcut}`}>
      <Button
        size="sm"
        variant="ghost-muted"
        aria-label={label}
        aria-pressed={active}
        className={cn("h-9 tabular-nums sm:h-8 @max-[30rem]/header:px-1.5", active && "bg-accent text-foreground")}
        onClick={actions.toggleChangesDrawer}
      >
        <GitDiffIcon className="size-5" />
        <span className={cn(count === 0 && "@max-[30rem]/header:hidden")}>{count === 0 ? t("changes.cleanShort") : count}</span>
        {additions + deletions > 0 ? (
          <span className="font-mono text-[11px] max-sm:hidden">
            <span className="text-diff-addition-foreground">+{additions}</span> <span className="text-diff-deletion-foreground">−{deletions}</span>
          </span>
        ) : null}
      </Button>
    </Tip>
  );
}

function OpenMenu({ cwd }: { cwd: string }) {
  const t = useT();
  return (
    <Menu>
      <Tip label={t("open.menu")}>
        <MenuTrigger render={<Button size="icon" variant="ghost" aria-label={t("open.menu")} className="@max-[30rem]/header:hidden" />}>
          <SquareArrowOutUpRightIcon className="size-5" />
        </MenuTrigger>
      </Tip>
      <MenuPopup align="end" className="w-52">
        <OpenItems cwd={cwd} />
      </MenuPopup>
    </Menu>
  );
}

function OpenItems({ cwd }: { cwd: string }) {
  const t = useT();
  return (
    <>
      <MenuItem onClick={() => void actions.openExternal(cwd, "editor")}>
        <CodeIcon />
        {t("open.editor")}
      </MenuItem>
      <MenuItem onClick={() => void actions.openExternal(cwd, "terminal")}>
        <SquareTerminalIcon />
        {t("open.terminal")}
      </MenuItem>
      <MenuItem onClick={() => void actions.openExternal(cwd, "folder")}>
        <FolderOpenIcon />
        {t("open.folder")}
      </MenuItem>
    </>
  );
}

function ThreadHeader({ thread, threadId }: { thread: OpenThread | undefined; threadId: string }) {
  const t = useT();
  const summary = useStore((s) => s.threads[threadId] ?? s.open[threadId]?.summary)!;
  const agent = useStore((s) => s.agents.find((a) => a.id === summary.agentId));
  const home = useStore((s) => s.app?.homeDir);
  const app = useStore((s) => s.app);
  const projects = useStore((s) => s.projects);
  const parentId = parentSession(summary);
  const parent = useStore((s) => (parentId ? s.threads[parentId] : undefined));
  const projectName = useStore((s) => {
    const cwd = summary.cwd?.replace(/[\\/]+$/, "").toLowerCase();
    return cwd ? s.projects.find((project) => project.path.replace(/[\\/]+$/, "").toLowerCase() === cwd)?.name : undefined;
  });
  const opens = useFullAccess();
  const worktree = ownWorktree(summary, parent, app?.dataDir);
  const [editing, setEditing] = useState(false);
  // A narrow header has its secondary actions in the menu. That is drawn outside of the header, where
  // no container query tells the width.
  const controls = useRef<HTMLDivElement>(null);
  const [narrow, setNarrow] = useState(false);
  const cwd = summary.cwd?.trim() ? summary.cwd : null;
  const quickChat = isQuickChatFolder(cwd, projects, app);
  const branch = useStore((s) => (cwd && !quickChat ? s.gitStatus[cwd]?.branch : null));
  const worktrees = useStore((s) => (cwd && !quickChat ? s.worktrees[cwd] : undefined));
  const currentWorktree = worktrees?.isRepo ? worktrees.worktrees.find((w) => w.isCurrent && !w.isMain) : undefined;
  const idle = summary.status === "idle" || summary.status === "error";
  const modelOption = thread?.options.find((option) => option.category === "model");
  const model = (modelOption && prepare(modelOption).find((choice) => choice.value === modelOption.currentValue)?.label) ?? summary.model;
  const source = summary.source !== "arco" ? t("thread.from", { source: sourceLabel(summary, agent?.name, t) }) : null;
  const projectLabel = cwd ? (quickChat ? t("sidebar.quickChats") : (projectName ?? basename(cwd))) : null;

  useEffect(() => {
    if (cwd && !quickChat && idle) {
      void actions.refreshGitStatus(cwd);
      void actions.refreshWorktrees(cwd);
    }
  }, [cwd, quickChat, idle]);

  const where = (
    <span className="flex flex-col gap-0.5 text-xs">
      <span className="flex items-center gap-1.5 font-medium">
        <span>{agent?.name ?? summary.agentId}</span>
        {model ? <span className="text-muted-foreground">· {model}</span> : null}
      </span>
      {branch ? (
        <span className="flex items-center gap-1 text-muted-foreground">
          <GitBranchIcon className="size-3 shrink-0" />
          <span className="font-mono text-[11px]">{branch}</span>
          {currentWorktree ? <span>· {t("worktree.badge")}</span> : null}
        </span>
      ) : null}
      {currentWorktree && worktrees ? (
        <span className="flex items-center gap-1 text-muted-foreground">
          <FolderGit2Icon className="size-3 shrink-0" />
          <span>{t("worktree.mainRepo", { path: tildePath(worktrees.mainRoot, home) })}</span>
        </span>
      ) : null}
      {cwd ? <span className="font-mono text-[11px] break-all text-muted-foreground">{tildePath(cwd, home)}</span> : null}
      {source ? <span className="text-muted-foreground">{source}</span> : null}
    </span>
  );

  return (
    <header className="@container/header flex h-(--workspace-topbar-height) shrink-0 items-center gap-1 px-(--workspace-gutter) sm:gap-2">
      <MobileSidebarButton className="size-9 sm:size-8 [&_svg:not([class*='size-'])]:size-5 sm:[&_svg:not([class*='size-'])]:size-5" />
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <Tip label={where}>
          <button
            type="button"
            aria-label={agent?.name ?? summary.agentId}
            className="inline-flex min-w-0 shrink cursor-default items-center gap-1.5 rounded-sm text-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AgentIcon agentId={summary.agentId} className="size-4.5 shrink-0" />
            {summary.live && !editing ? (
              <span className="size-1.5 shrink-0 rounded-full bg-success" aria-label={t("thread.live")} />
            ) : null}
            {projectLabel ? <span className="max-w-36 truncate @max-[30rem]/header:hidden">{projectLabel}</span> : null}
          </button>
        </Tip>
        {projectLabel ? <ChevronRightIcon className="size-4 shrink-0 text-muted-foreground/45 @max-[30rem]/header:hidden" /> : null}
        {parentId ? (
          <>
            <button
              type="button"
              onClick={() => actions.navigate({ view: "thread", threadId: parentId })}
              className="relative inline-flex min-w-0 max-w-44 shrink cursor-pointer items-center gap-1 rounded-sm text-sm text-muted-foreground hover:text-foreground @max-[30rem]/header:-order-1 @max-[30rem]/header:after:absolute @max-[30rem]/header:after:-inset-2.5"
              title={t("thread.openParent")}
            >
              {parent ? <AgentIcon agentId={parent.agentId} className="size-4.5 shrink-0 @max-[30rem]/header:hidden" /> : null}
              <CornerLeftUpIcon className={cn("size-4.5 shrink-0", parent && "hidden @max-[30rem]/header:block")} />
              <span className="truncate @max-[30rem]/header:hidden">{parent?.title ?? t("thread.parent")}</span>
            </button>
            <ChevronRightIcon className="size-4 shrink-0 text-muted-foreground/45 @max-[30rem]/header:hidden" />
          </>
        ) : null}
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          <InlineTitle threadId={threadId} title={summary.title} editing={editing} onEditingChange={setEditing} />
          {summary.pinned && !editing ? <PinIcon className="size-4 shrink-0 text-muted-foreground/70" aria-label={t("thread.pinned")} /> : null}
        </div>
      </div>
      <div ref={controls} className="flex shrink-0 items-center gap-0.5 sm:gap-1 @max-[30rem]/header:[--narrow:1]">
        {!summary.resumable && !guidedChild(summary) ? (
          <Tip label={t("thread.readOnlyHint", { agent: agent?.name ?? summary.agentId })}>
            <Badge variant="warning">
              <PencilOffIcon className="size-4" />
              <span className="max-sm:hidden">{t("thread.readOnly")}</span>
            </Badge>
          </Tip>
        ) : null}
        {summary.archived ? (
          <Badge variant="secondary">
            <ArchiveIcon className="hidden size-4 @max-[30rem]/header:block" />
            <span className="@max-[30rem]/header:sr-only">{t("sidebar.archived")}</span>
          </Badge>
        ) : null}
        {worktree ? <WorktreePill {...worktree} opens={opens} /> : null}
        {summary.childCount > 0 && <SubSessionsPill summary={summary} />}
        <ChangesPill threadId={threadId} cwd={cwd} />
        {cwd ? (
          <Tip label={t("files.open")}>
            <Button size="icon" variant="ghost" aria-label={t("files.open")} className="@max-[30rem]/header:hidden" onClick={() => actions.openFilesDrawer(cwd)}>
              <FileSearchIcon className="size-5" />
            </Button>
          </Tip>
        ) : null}
        {opens && cwd ? <OpenMenu cwd={cwd} /> : null}
        <Menu onOpenChange={(open) => { if (open) setNarrow(!!getComputedStyle(controls.current!).getPropertyValue("--narrow")); }}>
          <MenuTrigger render={<Button size="icon" variant="ghost" aria-label={t("thread.more")} />}>
            <MoreHorizontalIcon className="size-5" />
          </MenuTrigger>
          <MenuPopup align="end" className="w-64">
            {narrow && (cwd || summary.childCount > 0) ? (
              <>
                {cwd ? (
                  <MenuItem onClick={() => actions.openFilesDrawer(cwd)}>
                    <FileSearchIcon />
                    {t("files.open")}
                  </MenuItem>
                ) : null}
                {opens && cwd ? <OpenItems cwd={cwd} /> : null}
                {summary.childCount > 0 ? (
                  <MenuItem onClick={() => actions.openChildrenDrawer(threadId)}>
                    <CornerDownRightIcon />
                    {t("drawer.children", { n: summary.childCount })}
                  </MenuItem>
                ) : null}
                <MenuSeparator />
              </>
            ) : null}
            <MenuItem onClick={() => setEditing(true)}>
              <PencilIcon />
              {t("thread.rename")}
            </MenuItem>
            <MenuItem onClick={() => void actions.updateThread(threadId, { pinned: !summary.pinned })}>
              {summary.pinned ? <PinOffIcon /> : <PinIcon />}
              {summary.pinned ? t("thread.unpin") : t("thread.pin")}
            </MenuItem>
            <MenuItem
              onClick={() => {
                const next = !summary.archived;
                void actions.updateThread(threadId, { archived: next }).then((ok) => {
                  if (ok && next) {
                    toast.info(t("thread.archivedToast"), {
                      label: t("common.undo"),
                      onClick: () => void actions.updateThread(threadId, { archived: false }),
                    });
                  }
                });
              }}
            >
              {summary.archived ? <ArchiveRestoreIcon /> : <ArchiveIcon />}
              {summary.archived ? t("thread.unarchive") : t("thread.archive")}
            </MenuItem>
            {cwd && !quickChat ? (
              <MenuItem onClick={() => actions.navigate({ view: "new", projectPath: cwd, agentId: null })}>
                <SquarePenIcon />
                <span className="min-w-0 truncate">{t("sidebar.newThreadIn", { name: projectLabel ?? basename(cwd) })}</span>
              </MenuItem>
            ) : null}
            {cwd && (
              <MenuItem onClick={() => actions.navigate({ view: "new", projectPath: cwd, agentId: summary.agentId, parentId: summary.id })}>
                <CornerDownRightIcon />
                {t("thread.newChild")}
              </MenuItem>
            )}
            {agent?.capabilities.fork.whole && summary.resumable ? (
              <MenuItem disabled={!idle} onClick={() => void actions.forkThread(threadId)}>
                <GitForkIcon />
                {t("thread.fork")}
              </MenuItem>
            ) : null}
            <MenuItem onClick={actions.openRawDrawer}>
              <BracesIcon />
              {t("thread.rawLog")}
              <kbd className="ms-auto font-sans text-xs text-muted-foreground">{rawLogShortcut}</kbd>
            </MenuItem>
            {parent ? (
              <MenuItem onClick={() => actions.navigate({ view: "thread", threadId: parent.id })}>
                <CornerLeftUpIcon />
                <span className="min-w-0 truncate">{t("thread.openParent")}</span>
              </MenuItem>
            ) : null}
            <MenuSeparator />
            <MenuItem onClick={() => void copyText(summary.nativeId).then(() => toast.success(t("common.copied")))}>
              <CopyIcon />
              {t("thread.copyId")}
            </MenuItem>
            {cwd ? (
              <MenuItem onClick={() => void copyText(cwd).then(() => toast.success(t("common.copied")))}>
                <CopyIcon />
                {t("open.copyPath")}
              </MenuItem>
            ) : null}
            <MenuItem
              disabled={!summary.live}
              onClick={() => void actions.detach(threadId).then((done) => done && toast.info(t("thread.detached")))}
            >
              <UnplugIcon />
              {t("thread.detach")}
            </MenuItem>
            {cwd || source ? (
              <>
                <MenuSeparator />
                <div className="flex flex-col gap-0.5 px-2 py-1.5 text-xs text-muted-foreground">
                  {source ? <span>{source}</span> : null}
                  {cwd ? <span className="font-mono text-[11px] break-all text-muted-foreground/80">{tildePath(cwd, home)}</span> : null}
                </div>
              </>
            ) : null}
          </MenuPopup>
        </Menu>
      </div>
    </header>
  );
}

function ThreadComposer({ thread, succeeded }: { thread: OpenThread; succeeded: boolean }) {
  const t = useT();
  const summary = useStore((s) => s.threads[thread.summary.id] ?? thread.summary);
  const agent = useStore((s) => s.agents.find((a) => a.id === summary.agentId));
  const app = useStore((s) => s.app);
  const projects = useStore((s) => s.projects);
  const bypassMemoryScope = usePrefs((s) => s.bypassMemoryScope);
  const agentName = agent?.name ?? summary.agentId;
  const running = summary.status === "running" || summary.status === "awaiting_input";
  const working = turnRunning(summary.status, thread.pendingRequests);
  const [signIn, setSignIn] = useState(false);
  const changing = useStore((s) => !!s.changingOptions[summary.id]);
  const sideQuestion = !!agent?.capabilities.sideQuestion && summary.resumable && !thread.commands.some((command) => command.name === "btw");
  const commands = useMemo(
    () => (sideQuestion ? [...thread.commands, { name: "btw", description: t("side.command"), inputHint: null }] : thread.commands),
    [sideQuestion, thread.commands, t],
  );
  const guided = guidedChild(summary);
  const parentId = parentSession(summary);
  // The agent's own child, which only its parent gives work.
  const ownChild = !summary.resumable && !guided && !summary.live && !!parentId && !summary.parent?.delegated && harnessOf(summary.agentId) === "codex";
  const needsSignIn = agent && (signIn || agent.auth.state === "required") && agent.auth.methods.length > 0;
  const canLoad = hasFullAccess(app) && agent?.installed && !agent.error && agent.auth.state !== "required" &&
    !needsSignIn && summary.resumable && !summary.live && !running &&
    (agent.kind !== "acp" || !hasModelChoices(thread.options));
  const { options, leading } = useHistoryOptions(summary, canLoad ? agent : undefined, thread.options);
  const realProjectCwd =
    summary.cwd && !isScratchOrTempPath(summary.cwd) && !isQuickChatFolder(summary.cwd, projects, app) ? summary.cwd : null;
  return (
    <>
    {needsSignIn ? <SignInCard agent={agent} onDone={() => setSignIn(false)} /> : null}
    <TeamCards threadId={summary.id} />
    <RefusedNote thread={summary} className="mx-auto mb-2 w-full max-w-(--chat-content-max-width)" />
    {ownChild ? (
      <section className="mx-auto mb-4 flex w-full max-w-(--chat-content-max-width) flex-col gap-2.5 rounded-xl bg-muted p-3.5">
        <h2 className="flex items-center gap-2 text-sm font-medium">
          <CornerDownRightIcon className="size-4 text-muted-foreground" />
          {t(summary.parentLed ? "child.done" : "composer.readOnly")}
        </h2>
        <p className="text-sm text-muted-foreground">{t("child.doneHint")}</p>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" onClick={() => actions.navigate({ view: "thread", threadId: parentId })}>{t("thread.openParent")}</Button>
          {agent?.capabilities.fork.whole ? <Button size="sm" variant="outline" onClick={() => void actions.forkThread(summary.id)}>{t("child.copy")}</Button> : null}
        </div>
      </section>
    ) : (
    <Composer
      draftKey={summary.id}
      agentName={agentName}
      cwd={summary.cwd}
      leading={leading}
      options={options}
      changingOption={changing}
      sendBlocked={succeeded ? t("past.viewOnly") : changing ? t("common.loading") : null}
      commands={commands}
      queue={thread.queue}
      onCancelQueued={(queueId) => void actions.cancelQueued(summary.id, queueId)}
      onEditQueued={(entry) => actions.editQueued(summary.id, entry)}
      onSteerQueued={(running ? steerableThread(summary) && working && agent && (agent.capabilities.midTurnInput || !thread.pendingRequests.length) : summary.resumable)
        ? (queueId, stopAndSend) => actions.steerQueued(summary.id, queueId, stopAndSend) : undefined}
      onOptionChange={(optionId, value) => {
        const option = options.find((entry) => entry.id === optionId);
        void actions.setOption(summary.id, optionId, value).then((applied) => {
          if (!option || !applied || option.category === "mode") return;
          const activeModel =
            option.category === "model" ? value : options.find((entry) => entry.category === "model")?.currentValue;
          rememberAgentOption(summary.agentId, realProjectCwd, option, value, undefined, activeModel, bypassMemoryScope);
        });
      }}
      onSubmit={async (content, mode) => {
        const question = sideQuestion ? sideQuestionOf(content) : null;
        if (question !== null) {
          if (content.some((block) => block.type === "image")) throw new Error(t("side.textOnly"));
          actions.openSideDrawer();
          if (question) actions.askSide(summary.id, question);
          return;
        }
        await actions.send(summary.id, content, mode).catch((error: unknown) => {
          if (needsAuth(error)) setSignIn(true);
          throw error;
        });
      }}
      onStop={() => void actions.interrupt(summary.id)}
      running={running}
      answered={!!summary.afterAnswer}
      midTurnInput={(guided || (steerableThread(summary) && working)) && agent?.capabilities.midTurnInput}
      imageInput={!guided && (agent?.capabilities.imageInput ?? false)}
      wordsOnly={guided}
      alone={!!summary.parent || !summary.cwd}
      readOnly={!summary.resumable && !guided}
      placeholder={t(guided ? "composer.guideChild" : summary.resumable ? "composer.placeholder" : "composer.readOnly", { agent: agentName })}
      usage={thread.usage}
      agent={agent}
      autoFocus
    />
    )}
    </>
  );
}

/** The question behind `/btw`, or null for any other message. */
function sideQuestionOf(content: ContentBlock[]) {
  const text = content.find((block) => block.type === "text")?.text ?? "";
  return /^\/btw(?=\s|$)\s*([\s\S]*)$/.exec(text.trim())?.[1] ?? null;
}

function needsAuth(error: unknown) {
  return error instanceof RpcFailure && (error.code === "auth_required" || /authenticat/i.test(error.message));
}
