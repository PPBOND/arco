import { WorkflowSidebarSection } from "~/components/workflow/WorkflowSidebar";
import {
  ArchiveIcon,
  ArchiveRestoreIcon,
  ArrowUpCircleIcon,
  BracesIcon,
  CheckCheckIcon,
  ChevronDownIcon,
  CircleAlertIcon,
  CircleHelpIcon,
  CodeIcon,
  CopyIcon,
  CornerDownRightIcon,
  EyeIcon,
  EyeOffIcon,
  FolderIcon,
  FolderMinusIcon,
  FolderOpenIcon,
  FolderPlusIcon,
  FolderXIcon,
  ListFilterIcon,
  MoreHorizontalIcon,
  PanelLeftCloseIcon,
  PencilIcon,
  PinIcon,
  PinOffIcon,
  SearchIcon,
  SettingsIcon,
  PlusIcon,
  SquarePenIcon,
  SquareTerminalIcon,
  Trash2Icon,
  UnplugIcon,
  XIcon,
} from "~/components/icons";
import { createContext, memo, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { AppInfo, Project, ThreadSummary } from "~/api/types";
import { useT } from "~/i18n";
import { normalizePathKey as normalize, relativeTime } from "~/lib/format";
import { childrenBelow, parentSession } from "~/lib/childSessions";
import { type Above, alwaysListed, busyParents, hasUnseenFailure, isCatalogStub, isRunning, liftThreads, shortList } from "~/lib/sidebarPlaces";
import { cn, copyText, isMac } from "~/lib/utils";
import { RpcFailure } from "~/api/protocol";
import { type SidebarScope, setSidebarGroupOpen, setSidebarScope, THREAD_SOURCES, usePrefs } from "~/state/prefs";
import { actions, hiddenProjectKeys, needsThreadAttention, useFullAccess, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { AgentIcon } from "../AgentIcon";
import { UsageOverviewButton } from "../chat/RateLimits";
import { FolderBrowser } from "../FolderBrowser";
import { useNow } from "../hooks";
import { ProjectIcon } from "../ProjectIcon";
import { RenameDialog } from "../RenameDialog";
import { DeleteThreadDialog } from "./DeleteThreadDialog";
import { useSteadyClicks } from "./steadyClicks";
import { preloadSettingsView } from "../settings/SettingsRoute";
import { Button } from "../ui/button";
import {
  ContextMenu,
  Dialog,
  DialogDescription,
  DialogPopup,
  DialogTitle,
  Menu,
  MenuCheckboxItem,
  MenuGroupLabel,
  MenuItem,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSeparator,
  MenuTrigger,
  Tip,
} from "../ui/overlay";
import { WorkingMark } from "../ui/Activity";
import { Spinner } from "../ui/primitives";
import { ArcoMark } from "../ArcoMark";

const PAGE = 5;
const QUICK_KEY = "\u0000quick";
const FINISHED_KEY = "\u0000finished";
const ARCHIVED_KEY = "\u0000archived";

const rowBase =
  "group/sidebar-row relative flex w-full cursor-pointer select-none items-center gap-2.5 overflow-hidden rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

/** Where the icon of a conversation starts: in the first column, or below the name of its project.
 * A child session stands 22 px further in than its parent, past the line from there. */
const threadIndent = (nested?: boolean, child?: boolean) => (nested ? 36 : 10) + (child ? 22 : 0);

/** The line from the parent's icon to a child session. It turns and ends at the last one. */
function BranchLine({ nested, last }: { nested?: boolean; last: boolean }) {
  return (
    <svg
      aria-hidden
      width="9"
      height={ROW_HEIGHT.thread}
      fill="none"
      stroke="currentColor"
      className="pointer-events-none absolute top-0 text-sidebar-foreground/20"
      style={{ left: threadIndent(nested) + 7 }}
    >
      <path d={last ? "M.5 0v14.5q0 4 4 4H9" : `M.5 0v${ROW_HEIGHT.thread}M.5 18.5H9`} />
    </svg>
  );
}

function UnreadDot() {
  const t = useT();
  return <span className="size-1.5 rounded-full bg-info" aria-label={t("sidebar.unread")} />;
}

/** Something works here. Each conversation has one row, and so one mark that moves. */
function RunningMark() {
  const t = useT();
  return <span title={t("status.running")} className="inline-flex shrink-0"><WorkingMark className="-m-0.5 size-5" /></span>;
}

function StatusLabel({ thread, childWorks, iconOnly }: { thread: ThreadSummary; childWorks?: boolean; iconOnly?: boolean }) {
  const t = useT();
  const unread = useStore((s) => !!s.unreadCompleted[thread.id]);
  const status =
    thread.status === "awaiting_input"
      ? { label: t("status.awaiting_input"), Icon: CircleHelpIcon, className: "text-warning-foreground" }
      : hasUnseenFailure(thread)
        ? { label: t("status.error"), Icon: CircleAlertIcon, className: "text-error-foreground" }
        : null;
  // Once it has answered, only a hook of the user still runs.
  if (!status) return isRunning(thread) || childWorks ? <RunningMark /> : unread ? <UnreadDot /> : null;
  const { label } = status;
  return (
    <span className={cn("inline-flex items-center gap-1 text-xs font-medium", status.className)} title={iconOnly ? label : undefined}>
      <status.Icon className={iconOnly ? "size-3.5" : "size-3"} aria-label={iconOnly ? label : undefined} />
      {iconOnly ? null : label}
    </span>
  );
}

const ROW_HEIGHT = { project: 34, thread: 37, more: 29, empty: 29, loadall: 37, section: 40, heading: 32, subgroup: 30 } as const;

type Heading = Above | "pinned" | "quick" | "projects";

type SidebarRow =
  | { kind: "project"; key: string; project: Pick<Project, "path" | "name" | "exists" | "pinned" | "hidden">; suffix?: string; count: number; archivable: number; collapsed: boolean; attention: string | null; running: boolean }
  | { kind: "thread"; key: string; thread: ThreadSummary; context?: string; childrenOpen?: boolean; childWorks?: boolean; parentId?: string; nested?: boolean; below?: "more" | "last" }
  | { kind: "more"; key: string; path: string; hidden: number; remote: number; expanded: boolean; flat?: boolean }
  | { kind: "section"; key: string; group: SectionGroup; count: number; open: boolean }
  | { kind: "subgroup"; key: string; group: string; count: number; open: boolean }
  | { kind: "heading"; key: string; heading: Heading; count: number }
  | { kind: "loadall"; key: string }
  /** Below a conversation it says whether that one stands in a project. */
  | { kind: "empty"; key: string; text: string; nested?: boolean };

type SectionGroup = "older" | "missing" | "archived";

const DAY = 86_400_000;

/** Throwaway checkouts and temp folders: kept out of the main list unless something is happening there.
 * Worktrees Arco creates for a new thread (`.arco/worktrees/<id>/<repo>`) are real workspaces. */
export function isScratchOrTempPath(path: string) {
  const p = path.replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  const base = p.split("/").at(-1) ?? "";
  if (base.startsWith("tmp.") || base.startsWith("scratch-") || base.startsWith("temp-")) return true;
  return (
    /(^|\/)\.orchestra(\/|$)/.test(p) ||
    /(^|\/)\.arco(\/(?!worktrees\/)|$)/.test(p) ||
    /(^|\/)temp(\/|$)/.test(p) ||
    /^(\/private)?\/tmp(\/|$)/.test(p) ||
    /^\/var\/folders\//.test(p)
  );
}

const QUICK_CHAT_PATHS = [
  /(?:^|[\\/])Documents[\\/]Codex[\\/]\d{4}-\d{2}-\d{2}(?:[\\/]|$)/i,
  /(?:^|[\\/])\.codex[\\/]worktrees[\\/]/i,
  /(?:^|[\\/])Claude-Data[\\/].*[\\/]scratch-workspaces[\\/]/i,
  /(?:^|[\\/])\.arco[\\/]scratch(?:[\\/]|$)/i,
];

/** Folders an agent's desktop app or Arco creates for a one-off quick chat, and the home folder
 * agents fall back to when no project was chosen. */
function isQuickChatPath(path: string | null, app?: Pick<AppInfo, "dataDir" | "homeDir"> | null) {
  if (!path || !path.trim()) return true;
  if (QUICK_CHAT_PATHS.some((pattern) => pattern.test(path))) return true;
  if (app && normalize(path) === normalize(app.homeDir)) return true;
  if (app?.dataDir) {
    const clean = (value: string) => value.replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
    const scratch = `${clean(app.dataDir)}/scratch`;
    const target = clean(path);
    if (target === scratch || target.startsWith(`${scratch}/`)) return true;
  }
  return false;
}

/** Threads in quick chat folders are listed flat under Quick chats instead of as one-thread
 * projects, unless the user pinned, hid or added that folder, which keeps it a project. */
export function isQuickChatFolder(
  path: string | null,
  projects: readonly Pick<Project, "path" | "pinned" | "hidden" | "added">[],
  app?: Pick<AppInfo, "dataDir" | "homeDir"> | null,
) {
  if (!isQuickChatPath(path, app)) return false;
  const key = normalize(path);
  return !projects.some((project) => (project.pinned || project.hidden || project.added) && normalize(project.path) === key);
}

function basename(path: string | null) {
  return (path ?? "").split(/[\\/]/).filter(Boolean).at(-1) ?? "";
}

function byPinThenRecent(a: ThreadSummary, b: ThreadSummary) {
  return Number(b.pinned) - Number(a.pinned) || b.updatedAt - a.updatedAt;
}

const ThreadMenuContext = createContext({
  rename: (_thread: ThreadSummary) => {},
  deleteThread: (_thread: ThreadSummary) => {},
});

function toggleThreadArchive(thread: ThreadSummary, t: ReturnType<typeof useT>) {
  const next = !thread.archived;
  const wasUnread = next && !!useStore.getState().unreadCompleted[thread.id];
  void actions.updateThread(thread.id, { archived: next }).then((ok) => {
    if (ok && next) {
      toast.info(t("thread.archivedToast"), {
        label: t("common.undo"),
        onClick: () =>
          void actions.updateThread(thread.id, { archived: false }).then((restored) => {
            if (restored && wasUnread) actions.restoreUnread(thread.id);
          }),
      });
    }
  });
}
function copy(text: string, t: ReturnType<typeof useT>) {
  void copyText(text).then((ok) => (ok ? toast.success(t("common.copied")) : undefined));
}

function ThreadMenuItems({ thread }: { thread: ThreadSummary }) {
  const t = useT();
  const local = useFullAccess();
  const app = useStore((s) => s.app);
  const { rename, deleteThread } = useContext(ThreadMenuContext);
  const cwd = thread.cwd?.trim() ? thread.cwd : null;
  const projects = useStore((s) => s.projects);
  const quick = isQuickChatFolder(cwd, projects, app);
  const failureId = hasUnseenFailure(thread) ? thread.unseenFailureId : null;
  return (
    <>
      {failureId ? (
        <MenuItem onClick={() => void actions.acknowledgeFailure(thread.id, failureId)}>
          <CheckCheckIcon />
          {t("thread.acknowledgeFailure")}
        </MenuItem>
      ) : null}
      <MenuItem onClick={() => rename(thread)}>
        <PencilIcon />
        {t("thread.rename")}
      </MenuItem>
      <MenuItem onClick={() => void actions.updateThread(thread.id, { pinned: !thread.pinned })}>
        {thread.pinned ? <PinOffIcon /> : <PinIcon />}
        {thread.pinned ? t("thread.unpin") : t("thread.pin")}
      </MenuItem>
      <MenuItem onClick={() => toggleThreadArchive(thread, t)}>
        {thread.archived ? <ArchiveRestoreIcon /> : <ArchiveIcon />}
        {thread.archived ? t("thread.unarchive") : t("thread.archive")}
      </MenuItem>
      {cwd && (!quick || local) ? (
        <>
          <MenuSeparator />
          {!quick ? (
            <MenuItem onClick={() => actions.navigate({ view: "new", projectPath: cwd, agentId: thread.agentId })}>
              <SquarePenIcon />
              <span className="min-w-0 truncate">{t("sidebar.newThreadIn", { name: basename(cwd) })}</span>
            </MenuItem>
          ) : null}
          {local ? (
            <MenuItem onClick={() => void actions.openExternal(cwd, "folder")}>
              <FolderOpenIcon />
              {t("open.folder")}
            </MenuItem>
          ) : null}
        </>
      ) : null}
      <MenuSeparator />
      <MenuItem onClick={() => copy(thread.nativeId, t)}>
        <CopyIcon />
        {t("thread.copyId")}
      </MenuItem>
      {cwd ? (
        <MenuItem onClick={() => copy(cwd, t)}>
          <CopyIcon />
          {t("open.copyPath")}
        </MenuItem>
      ) : null}
      <MenuItem
        onClick={() => {
          actions.navigate({ view: "thread", threadId: thread.id });
          actions.openRawDrawer();
        }}
      >
        <BracesIcon />
        {t("thread.rawLog")}
      </MenuItem>
      {thread.live ? (
        <MenuItem onClick={() => void actions.detach(thread.id).then((done) => done && toast.info(t("thread.detached")))}>
          <UnplugIcon />
          {t("thread.detach")}
        </MenuItem>
      ) : null}
      <MenuSeparator />
      <MenuItem
        destructive
        disabled={thread.status === "running" || thread.status === "awaiting_input"}
        onClick={() => deleteThread(thread)}
      >
        <Trash2Icon />
        {t("thread.delete")}
      </MenuItem>
    </>
  );
}

const ThreadRow = memo(function ThreadRow({
  thread,
  active,
  now,
  context,
  childrenOpen,
  childWorks,
  onToggleChildren,
  parentId,
  nested,
  child,
}: {
  thread: ThreadSummary;
  active: boolean;
  now: number;
  context?: string;
  childrenOpen?: boolean;
  /** A session that this row stands for works. */
  childWorks?: boolean;
  onToggleChildren?: (threadId: string) => void;
  /** Set for a linked child: opening it shows the parent with the child in the drawer. */
  parentId?: string;
  /** Whether it stands in a project. */
  nested?: boolean;
  /** Whether it stands below its parent. */
  child?: boolean;
}) {
  const t = useT();
  const busy = needsThreadAttention(thread) || !!childWorks;
  const unread = useStore((s) => !!s.unreadCompleted[thread.id]);
  const toggle = (event: React.SyntheticEvent) => {
    event.preventDefault();
    event.stopPropagation();
    onToggleChildren?.(thread.id);
  };
  return (
    <ContextMenu content={() => <ThreadMenuItems thread={thread} />}>
      <button
        type="button"
        aria-current={active ? "page" : undefined}
        onClick={() => {
          if (!parentId || thread.parent?.delegated) {
            actions.navigate({ view: "thread", threadId: thread.id });
            return;
          }
          actions.navigate({ view: "thread", threadId: parentId });
          actions.openChildDrawer(thread.id, parentId);
        }}
        title={context ? `${thread.title} · ${parentId ? context : (thread.cwd ?? context)}` : undefined}
        style={{ paddingInlineStart: threadIndent(nested, child) }}
        className={cn(
          rowBase,
          "h-9 pe-2.5",
          active
            ? "bg-sidebar-row-active text-sidebar-foreground ring-1 ring-foreground/6 ring-inset light:shadow-[0_1px_5px_rgb(20_24_43/6%)]"
            : "text-sidebar-foreground hover:bg-sidebar-row-hover data-popup-open:bg-sidebar-row-hover",
        )}
      >
        {parentId && !context && !child ? <CornerDownRightIcon className="size-3 shrink-0 text-sidebar-muted-foreground/60" /> : null}
        <span
          className={cn(
            "flex shrink-0 items-center transition-opacity",
            !active && !busy && !unread && "opacity-60 group-focus-within/sidebar-row:opacity-100 group-hover/sidebar-row:opacity-100",
          )}
        >
          <AgentIcon agentId={thread.agentId} className="size-4" />
        </span>
        <span
          className={cn(
            "min-w-0 flex-1 truncate text-start text-sm",
            active || busy || unread ? "font-medium text-sidebar-foreground" : "text-sidebar-foreground/80 group-hover/sidebar-row:text-sidebar-foreground",
            thread.archived && "italic",
          )}
        >
          {thread.title}
        </span>
        {context ? <span className="max-w-[35%] shrink truncate text-xs text-sidebar-muted-foreground">{context}</span> : null}
        {thread.pinned ? <PinIcon className="size-3 shrink-0 text-sidebar-muted-foreground/80" aria-label={t("thread.pinned")} /> : null}
        {thread.childCount > 0 && onToggleChildren ? (
          <span
            role="button"
            tabIndex={0}
            aria-expanded={!!childrenOpen}
            aria-label={`${t("sidebar.children", { n: thread.childCount })} · ${childrenOpen ? t("sidebar.hideChildren") : t("sidebar.showChildren")}`}
            title={`${t("sidebar.children", { n: thread.childCount })} · ${childrenOpen ? t("sidebar.hideChildren") : t("sidebar.showChildren")}`}
            onClick={toggle}
            onKeyDown={(event) => (event.key === "Enter" || event.key === " ") && toggle(event)}
            className={cn(
              nested ? (childrenOpen ? "absolute start-[19px] w-4 justify-center" : "text-xs") : "px-1 text-[11px]",
              "inline-flex h-5 shrink-0 items-center gap-0.5 rounded tabular-nums text-sidebar-muted-foreground/80 outline-none transition-opacity hover:bg-sidebar-row-active hover:text-sidebar-foreground focus-visible:opacity-100 focus-visible:ring-1 focus-visible:ring-ring",
              childrenOpen ? "opacity-100" : "opacity-75 group-focus-within/sidebar-row:opacity-100 group-hover/sidebar-row:opacity-100 pointer-coarse:opacity-100",
            )}
          >
            {nested && childrenOpen ? null : thread.childCount}
            <span className={cn("inline-flex items-center justify-center", nested && !childrenOpen && "absolute start-[19px] h-5 w-4")}>
              <ChevronDownIcon className={cn("size-3 transition-transform", !childrenOpen && "-rotate-90")} />
            </span>
          </span>
        ) : thread.childCount > 0 ? (
          <span
            className="inline-flex shrink-0 items-center gap-0.5 text-[11px] tabular-nums text-sidebar-muted-foreground/80"
            title={t("sidebar.children", { n: thread.childCount })}
          >
            <CornerDownRightIcon className="size-3" />
            {thread.childCount}
          </span>
        ) : null}
        <span className="ml-auto flex h-6 shrink-0 items-center justify-end gap-1.5 tabular-nums text-secondary-label text-xs">
          {busy ? (
            <StatusLabel thread={thread} childWorks={childWorks} iconOnly={!!context} />
          ) : (
            <>
              {!parentId ? (
                <span
                  role="button"
                  tabIndex={0}
                  aria-label={thread.archived ? t("thread.unarchive") : t("thread.archive")}
                  title={thread.archived ? t("thread.unarchive") : t("thread.archive")}
                  onClick={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                    toggleThreadArchive(thread, t);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault();
                      event.stopPropagation();
                      toggleThreadArchive(thread, t);
                    }
                  }}
                  className={cn(
                    "hidden size-5 items-center justify-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-1 focus-visible:ring-ring group-focus-within/sidebar-row:inline-flex group-hover/sidebar-row:inline-flex",
                    active ? "hover:bg-sidebar-row-hover" : "hover:bg-sidebar-row-active",
                  )}
                >
                  {thread.archived ? <ArchiveRestoreIcon className="size-3.5" /> : <ArchiveIcon className="size-3.5" />}
                </span>
              ) : null}
              {unread ? <UnreadDot /> : null}
              {/* Beside the dot and the name of its project, a title needs the room. */}
              {unread && context ? null : (
                <span className={cn(!parentId && "group-focus-within/sidebar-row:hidden group-hover/sidebar-row:hidden")}>
                  {relativeTime(thread.updatedAt, t, now)}
                </span>
              )}
            </>
          )}
        </span>
      </button>
    </ContextMenu>
  );
});

function ProjectMenuItems({ project, onArchive, onRemove }: { project: Pick<Project, "path" | "name" | "exists" | "pinned" | "hidden">; onArchive: () => void; onRemove: () => void }) {
  const t = useT();
  const local = useFullAccess();
  return (
    <>
      {project.exists ? (
        <MenuItem onClick={() => actions.navigate({ view: "new", projectPath: project.path, agentId: null })}>
          <SquarePenIcon />
          {t("sidebar.newThread")}
        </MenuItem>
      ) : null}
      <MenuItem onClick={() => void actions.updateProject(project.path, { pinned: !project.pinned })}>
        {project.pinned ? <PinOffIcon /> : <PinIcon />}
        {project.pinned ? t("sidebar.unpin") : t("sidebar.pin")}
      </MenuItem>
      <MenuItem onClick={() => void actions.updateProject(project.path, { hidden: !project.hidden })}>
        {project.hidden ? <EyeIcon /> : <EyeOffIcon />}
        {project.hidden ? t("sidebar.unhide") : t("sidebar.hide")}
      </MenuItem>
      <MenuItem onClick={onArchive}>
        <ArchiveIcon />
        {t("sidebar.archiveProjectThreads")}
      </MenuItem>
      {local && project.exists ? (
        <>
          <MenuSeparator />
          <MenuItem onClick={() => void actions.openExternal(project.path, "folder")}>
            <FolderOpenIcon />
            {t("open.folder")}
          </MenuItem>
          <MenuItem onClick={() => void actions.openExternal(project.path, "terminal")}>
            <SquareTerminalIcon />
            {t("open.terminal")}
          </MenuItem>
          <MenuItem onClick={() => void actions.openExternal(project.path, "editor")}>
            <CodeIcon />
            {t("open.editor")}
          </MenuItem>
        </>
      ) : null}
      <MenuSeparator />
      <MenuItem onClick={() => copy(project.path, t)}>
        <CopyIcon />
        {t("open.copyPath")}
      </MenuItem>
      <MenuItem destructive onClick={onRemove}>
        <FolderMinusIcon />
        {t("sidebar.remove")}
      </MenuItem>
    </>
  );
}

const ProjectHeader = memo(function ProjectHeader({ row }: { row: Extract<SidebarRow, { kind: "project" }> }) {
  const t = useT();
  const { project, collapsed, count, archivable, attention, running, suffix } = row;
  const [refusal, setRefusal] = useState<string | null>(null);
  const [archiveOpen, setArchiveOpen] = useState(false);
  const [archiving, setArchiving] = useState(false);
  const archive = async () => {
    setArchiving(true);
    try {
      const result = await actions.archiveProjectThreads(project.path);
      const archivedCount = result.archivedCount;
      const archivedThreadIds = result.archivedThreadIds ?? [];
      if (archivedCount === 0) {
        toast.info(t("sidebar.archiveProjectEmpty"));
      } else {
        toast.success(
          t("sidebar.archiveProjectDone", { count: archivedCount }),
          archivedThreadIds.length > 0
            ? {
                label: t("common.undo"),
                onClick: () => void actions.setThreadsArchived(archivedThreadIds, false),
              }
            : undefined,
        );
      }
      setArchiveOpen(false);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setArchiving(false);
    }
  };
  const real = project.path !== "";
  const remove = () =>
    actions
      .removeProject(project.path)
      .then((removed) => (removed ? toast.success(t("sidebar.removed", { name: project.name })) : setRefusal(t("sidebar.removeKept"))))
      .catch((error: unknown) => {
        if (error instanceof RpcFailure && error.code === "bad_request")
          setRefusal(/sessions still point at this folder/i.test(error.message) ? t("sidebar.removeKept") : error.message);
        else if (error instanceof RpcFailure && /unknown rpc method/i.test(error.message)) setRefusal(t("sidebar.removeUnsupported"));
        else toast.error(errorMessage(error));
      });
  return (
    <div className="group/project-folder relative pt-0.5">
      <ContextMenu disabled={!real} content={() => <ProjectMenuItems project={project} onArchive={() => setArchiveOpen(true)} onRemove={() => void remove()} />}>
        <button
          type="button"
          aria-expanded={!collapsed}
          onClick={() => actions.toggleProject(project.path, collapsed)}
          title={project.path || undefined}
          className="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-(--control-radius) px-(--sidebar-row-content-inset) text-left outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring data-popup-open:bg-sidebar-row-hover"
        >
          {project.exists && real ? (
            <ProjectIcon open={!collapsed} className={cn("-mx-px size-4.5 shrink-0", project.hidden && "opacity-55")} />
          ) : project.exists ? (
            <FolderIcon className="size-4 shrink-0 text-sidebar-muted-foreground" />
          ) : (
            <FolderXIcon className="size-4 shrink-0 text-sidebar-muted-foreground/70" />
          )}
          <span
            className={cn(
              "flex min-w-0 flex-1 items-center gap-1 text-sm text-sidebar-foreground/90",
              (!project.exists || project.hidden) && "text-sidebar-muted-foreground",
              real &&
                (project.exists
                  ? "group-hover/project-folder:pe-11 group-focus-within/project-folder:pe-11 group-has-[[data-popup-open]]/project-folder:pe-11"
                  : "group-hover/project-folder:pe-4.5 group-focus-within/project-folder:pe-4.5 group-has-[[data-popup-open]]/project-folder:pe-4.5"),
              real && !attention && !running && "pointer-coarse:pe-8",
            )}
          >
            <span className="truncate">
              {project.name}
              {suffix ? <span className="ms-1.5 font-normal text-xs text-sidebar-muted-foreground">{suffix}</span> : null}
            </span>
            {/* The folder says whether the project is open. The arrow shows with the actions. */}
            <ChevronDownIcon
              className={cn(
                "size-3 shrink-0 text-sidebar-muted-foreground opacity-0 transition group-hover/project-folder:opacity-100 group-focus-within/project-folder:opacity-100 group-has-[[data-popup-open]]/project-folder:opacity-100 pointer-coarse:opacity-100",
                collapsed && "-rotate-90",
              )}
            />
          </span>
          {project.pinned ? (
            <PinIcon
              className={cn(
                "size-3 shrink-0 text-sidebar-muted-foreground/70",
                real && "group-hover/project-folder:hidden group-focus-within/project-folder:hidden group-has-[[data-popup-open]]/project-folder:hidden pointer-coarse:hidden",
              )}
            />
          ) : null}
          {attention || running ? (
            <span
              className={cn(
                "flex shrink-0 items-center gap-1.5",
                real && "group-hover/project-folder:hidden group-focus-within/project-folder:hidden group-has-[[data-popup-open]]/project-folder:hidden pointer-coarse:me-8",
              )}
            >
              {attention ? <span className={cn("size-1.5 rounded-full", attention)} /> : null}
              {running ? <RunningMark /> : null}
            </span>
          ) : null}
          {collapsed && count > 0 ? (
            <span
              className={cn(
                "shrink-0 text-xs tabular-nums text-sidebar-muted-foreground",
                real && "group-hover/project-folder:hidden group-focus-within/project-folder:hidden group-has-[[data-popup-open]]/project-folder:hidden pointer-coarse:hidden",
              )}
            >
              {count}
            </span>
          ) : null}
        </button>
      </ContextMenu>
      {real ? (
        <span className="absolute top-0.5 right-1 flex h-8 items-center gap-0.5 opacity-0 focus-within:opacity-100 group-hover/project-folder:opacity-100 group-has-[[data-popup-open]]/project-folder:opacity-100 pointer-coarse:opacity-100">
          <Menu>
            <MenuTrigger
              render={
                <Button
                  size="icon-xs"
                  variant="ghost-muted"
                  aria-label={t("thread.more")}
                  className="pointer-coarse:after:min-h-8 pointer-coarse:after:min-w-8"
                />
              }
            >
              <MoreHorizontalIcon />
            </MenuTrigger>
            <MenuPopup align="end">
              <ProjectMenuItems project={project} onArchive={() => setArchiveOpen(true)} onRemove={() => void remove()} />
            </MenuPopup>
          </Menu>
          {project.exists ? (
            <Tip label={t("sidebar.newThreadIn", { name: project.name })}>
              <Button
                size="icon-xs"
                variant="ghost-muted"
                aria-label={t("sidebar.newThreadIn", { name: project.name })}
                className="pointer-coarse:hidden"
                onClick={() => actions.navigate({ view: "new", projectPath: project.path, agentId: null })}
              >
                <SquarePenIcon />
              </Button>
            </Tip>
          ) : null}
        </span>
      ) : null}
      <Dialog open={archiveOpen} onOpenChange={(open) => !archiving && setArchiveOpen(open)}>
        <DialogPopup className="max-w-md">
          <div className="flex flex-col gap-4 p-5">
            <div className="flex flex-col gap-1 pe-8">
              <DialogTitle>{t("sidebar.archiveProjectTitle", { name: project.name })}</DialogTitle>
              <DialogDescription>
                {archivable > 0
                  ? `${t("sidebar.archiveProjectCount", { count: archivable })} ${t("sidebar.archiveProjectDescription")}`
                  : t("sidebar.archiveProjectDescription")}
              </DialogDescription>
            </div>
            <div className="flex justify-end gap-2">
              <Button variant="ghost" disabled={archiving} onClick={() => setArchiveOpen(false)}>
                {t("common.cancel")}
              </Button>
              <Button disabled={archiving} onClick={() => void archive()}>
                <ArchiveIcon />
                {t("thread.archive")}
              </Button>
            </div>
          </div>
        </DialogPopup>
      </Dialog>
      <Dialog open={refusal !== null} onOpenChange={(open) => !open && setRefusal(null)}>
        <DialogPopup className="max-w-md">
          <div className="flex flex-col gap-4 p-5">
            <div className="flex flex-col gap-1 pe-8">
              <DialogTitle>{t("sidebar.removeRefusedTitle", { name: project.name })}</DialogTitle>
              <DialogDescription>{refusal}</DialogDescription>
            </div>
            <div className="flex justify-end gap-2">
              <Button variant="ghost" onClick={() => setRefusal(null)}>
                {t("common.cancel")}
              </Button>
              <Button
                onClick={() => {
                  setRefusal(null);
                  void actions.updateProject(project.path, { hidden: true });
                }}
              >
                <EyeOffIcon />
                {t("sidebar.hide")}
              </Button>
            </div>
          </div>
        </DialogPopup>
      </Dialog>
    </div>
  );
});

function HeadingRow({ row }: { row: Extract<SidebarRow, { kind: "heading" }> }) {
  const t = useT();
  const label = {
    waiting: t("sidebar.waiting"),
    finished: t("sidebar.finished"),
    pinned: t("thread.pinned"),
    quick: t("sidebar.quickChats"),
    projects: t("sidebar.projects"),
  }[row.heading];
  return (
    <div className="flex h-full items-end gap-2 px-(--sidebar-row-content-inset) pb-1 text-xs font-medium text-sidebar-muted-foreground">
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {row.heading !== "projects" && row.heading !== "quick" && row.count > 0 ? <span className="tabular-nums text-sidebar-muted-foreground/70">{row.count}</span> : null}
      {row.heading === "finished" ? (
        <span className="-me-1.5 -mb-0.5 -ms-1 flex items-center">
          <Tip label={t("sidebar.readAll")}>
            <Button size="icon-xs" variant="ghost-muted" aria-label={t("sidebar.readAll")} onClick={() => actions.readFinished()}>
              <CheckCheckIcon />
            </Button>
          </Tip>
        </span>
      ) : null}
      {row.heading === "quick" ? (
        <span className="-me-1.5 -mb-0.5 flex items-center gap-1">
          {row.count > 0 ? <span className="tabular-nums text-sidebar-muted-foreground/70">{row.count}</span> : null}
          <Tip label={t("sidebar.newThreadIn", { name: t("sidebar.quickChats") })}>
            <Button
              size="icon-xs"
              variant="ghost-muted"
              aria-label={t("sidebar.newThreadIn", { name: t("sidebar.quickChats") })}
              onClick={() => actions.navigate({ view: "new", projectPath: null, agentId: null })}
            >
              <SquarePenIcon />
            </Button>
          </Tip>
        </span>
      ) : null}
      {row.heading === "projects" ? (
        <span className="-me-1.5 -mb-0.5 flex items-center gap-0.5">
          <FilterMenu />
          <AddProjectButton />
        </span>
      ) : null}
    </div>
  );
}

function AddProjectButton() {
  const t = useT();
  const [open, setOpen] = useState(false);
  return (
    <>
      <Tip label={t("sidebar.addProject")}>
        <Button size="icon-xs" variant="ghost-muted" aria-label={t("sidebar.addProject")} onClick={() => setOpen(true)}>
          <FolderPlusIcon />
        </Button>
      </Tip>
      <FolderBrowser
        open={open}
        onOpenChange={setOpen}
        onChoose={(path) => {
          setOpen(false);
          actions
            .addProject(path)
            .then((project) => {
              actions.toggleProject(project.path, true);
              actions.navigate({ view: "new", projectPath: project.path, agentId: null });
            })
            .catch((error: unknown) => toast.error(errorMessage(error)));
        }}
      />
    </>
  );
}

function SubgroupRow({ row, onToggle }: { row: Extract<SidebarRow, { kind: "subgroup" }>; onToggle: (group: string, open: boolean) => void }) {
  const t = useT();
  return (
    <button
      type="button"
      aria-expanded={row.open}
      onClick={() => onToggle(row.group, !row.open)}
      className="flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-md ps-9 text-left text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
    >
      <ChevronDownIcon className={cn("size-3 shrink-0 transition-transform", !row.open && "-rotate-90")} />
      <span className="min-w-0 flex-1 truncate">{t("sidebar.automated", { n: row.count })}</span>
    </button>
  );
}

/** The sidebar can hold hundreds of projects and threads; only the rows near the viewport are
 * rendered. Every row kind has a fixed height, so offsets are exact. */
function VirtualRows({
  rows,
  activeId,
  now,
  onToggleMore,
  onToggleSection,
  onToggleGroup,
  onToggleChildren,
}: {
  rows: SidebarRow[];
  activeId: string | null;
  now: number;
  onToggleMore: (path: string) => void;
  onToggleSection: (group: SectionGroup, open: boolean) => void;
  onToggleGroup: (group: string, open: boolean) => void;
  onToggleChildren: (threadId: string) => void;
}) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, height: 800 });
  const offsets = useMemo(() => {
    const list = [0];
    for (const row of rows) list.push(list.at(-1)! + rowHeight(row));
    return list;
  }, [rows]);
  const tops = useMemo(() => rows.flatMap((row, at) => (row.kind === "thread" ? [[row.key, offsets[at]!] as const] : [])), [rows, offsets]);
  const steady = useSteadyClicks(tops);

  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const update = () => setView({ top: scroller.scrollTop, height: scroller.clientHeight });
    const observer = new ResizeObserver(update);
    observer.observe(scroller);
    update();
    return () => observer.disconnect();
  }, []);

  const overscan = 600;
  const start = Math.max(0, upperBound(offsets, view.top - overscan) - 1);
  const end = Math.min(rows.length, upperBound(offsets, view.top + view.height + overscan));
  return (
    <div
      ref={scrollerRef}
      onScroll={(event) => setView({ top: event.currentTarget.scrollTop, height: event.currentTarget.clientHeight })}
      onClickCapture={steady}
      onContextMenuCapture={steady}
      className="min-h-0 flex-1 overflow-y-auto px-2 pb-2 [scrollbar-gutter:stable]"
    >
      <div style={{ height: offsets.at(-1), position: "relative" }}>
        <div style={{ transform: `translateY(${offsets[start]}px)` }}>
          {rows.slice(start, end).map((row) => (
            <div key={row.key} data-row={row.key} style={{ height: rowHeight(row) }} className={row.kind === "thread" ? "relative pb-px" : undefined}>
              {row.kind === "project" ? (
                <ProjectHeader row={row} />
              ) : row.kind === "thread" ? (
                <ThreadRow
                  thread={row.thread}
                  active={row.thread.id === activeId}
                  now={now}
                  context={row.context}
                  childrenOpen={row.childrenOpen}
                  childWorks={row.childWorks}
                  onToggleChildren={row.parentId ? undefined : onToggleChildren}
                  parentId={row.parentId}
                  nested={row.nested}
                  child={!!row.below}
                />
              ) : row.kind === "more" ? (
                <MoreRow row={row} onToggle={onToggleMore} />
              ) : row.kind === "section" ? (
                <SectionRow row={row} onToggle={onToggleSection} />
              ) : row.kind === "subgroup" ? (
                <SubgroupRow row={row} onToggle={onToggleGroup} />
              ) : row.kind === "heading" ? (
                <HeadingRow row={row} />
              ) : row.kind === "loadall" ? (
                <LoadAllRow />
              ) : (
                <div className="flex h-full items-center text-xs text-sidebar-muted-foreground" style={{ paddingInlineStart: threadIndent(row.nested ?? true, row.nested !== undefined) }}>{row.text}</div>
              )}
              {/* After the row, whose fill would cover it. */}
              {row.kind === "thread" && row.below ? <BranchLine nested={row.nested} last={row.below === "last"} /> : null}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

function LoadAllRow() {
  const t = useT();
  const loading = useStore((s) => s.loadingMore);
  const refreshing = useStore((s) => s.refreshingThreads);
  return (
    <button
      type="button"
      disabled={loading || refreshing}
      onClick={() => void actions.loadMoreThreads()}
      className="mt-2 h-8 w-full rounded-md px-(--sidebar-row-content-inset) text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground disabled:opacity-60"
    >
      {loading ? t("common.loading") : t("sidebar.loadOlder")}
    </button>
  );
}

function MoreRow({ row, onToggle }: { row: Extract<SidebarRow, { kind: "more" }>; onToggle: (path: string) => void }) {
  const t = useT();
  const loading = useStore((s) => s.loadingProjects.has(row.path));
  const refreshing = useStore((s) => s.refreshingThreads);
  const showLocal = !row.expanded && row.hidden > 0;
  return (
    <button
      type="button"
      disabled={!showLocal && (loading || (refreshing && row.remote > 0))}
      aria-busy={loading}
      onClick={() => {
        if (!row.expanded && row.hidden > 0) onToggle(row.path);
        else if (row.remote > 0) {
          if (!row.expanded) onToggle(row.path);
          void actions.loadProjectThreads(row.path);
        } else onToggle(row.path);
      }}
      className={cn(
        "h-7 w-full rounded-md text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground",
        row.flat ? "ps-3" : "ps-15.5",
      )}
    >
      {showLocal
        ? t("sidebar.showMore", { n: row.hidden })
        : loading ? t("common.loading")
        : row.remote > 0
          ? t("sidebar.loadMore", { n: row.remote })
          : t("sidebar.showLess")}
    </button>
  );
}

function SectionRow({ row, onToggle }: { row: Extract<SidebarRow, { kind: "section" }>; onToggle: (group: SectionGroup, open: boolean) => void }) {
  const t = useT();
  const title =
    row.group === "older"
      ? t("sidebar.olderProjects", { n: row.count })
      : row.group === "archived"
        ? `${t("sidebar.archived")} (${row.count})`
        : t("sidebar.missingFolders", { n: row.count });
  return (
    <div className="pt-2">
      <button
        type="button"
        aria-expanded={row.open}
        onClick={() => onToggle(row.group, !row.open)}
        className="flex h-8 w-full cursor-pointer items-center gap-2 rounded-(--control-radius) px-(--sidebar-row-content-inset) text-left text-xs font-medium text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >
        <ChevronDownIcon className={cn("size-3 shrink-0 transition-transform", !row.open && "-rotate-90")} />
        <span className="min-w-0 flex-1 truncate">{title}</span>
      </button>
    </div>
  );
}

function rowHeight(row: SidebarRow) {
  return ROW_HEIGHT[row.kind];
}

function upperBound(offsets: number[], value: number) {
  let low = 0;
  let high = offsets.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (offsets[middle]! <= value) low = middle + 1;
    else high = middle;
  }
  return low;
}

function FilterMenu() {
  const t = useT();
  const filters = useStore((s) => s.filters);
  const agents = useStore((s) => s.agents);
  const settings = useStore((s) => s.settings);
  const threads = useStore((s) => s.threads);
  const scope = usePrefs((s) => s.sidebarScope);
  const hiddenCount = useStore((s) => s.projects.filter((p) => p.hidden).length);
  const threadAgents = useMemo(() => new Set(Object.values(threads).map((thread) => thread.agentId)), [threads]);
  const visibleAgents = useMemo(
    () =>
      agents.filter(
        (agent) =>
          filters.agentIds.includes(agent.id) ||
          threadAgents.has(agent.id) ||
          (settings?.agents[agent.id]?.enabled !== false && agent.installed),
      ),
    [agents, settings, filters.agentIds, threadAgents],
  );
  const active =
    (scope === "arco" ? 1 : 0) +
    filters.agentIds.length +
    filters.sources.length +
    (filters.showArchived ? 1 : 0) +
    (filters.showHidden ? 1 : 0) +
    (filters.showInternal ? 1 : 0);
  const toggle = <T extends string>(list: T[], value: T) => (list.includes(value) ? list.filter((v) => v !== value) : [...list, value]);
  return (
    <Menu>
      <Tip label={t("sidebar.filter")}>
        <MenuTrigger
          render={
            <Button
              size="icon-xs"
              variant="ghost-muted"
              aria-label={t("sidebar.filter")}
              className={cn(active > 0 && "text-primary [--control-icon-color:var(--primary)]")}
            />
          }
        >
          <ListFilterIcon />
        </MenuTrigger>
      </Tip>
      <MenuPopup align="end" className="w-56">
        <MenuGroupLabel>{t("sidebar.filterScope")}</MenuGroupLabel>
        <MenuRadioGroup value={scope} onValueChange={(value) => setSidebarScope(value as SidebarScope)}>
          <MenuRadioItem value="all" closeOnClick={false}>
            {t("sidebar.scopeAllFull")}
          </MenuRadioItem>
          <MenuRadioItem value="arco" closeOnClick={false}>
            {t("sidebar.scopeArcoFull")}
          </MenuRadioItem>
        </MenuRadioGroup>
        {visibleAgents.length > 0 ? (
          <>
            <MenuSeparator />
            <MenuGroupLabel>{t("sidebar.filterAgents")}</MenuGroupLabel>
            {visibleAgents.map((agent) => (
              <MenuCheckboxItem
                key={agent.id}
                checked={filters.agentIds.includes(agent.id)}
                onCheckedChange={() => actions.setFilters({ agentIds: toggle(filters.agentIds, agent.id) })}
                closeOnClick={false}
              >
                <AgentIcon agentId={agent.id} className="size-3.5" />
                {agent.name}
              </MenuCheckboxItem>
            ))}
          </>
        ) : null}
        <MenuSeparator />
        <MenuCheckboxItem
          checked={filters.showInternal}
          onCheckedChange={(checked) => actions.setFilters({ showInternal: checked })}
          closeOnClick={false}
        >
          {t("sidebar.showInternal")}
        </MenuCheckboxItem>
        <MenuCheckboxItem
          checked={filters.showArchived}
          onCheckedChange={(checked) => actions.setFilters({ showArchived: checked })}
          closeOnClick={false}
        >
          {t("sidebar.showArchived")}
        </MenuCheckboxItem>
        <MenuCheckboxItem
          checked={filters.showHidden}
          onCheckedChange={(checked) => actions.setFilters({ showHidden: checked })}
          closeOnClick={false}
        >
          {t("sidebar.showHidden")}
          {hiddenCount > 0 ? <span className="ms-auto text-xs tabular-nums text-muted-foreground">{hiddenCount}</span> : null}
        </MenuCheckboxItem>
        <MenuSeparator />
        <MenuGroupLabel>{t("sidebar.filterSources")}</MenuGroupLabel>
        <div className="grid grid-cols-2">
          {THREAD_SOURCES.map((source) => (
            <MenuCheckboxItem
              key={source}
              checked={filters.sources.includes(source)}
              onCheckedChange={() => actions.setFilters({ sources: toggle(filters.sources, source) })}
              closeOnClick={false}
            >
              {t(`source.${source}`)}
            </MenuCheckboxItem>
          ))}
        </div>
        {active > 0 ? (
          <MenuItem
            onClick={() => {
              setSidebarScope("all");
              actions.setFilters({ agentIds: [], sources: [], showArchived: false, showHidden: false, showInternal: false });
            }}
          >
            {t("sidebar.clearFilters")}
          </MenuItem>
        ) : null}
      </MenuPopup>
    </Menu>
  );
}

export function SidebarContent() {
  const t = useT();
  const now = useNow(30_000);
  const projects = useStore((s) => s.projects);
  const threads = useStore((s) => s.threads);
  const unreadCompleted = useStore((s) => s.unreadCompleted);
  const worktrees = useStore((s) => s.worktrees);
  const filters = useStore((s) => s.filters);
  const app = useStore((s) => s.app);
  const activeId = useStore((s) => s.route.view === "thread" ? s.route.threadId : null);
  const opened = useStore((s) => s.opened);
  const quickStart = useStore((s) => s.route.view === "new" && !s.route.projectPath);
  const settingsSelected = useStore((s) => s.route.view === "settings");
  const connection = useStore((s) => s.connection);
  const updateCheck = useStore((s) => s.updateCheck);
  const updateInstalling = useStore((s) => s.updateInstalling);
  const openSummary = useStore((s) => (activeId ? s.open[activeId]?.summary : undefined));
  const activityDays = usePrefs((s) => s.sidebarActivityDays);
  const hideDisabled = usePrefs((s) => s.hideDisabledAgentHistory);
  const agentSettings = useStore((s) => hideDisabled ? s.settings?.agents : undefined);
  const scope = usePrefs((s) => s.sidebarScope);
  const [activityRevision, refreshActivity] = useState(0);
  const [renaming, setRenaming] = useState<ThreadSummary | null>(null);
  const [deleting, setDeleting] = useState<ThreadSummary | null>(null);
  const threadMenu = useMemo(() => ({ rename: setRenaming, deleteThread: setDeleting }), []);

  const filtering = filters.agentIds.length > 0 || filters.sources.length > 0;
  const scoped = scope === "arco";
  const sidebarOrder = usePrefs((s) => s.sidebarOrder);
  const explicitProjects = useMemo(() => new Set(projects.filter((project) => project.pinned || project.hidden || project.added)
    .map((project) => normalize(project.path))), [projects]);
  const quickKey = useCallback((path: string | null) =>
    isQuickChatPath(path, app) && !explicitProjects.has(normalize(path)), [app, explicitProjects]);

  useEffect(() => {
    const candidates = projects
      .filter((project) => project.exists && !project.hidden && !quickKey(project.path))
      .slice(0, 24)
      .map((project) => project.path);
    actions.prefetchWorktrees(candidates);
  }, [projects, quickKey]);

  const busyIds = useMemo(() => busyParents(threads), [threads]);
  const catalog = useMemo(() => {
    const all = Object.values(threads)
      .filter((thread) => !thread.parent)
      .sort((a, b) => b.updatedAt - a.updatedAt);
    const disabled = (agentId: string) =>
      agentSettings?.[agentId]?.enabled === false && !filters.agentIds.includes(agentId);
    const baseMatches = (thread: ThreadSummary) =>
      (scope === "all" || thread.source === "arco") &&
      (filters.agentIds.length === 0 || filters.agentIds.includes(thread.agentId)) &&
      (filters.sources.length === 0 || filters.sources.includes(thread.source)) &&
      (!thread.internal || filters.showInternal || filters.sources.includes("exec")) &&
      (!isCatalogStub(thread) || filters.showInternal) &&
      !disabled(thread.agentId);
    const hiddenPaths = hiddenProjectKeys(projects);
    const visiblePath = (key: string) => filters.showHidden || !hiddenPaths.has(key);
    const matches = (thread: ThreadSummary, key: string) =>
      alwaysListed(thread) || (baseMatches(thread) && visiblePath(key) && (filters.showArchived || !thread.archived));

    const knownByKey = new Map(projects.map((project) => [normalize(project.path), project]));
    const worktreeParent = new Map<string, { mainKey: string; label: string }>();
    for (const [cwdPath, info] of Object.entries(worktrees)) {
      if (!info?.isRepo || !info.mainRoot) continue;
      const mainKey = normalize(info.mainRoot);
      const mainProj = knownByKey.get(mainKey);
      if (!mainProj) continue;
      for (const wt of info.worktrees) {
        const wtKey = normalize(wt.path);
        if (wtKey === mainKey) continue;
        const proj = knownByKey.get(wtKey);
        if (proj?.pinned || Boolean(proj?.hidden) !== Boolean(mainProj.hidden)) continue;
        worktreeParent.set(wtKey, { mainKey, label: wt.branch ?? basename(wt.path) });
      }
      const selfKey = normalize(cwdPath);
      const selfProj = knownByKey.get(selfKey);
      if (selfKey !== mainKey && !worktreeParent.has(selfKey) && !selfProj?.pinned && Boolean(selfProj?.hidden) === Boolean(mainProj.hidden)) {
        const matched = info.worktrees.find((wt) => normalize(wt.path) === selfKey);
        worktreeParent.set(selfKey, { mainKey, label: matched?.branch ?? basename(cwdPath) });
      }
    }

    const loaded = new Map<string, number>();
    for (const thread of all) {
      const rawKey = normalize(thread.cwd);
      loaded.set(rawKey, (loaded.get(rawKey) ?? 0) + 1);
    }
    const byProject = new Map<string, ThreadSummary[]>();
    const projectKey = (thread: ThreadSummary) => {
      const rawKey = normalize(thread.cwd);
      return worktreeParent.get(rawKey)?.mainKey ?? rawKey;
    };
    for (const thread of all) {
      const key = projectKey(thread);
      if (!matches(thread, key)) continue;
      const list = byProject.get(key);
      if (list) list.push(thread);
      else byProject.set(key, [thread]);
    }
    for (const list of byProject.values()) list.sort(byPinThenRecent);

    const pinned = all.filter((thread) => thread.pinned && !thread.archived && matches(thread, projectKey(thread)));
    const archivedShelf = filters.showArchived
      ? []
      : all.filter((thread) => thread.archived && !alwaysListed(thread) && baseMatches(thread) && visiblePath(projectKey(thread)));

    const quick = [...byProject.entries()]
      .filter(([key]) => quickKey(key))
      .flatMap(([, list]) => list)
      .sort(byPinThenRecent);

    const shown = projects.filter(
      (project) =>
        // A hidden project shows while something works in it.
        (filters.showHidden || !project.hidden || byProject.has(normalize(project.path))) &&
        !worktreeParent.has(normalize(project.path)) &&
        !quickKey(normalize(project.path)) &&
        (scope === "all" || project.pinned || project.threadCount === 0 || byProject.has(normalize(project.path))),
    );
    const known = new Set(projects.map((project) => normalize(project.path)));
    const other = [...byProject.entries()]
      .filter(([key]) => !known.has(key) && !worktreeParent.has(key) && !quickKey(key))
      .flatMap(([, list]) => list)
      .sort(byPinThenRecent);

    const nameCounts = new Map<string, number>();
    for (const project of shown) nameCounts.set(project.name.toLowerCase(), (nameCounts.get(project.name.toLowerCase()) ?? 0) + 1);
    const suffixes = new Map<string, string>();
    for (const project of shown) {
      if ((nameCounts.get(project.name.toLowerCase()) ?? 0) < 2) continue;
      const parts = project.path.split(/[\\/]/).filter(Boolean);
      suffixes.set(project.path, parts.at(-2) ?? "");
    }

    const classifiedAt = Math.floor(Date.now() / 60_000) * 60_000;
    const cutoff = activityDays === 0 ? null : classifiedAt - activityDays * DAY;
    let nextExpiry = Infinity;
    const workspaces: ProjectEntry[] = [];
    const older: ProjectEntry[] = [];
    const missing: ProjectEntry[] = [];
    const entries = new Map<string, ProjectEntry>();
    for (const project of shown) {
      const key = normalize(project.path);
      const list = byProject.get(key) ?? [];
      const newest = list.reduce<number | null>((max, thread) => Math.max(max ?? 0, thread.updatedAt), null);
      const latest = newest ?? (project.threadCount === 0 ? project.lastActivityAt : project.lastRootActivityAt);
      const busy = list.some((thread) => needsThreadAttention(thread) || !!unreadCompleted[thread.id] || busyIds.has(thread.id));
      // Folders the user added (no sessions of their own yet) or pinned stay listed even when empty.
      const manual = project.pinned || (project.threadCount === 0 && !scoped);
      const entry = { project, key, list, latest: latest ?? 0, containsActive: false, manual, sticky: project.pinned || busy };
      entries.set(key, entry);
      if (entry.sticky) workspaces.push(entry);
      else if (!project.exists || isScratchOrTempPath(project.path)) {
        if (list.length > 0) missing.push(entry);
      } else if ((list.length > 0 || manual) && (cutoff === null || latest === null || latest >= cutoff)) {
        workspaces.push(entry);
        if (cutoff !== null && latest !== null) {
          const expiry = (Math.floor((latest + activityDays * DAY) / 60_000) + 1) * 60_000;
          nextExpiry = Math.min(nextExpiry, expiry);
        }
      } else older.push(entry);
    }
    workspaces.sort(byProjectActivity);
    older.sort((a, b) => b.latest - a.latest);
    missing.sort((a, b) => b.latest - a.latest);
    return { workspaces, older, missing, other, quick, pinned, archivedShelf, worktreeParent, suffixes, loaded, classifiedAt, nextExpiry, entries };
  }, [threads, projects, worktrees, unreadCompleted, filters, agentSettings, quickKey, activityDays, activityRevision, scope, scoped, busyIds]);

  // Each conversation has one row. Those with one above the projects have none below.
  const above = useMemo(() => {
    const places = { unreadCompleted, showArchived: filters.showArchived, showInternal: filters.showInternal, opened };
    const { waiting, finished } = liftThreads(threads, places, busyIds);
    const ids = new Set([...waiting, ...finished].map((thread) => thread.id));
    const pinned = catalog.pinned.filter((thread) => !ids.has(thread.id));
    for (const thread of pinned) ids.add(thread.id);
    return { waiting, finished, pinned, ids };
  }, [threads, unreadCompleted, filters.showArchived, filters.showInternal, opened, busyIds, catalog.pinned]);

  const activeThread = activeId ? (threads[activeId] ?? openSummary) : undefined;
  // Its project has no row to unfold for while it stands above.
  const rawActiveKey = activeThread && !above.ids.has(activeThread.id) ? normalize(activeThread.cwd) : "";
  const activeKey = catalog.worktreeParent.get(rawActiveKey)?.mainKey ?? rawActiveKey;
  const groups = useMemo(() => {
    const entry = activeKey ? catalog.entries.get(activeKey) : undefined;
    if (!entry) return catalog;
    const active = { ...entry, containsActive: true, sticky: true };
    const index = catalog.workspaces.indexOf(entry);
    const workspaces = catalog.workspaces.slice();
    if (index >= 0) {
      workspaces[index] = active;
      return { ...catalog, workspaces };
    }
    workspaces.push(active);
    workspaces.sort(byProjectActivity);
    return {
      ...catalog,
      workspaces,
      older: catalog.older.filter((project) => project !== entry),
      missing: catalog.missing.filter((project) => project !== entry),
    };
  }, [catalog, activeKey]);

  useEffect(() => {
    const current = Date.now();
    if (current >= groups.nextExpiry || current < groups.classifiedAt) refreshActivity((revision) => revision + 1);
  }, [now, groups.nextExpiry, groups.classifiedAt]);

  const projectExpanded = useStore((s) => s.projectExpanded);
  const projectCursors = useStore((s) => s.projectCursors);
  const threadsCursor = useStore((s) => s.threadsCursor);
  const groupsOpen = usePrefs((s) => s.sidebarGroupsOpen);
  const [expandedMore, setExpandedMore] = useState<Record<string, boolean>>({});
  const [childrenOpen, setChildrenOpen] = useState<Record<string, boolean>>({});
  const epoch = useStore((s) => s.catalogEpoch);
  const [childrenLoading, setChildrenLoading] = useState<Record<string, string>>({});
  const toggleMore = useCallback((path: string) => setExpandedMore((current) => ({ ...current, [path]: !current[path] })), []);
  const toggleSection = useCallback((group: SectionGroup, open: boolean) => setSidebarGroupOpen(group, open), []);
  const toggleGroup = useCallback((group: string, open: boolean) => setSidebarGroupOpen(group, open), []);
  const readChildren = useCallback((threadId: string) => {
    setChildrenLoading((current) => ({ ...current, [threadId]: t("common.loading") }));
    void actions
      .fetchChildren(threadId)
      .then(() => {
        if (epoch === useStore.getState().catalogEpoch) setChildrenLoading((current) => ({ ...current, [threadId]: "" }));
      })
      .catch((error: unknown) => {
        if (epoch !== useStore.getState().catalogEpoch) return;
        const message = errorMessage(error);
        toast.error(message);
        setChildrenLoading((current) => ({ ...current, [threadId]: message }));
      });
  }, [epoch, t]);
  const toggleChildren = useCallback((threadId: string) => {
    const open = !childrenOpen[threadId];
    setChildrenOpen((current) => ({ ...current, [threadId]: open }));
    if (open) readChildren(threadId);
  }, [childrenOpen, readChildren]);
  const lastEpoch = useRef(epoch);
  useEffect(() => {
    if (lastEpoch.current === epoch) return;
    lastEpoch.current = epoch;
    for (const id of Object.keys(childrenOpen)) if (childrenOpen[id]) readChildren(id);
  }, [childrenOpen, epoch, readChildren]);

  const childrenOf = useMemo(() => {
    const map = new Map<string, ThreadSummary[]>();
    const wanted = new Set(Object.keys(childrenOpen).filter((id) => childrenOpen[id]));
    if (wanted.size === 0) return map;
    for (const thread of Object.values(threads)) {
      const parent = thread.parent?.threadId;
      if (!parent || !wanted.has(parent)) continue;
      const list = map.get(parent);
      if (list) list.push(thread);
      else map.set(parent, [thread]);
    }
    for (const list of map.values()) list.sort((a, b) => b.updatedAt - a.updatedAt);
    return map;
  }, [threads, childrenOpen]);

  const rows = useMemo(() => {
    const out: SidebarRow[] = [];
    const explicit = (path: string): boolean | undefined => projectExpanded[path] ?? projectExpanded[normalize(path)];
    const activeParent = activeId ? (threads[activeId] ?? openSummary)?.parent?.threadId : undefined;
    const works = (thread: ThreadSummary) => isRunning(thread) || busyIds.has(thread.id);
    const below = (list: ThreadSummary[]) => list.filter((thread) => !above.ids.has(thread.id));
    /** A short list shows what works and what is open, however old it is. */
    const short = (list: ThreadSummary[], expanded: boolean, size = PAGE) =>
      expanded ? list : shortList(list, size, (thread) => works(thread) || thread.id === activeId || thread.id === activeParent);
    /** What a conversation belongs to, for a row that does not stand there. */
    const home = (thread: ThreadSummary) => {
      if (thread.parent) return threads[thread.parent.threadId]?.title;
      const key = normalize(thread.cwd);
      const main = groups.worktreeParent.get(key)?.mainKey ?? key;
      return quickKey(thread.cwd) ? t("sidebar.quickChats") : groups.entries.get(main)?.project.name || basename(thread.cwd) || undefined;
    };

    const pushThread = (thread: ThreadSummary, prefix: string, context?: string) => {
      const open = thread.childCount > 0 && !!childrenOpen[thread.id];
      const nested = prefix === "t";
      out.push({ kind: "thread", key: `${prefix}:${thread.id}`, thread, context, childrenOpen: open, childWorks: !open && busyIds.has(thread.id), parentId: parentSession(thread), nested });
      if (!open) return;
      const children = childrenOf.get(thread.id) ?? [];
      const { listed, archived } = childrenBelow(children, above.ids, (child) => filters.showArchived || works(child) || child.id === activeId);
      if (children.length === 0 || (listed.length === 0 && archived > 0)) {
        const text = archived > 0 ? `${t("sidebar.archived")} ${archived}` : childrenLoading[thread.id] || t("drawer.noChildren");
        out.push({ kind: "empty", key: `ce:${prefix}:${thread.id}`, text, nested });
      }
      for (const child of listed) {
        out.push({ kind: "thread", key: `c:${prefix}:${thread.id}:${child.id}`, thread: child, childWorks: busyIds.has(child.id), parentId: thread.id, nested, below: child === listed.at(-1) ? "last" : "more" });
      }
    };
    const pushList = (list: ThreadSummary[], prefix: string, key: string, size: number, context?: (thread: ThreadSummary) => string | undefined) => {
      const expanded = !!expandedMore[key];
      const shown = short(list, expanded, size);
      for (const thread of shown) pushThread(thread, prefix, context?.(thread));
      const hidden = list.length - shown.length;
      if (hidden > 0 || (expanded && list.length > size)) out.push({ kind: "more", key: `m:${prefix}`, path: key, hidden, remote: 0, expanded, flat: true });
    };

    for (const heading of ["waiting", "finished", "pinned"] as const) {
      const list = above[heading];
      if (list.length === 0) continue;
      out.push({ kind: "heading", key: `h:${heading}`, heading, count: list.length });
      if (heading === "finished") pushList(list, heading, FINISHED_KEY, PAGE, home);
      else for (const thread of list) pushThread(thread, heading, home(thread));
    }

    const quickSection = () => {
      const quick = below(groups.quick);
      if (quick.length === 0) return;
      out.push({ kind: "heading", key: "h:quick", heading: "quick", count: quick.length });
      pushList(quick, "quick", QUICK_KEY, PAGE);
    };

    const remoteFor = (entry: ProjectEntry) => {
      if (filtering || scoped || entry.key === "" || projectCursors[entry.project.path] === null) return 0;
      const total = filters.showInternal ? entry.project.threadCount : entry.project.rootThreadCount;
      return Math.max(0, total - (groups.loaded.get(entry.key) ?? 0));
    };
    // A folder discovered from history whose threads are all filtered out (archived, internal,
    // another agent) would render as an empty row; only added, pinned or active folders stay.
    const listed = (entry: ProjectEntry) =>
      filtering ? entry.list.length > 0 || entry.containsActive : entry.list.length > 0 || entry.manual || entry.sticky || remoteFor(entry) > 0;

    const add = (entry: ProjectEntry, defaultExpanded: boolean, suffix?: string) => {
      const { project, list } = entry;
      const remote = remoteFor(entry);
      const collapsed = !(explicit(project.path) ?? defaultExpanded);
      const rest = below(list);
      const automated = filters.showInternal ? rest.filter((thread) => thread.internal) : [];
      const normal = automated.length > 0 ? rest.filter((thread) => !thread.internal) : rest;
      const group = `auto:${project.path}`;
      const automatedOpen = groupsOpen[group] ?? automated.some((thread) => thread.id === activeId);
      // The header stands for the rows that are folded away.
      const folded = collapsed ? rest : automatedOpen ? [] : automated;
      const attention = folded.some((thread) => thread.status === "awaiting_input")
        ? "bg-warning"
        : folded.some(hasUnseenFailure)
          ? "bg-destructive"
          : folded.some((thread) => !works(thread) && !!unreadCompleted[thread.id])
            ? "bg-info"
            : null;
      const archivable = list.filter(
        (thread) =>
          normalize(thread.cwd) === entry.key &&
          !thread.live &&
          (thread.status === "idle" || thread.status === "error") &&
          !thread.archived &&
          !thread.pinned &&
          !thread.internal,
      ).length;
      out.push({ kind: "project", key: `p:${project.path}`, project, suffix, count: list.length, archivable, collapsed, attention, running: folded.some(works) });
      if (collapsed) return;
      if (list.length === 0) {
        if (remote > 0) out.push({ kind: "more", key: `m:${project.path}`, path: project.path, hidden: 0, remote, expanded: true });
        else out.push({ kind: "empty", key: `e:${project.path}`, text: project.exists ? t("sidebar.noThreads") : t("sidebar.missing") });
        return;
      }
      const expanded = !!expandedMore[project.path];
      const shown = short(normal, expanded);
      for (const thread of shown) {
        const wtInfo = groups.worktreeParent.get(normalize(thread.cwd));
        pushThread(thread, "t", wtInfo?.label);
      }
      const hidden = normal.length - shown.length;
      if (hidden > 0 || remote > 0 || (expanded && normal.length > PAGE)) out.push({ kind: "more", key: `m:${project.path}`, path: project.path, hidden, remote, expanded });
      if (automated.length > 0) {
        out.push({ kind: "subgroup", key: `g:${project.path}`, group, count: automated.length, open: automatedOpen });
        if (automatedOpen) for (const thread of automated) pushThread(thread, "t");
      }
    };

    const section = (group: SectionGroup, entries: ProjectEntry[], extra: ProjectEntry | null) => {
      const count = entries.length + (extra ? 1 : 0);
      if (count === 0) return;
      const extraWorks = !!extra?.list.some(works);
      const open = groupsOpen[group] ?? extraWorks;
      out.push({ kind: "section", key: `section:${group}`, group, count, open });
      if (!open) return;
      for (const entry of entries) add(entry, false, groups.suffixes.get(entry.project.path));
      if (extra) add(extra, extraWorks);
    };

    const projectsSection = () => {
      out.push({ kind: "heading", key: "h:projects", heading: "projects", count: 0 });
      const start = out.length;
      const ruleExpanded = (entry: ProjectEntry) =>
        entry.project.pinned || entry.containsActive || below(entry.list).some(works);
      const workspaces = groups.workspaces.filter(listed);
      const fallback = workspaces.some(ruleExpanded) ? null : (workspaces[0]?.project.path ?? null);
      for (const entry of workspaces) add(entry, ruleExpanded(entry) || entry.project.path === fallback, groups.suffixes.get(entry.project.path));
      section("older", groups.older.filter(listed), null);
      const otherEntry: ProjectEntry | null =
        groups.other.length > 0
          ? {
              project: {
                path: "",
                name: t("sidebar.other"),
                exists: true,
                pinned: false,
                hidden: false,
                added: false,
                threadCount: 0,
                rootThreadCount: 0,
                lastActivityAt: null,
                lastRootActivityAt: null,
              },
              key: "",
              list: groups.other,
              latest: groups.other[0]!.updatedAt,
              containsActive: false,
              manual: false,
              sticky: false,
            }
          : null;
      section("missing", groups.missing.filter(listed), otherEntry);
      if (out.length === start) {
        out.push({ kind: "empty", key: "e:projects", text: filtering || scoped ? t("sidebar.noMatches") : t("sidebar.noProjects") });
      }
    };

    if (sidebarOrder === "quickChats") {
      quickSection();
      projectsSection();
    } else {
      projectsSection();
      quickSection();
    }
    const archived = below(groups.archivedShelf);
    if (archived.length > 0) {
      const open = groupsOpen.archived ?? archived.some((thread) => thread.id === activeId);
      out.push({ kind: "section", key: "section:archived", group: "archived", count: archived.length, open });
      if (open) pushList(archived, "archived", ARCHIVED_KEY, PAGE * 2, home);
    }
    if (threadsCursor) out.push({ kind: "loadall", key: "loadall" });
    return out;
  }, [
    groups,
    above,
    busyIds,
    unreadCompleted,
    projectExpanded,
    expandedMore,
    groupsOpen,
    childrenOpen,
    childrenLoading,
    childrenOf,
    activeId,
    threads,
    openSummary,
    filtering,
    scoped,
    filters.showInternal,
    t,
    quickKey,
    projectCursors,
    threadsCursor,
    sidebarOrder,
  ]);

  return (
    <ThreadMenuContext value={threadMenu}>
      <div className="flex h-full min-h-0 flex-col select-none">
        <div className="flex h-(--workspace-topbar-height) shrink-0 items-center gap-1 ps-4 pe-2">
          <ArcoMark className="size-4.5" />
          <span className="ms-1 flex-1 truncate font-medium text-sm tracking-tight">{t("app.name")}</span>
          <Tip label={`${t("sidebar.collapse")} · ${isMac ? "⌘B" : "Ctrl B"}`}>
            <Button size="icon-xs" variant="ghost-muted" aria-label={t("sidebar.collapse")} className="max-md:hidden" onClick={actions.toggleSidebar}>
              <PanelLeftCloseIcon />
            </Button>
          </Tip>
        </div>
        <div className="flex shrink-0 flex-col gap-1 px-2 pb-2">
          <button
            type="button"
            aria-current={quickStart ? "page" : undefined}
            onClick={() => actions.navigate({ view: "new", projectPath: null, agentId: null })}
            className="mb-0.5 flex h-9.5 w-full cursor-pointer items-center gap-2.5 rounded-[11px] border border-foreground/7 bg-card px-1.5 text-start text-sm font-medium text-sidebar-foreground shadow-[0_2px_6px_rgb(20_24_43/5%)] outline-none transition-colors hover:border-primary/25 focus-visible:ring-2 focus-visible:ring-ring dark:border-foreground/9 dark:shadow-none"
          >
            <span className="grid size-6 shrink-0 place-items-center rounded-[7px] bg-primary text-primary-foreground"><PlusIcon className="size-4" /></span>
            <span className="min-w-0 flex-1 truncate">{t("sidebar.newThread")}</span>
          </button>
          <button
            type="button"
            aria-keyshortcuts={isMac ? "Meta+K" : "Control+K"}
            onClick={() => useStore.setState({ paletteOpen: true })}
            className={cn(
              rowBase,
              "h-8 w-full gap-2 rounded-(--control-radius) px-(--sidebar-row-content-inset) text-sm text-sidebar-foreground hover:bg-sidebar-row-hover active:bg-sidebar-row-active",
            )}
          >
            <SearchIcon className="size-4 shrink-0 text-sidebar-muted-foreground transition-colors group-hover/sidebar-row:text-sidebar-foreground" />
            <span className="min-w-0 flex-1 truncate text-start">{t("sidebar.search")}</span>
            <span className="text-xs text-sidebar-muted-foreground/80 pointer-coarse:hidden">{isMac ? "⌘K" : "Ctrl K"}</span>
          </button>
          {scope === "arco" ? (
            <div className="mt-1 flex items-center px-1">
              <button
                type="button"
                onClick={() => setSidebarScope("all")}
                className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-sidebar-border/80 bg-sidebar-row-hover/70 px-2 text-xs text-sidebar-foreground/85 transition-colors hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
              >
                <span>{t("sidebar.scopeArcoFull")}</span>
                <XIcon className="size-3 text-sidebar-muted-foreground" />
              </button>
            </div>
          ) : null}
        </div>
        <WorkflowSidebarSection />
        <VirtualRows
          rows={rows}
          activeId={activeId}
          now={now}
          onToggleMore={toggleMore}
          onToggleSection={toggleSection}
          onToggleGroup={toggleGroup}
          onToggleChildren={toggleChildren}
        />
        <footer className="flex shrink-0 items-center justify-between gap-2 px-2 pt-1 pb-[calc(0.5rem+env(safe-area-inset-bottom))]">
          <div className="flex shrink-0 items-center gap-1">
              <button
                type="button"
                onPointerEnter={preloadSettingsView}
                onFocus={preloadSettingsView}
                onClick={() => {
                  preloadSettingsView();
                  actions.navigate({ view: "settings", section: "general" });
                }}
                className={cn(
                  "inline-flex h-8 min-w-0 cursor-pointer select-none items-center gap-2 rounded-(--control-radius) px-(--sidebar-row-content-inset) text-sm text-sidebar-foreground outline-none transition-colors hover:bg-sidebar-row-hover active:bg-sidebar-row-active focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                  settingsSelected && "bg-sidebar-row-active",
                )}
              >
                <SettingsIcon className="size-4 shrink-0 text-sidebar-muted-foreground" />
                <span className="truncate">{t("sidebar.settings")}</span>
              </button>
            <UsageOverviewButton />
          </div>
          {updateInstalling || (updateCheck?.available && updateCheck.latestVersion) ? (
            <button
              type="button"
              onClick={() => actions.navigate({ view: "settings", section: "about" })}
              title={updateInstalling ? t("update.sidebarUpdating") : t("update.sidebarPill", { version: `v${updateCheck!.latestVersion}` })}
              className="inline-flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-full border border-sidebar-border/80 bg-sidebar-row-hover/80 px-2.5 text-xs font-medium text-sidebar-foreground transition-colors hover:bg-sidebar-row-active"
            >
              {updateInstalling ? <Spinner className="size-3 shrink-0" /> : <ArrowUpCircleIcon className="size-3.5 shrink-0 text-primary" />}
              <span className="min-w-0 truncate">
                {updateInstalling ? t("update.sidebarUpdating") : t("update.sidebarPill", { version: `v${updateCheck!.latestVersion}` })}
              </span>
            </button>
          ) : null}
          {connection !== "open" ? (
            <Tip label={t("conn.lost")}>
              <span className="me-1 inline-flex items-center">
                <span className="size-1.5 rounded-full bg-warning animate-status-pulse" aria-label={t("conn.lost")} />
              </span>
            </Tip>
          ) : null}
        </footer>
      </div>
      {renaming ? (
        <RenameDialog open onOpenChange={(open) => !open && setRenaming(null)} threadId={renaming.id} title={renaming.title} />
      ) : null}
      {deleting ? <DeleteThreadDialog thread={deleting} onClose={() => setDeleting(null)} /> : null}
    </ThreadMenuContext>
  );
}

function byProjectActivity(a: ProjectEntry, b: ProjectEntry) {
  return Number(b.project.pinned) - Number(a.project.pinned) || b.latest - a.latest;
}

interface ProjectEntry {
  project: Project;
  key: string;
  list: ThreadSummary[];
  latest: number;
  containsActive: boolean;
  /** Added by the user or pinned: listed even with no visible threads. */
  manual: boolean;
  /** Pinned, busy or holding the open thread: always in the main list. */
  sticky: boolean;
}
