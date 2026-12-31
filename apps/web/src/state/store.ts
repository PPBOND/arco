import { ProjectPages, readThreadPages } from "./projectPages";
import { create } from "zustand";
import { shallow } from "zustand/shallow";
import { authApi, client } from "~/api/client";
import { type ConnectionStatus, RpcFailure, THREAD_LOOKUP_LIMIT } from "~/api/protocol";
import { getSession, pairedDraftStorageKey } from "~/api/session";
import type { HarnessInfo } from "~/api/bindings/HarnessInfo";
import type { SignIn } from "~/api/bindings/SignIn";
import type {
  AgentInfo,
  AppInfo,
  ConfigOption,
  ContentBlock,
  ThreadSendMode,
  GitStatusResult,
  Item,
  OpenTarget,
  Project,
  QueuedMessage,
  RemoteStatus,
  RequestResolution,
  ReviewNote,
  RewindFilesResult,
  ServerEvent,
  Settings,
  SlashCommand,
  ThreadEvent,
  ThreadOpenResult,
  ThreadSummary,
  ThreadUsage,
  UpdateCheckResult,
  VoiceStatus,
  WorktreesResult,
} from "~/api/types";
import { translate } from "~/i18n";
import { harnessOf } from "~/lib/agents";
import { pageVisible } from "~/lib/pageVisible";
import { normalizePathKey } from "~/lib/format";
import { lowerBound } from "~/lib/lowerBound";
import { alwaysListed, busyParents, hasUnseenFailure, isCatalogStub, isRunning, keepsUnread, liftThreads, needsUser, tellsUser, type Opened, type Places } from "~/lib/sidebarPlaces";
import { randomId } from "~/lib/utils";
import {
  type NotificationKind,
  computeBadgeCount,
  hasPopup,
  hasSound,
  playNotificationChime,
  resolvedNotificationSettings,
  setBrowserBadge,
  unlockNotificationAudio,
} from "~/lib/notifications";
import { connectPrefs, type Filters, flushPrefs, getPrefs, getStoredUnreadCompleted, type PrefsData, resolvedLanguage, sanitizeFilters, savePrefs, saveUnreadCompleted, setSidebarCollapsed, usePrefs } from "./prefs";
import { errorMessage, toast } from "./toast";
import { emitLiveText, resetThreadEvents, threadEvents, trackTextDelta } from "./liveText";
import { checkPast, handlePastEvent } from "./pastHistory";
import { settingsReads } from "./settingsReads";
import { itemPageSeq, PageChanges, prependHistory, readOlderBatch, THREAD_PAGE_SIZE } from "./threadHistory";
import { upsertRun, useWorkflows, workflowActions } from "./workflows";

export interface OpenThread {
  summary: ThreadSummary;
  items: Item[];
  pendingRequests: Item[];
  hasMore: boolean;
  snapshotSeq: number;
  options: ConfigOption[];
  commands: SlashCommand[];
  usage: ThreadUsage;
  queue: QueuedMessage[];
  scrollSignal: number;
  loadingOlder: boolean;
}

export interface DraftAttachment {
  id: number;
  mimeType: string;
  data: string;
  url: string;
}

export interface DraftReply {
  id: string;
  quote: string;
  text: string;
}

interface QuestionDraft {
  requestId: string;
  answers: Record<string, string[]>;
  free: Record<string, string>;
}

/** `commit` is set when the note is on a commit's changes rather than the work tree's. */
type DraftReview = ReviewNote & { agentPath?: string; commit?: string };

interface Draft {
  text: string;
  attachments: DraftAttachment[];
  mentioned: string[];
  reviews: DraftReview[];
  replies: DraftReply[];
}

interface SendAttempt {
  id: string;
  target: string;
  restored?: boolean;
}

interface StoredDraft extends Pick<Draft, "text" | "mentioned"> {
  pending?: SendAttempt;
  reviews?: DraftReview[];
  replies?: DraftReply[];
}

export const emptyDraft: Draft = { text: "", attachments: [], mentioned: [], reviews: [], replies: [] };

let attachmentSeq = 0;
export const nextAttachmentId = () => ++attachmentSeq;

let sideQuestionSeq = 0;

export type Route =
  | { view: "empty" }
  | { view: "thread"; threadId: string }
  | { view: "new"; projectPath: string | null; agentId: string | null; parentId?: string }
  /** `item` is the agent or harness whose own page is open. */
  | { view: "settings"; section: SettingsSection; item?: string }
  | { view: "workflow"; runId: string | null; templateId: string | null; stepId?: string };

export type SettingsSection = "general" | "threads" | "appearance" | "notifications" | "agents" | "harnesses" | "voice" | "remote" | "about";

export const SETTINGS_SECTIONS: readonly SettingsSection[] = ["general", "threads", "appearance", "notifications", "agents", "harnesses", "voice", "remote", "about"];

export type RightDrawer =
  | { kind: "raw" }
  | { kind: "changes"; turnId?: string; path?: string }
  | { kind: "children"; parentId: string }
  | { kind: "child"; threadId: string; fromParentId?: string; launchParentId?: string }
  | { kind: "preview"; cwd: string; path: string; line?: number }
  | { kind: "files"; cwd: string; focus: number; file?: { path: string; line?: number } }
  | { kind: "side" };

/** Find within the primary thread view. Opened by Ctrl+F or a search result. */
export interface ThreadFind {
  threadId: string;
  query: string;
  /** Message to land on first, from a search result. */
  target: string | null;
  /** Bumped by each open so an already open bar refocuses and selects its query. */
  focus: number;
}

export interface SideQuestion {
  id: number;
  question: string;
  /** Both stay null while the agent is answering. */
  answer: string | null;
  error: string | null;
}

interface State {
  connection: ConnectionStatus;
  /** A release request the server refused because the thread still has background processes. */
  detachPrompt: { threadId: string; message: string } | null;
  app: AppInfo | null;
  agents: AgentInfo[];
  agentsLoading: boolean;
  /** Sign-ins that agents are running now, or that failed. */
  signIns: Record<string, SignIn>;
  harnesses: HarnessInfo[];
  projects: Project[];
  settings: Settings | null;
  threads: Record<string, ThreadSummary>;
  threadsLoaded: boolean;
  open: Record<string, OpenThread>;
  remote: RemoteStatus | null;
  route: Route;
  /** Where the sidebar had the open conversation, which keeps that place. */
  opened: Opened | null;
  filters: Filters;
  projectExpanded: Record<string, boolean>;
  rightDrawer: RightDrawer | null;
  paletteOpen: boolean;
  find: ThreadFind | null;
  mobileSidebarOpen: boolean;
  drafts: Record<string, Draft>;
  unconfirmedDrafts: Record<string, boolean>;
  sideQuestions: Record<string, SideQuestion[]>;
  sideDrafts: Record<string, string>;
  questionDrafts: Record<string, Record<string, QuestionDraft>>;
  changingOptions: Record<string, boolean>;
  authLost: boolean;
  /** Cursor of the newest-first list; null when everything is loaded. */
  threadsCursor: string | null;
  /** Per project: undefined = not paged yet, null = all of it loaded, string = more after this. */
  projectCursors: Record<string, string | null>;
  loadingMore: boolean;
  refreshingThreads: boolean;
  catalogEpoch: number;
  loadingProjects: ReadonlySet<string>;
  /** Threads that finished while the user was looking elsewhere; cleared when the thread is opened. */
  unreadCompleted: Record<string, boolean>;
  /** Read-only Git summary per working directory, fetched when a thread opens or a turn ends. */
  gitStatus: Record<string, GitStatusResult>;
  /** Read-only list of Git worktrees per working directory. */
  worktrees: Record<string, WorktreesResult>;
  voice: VoiceStatus | null;
  voiceProgress: { stage: string; downloadedBytes: number; totalBytes: number; done: boolean; error: string | null } | null;
  updateCheck: UpdateCheckResult | null;
  updateChecking: boolean;
  updateInstalling: boolean;
  updateConfirm: boolean;
  updateProgress: { stage: string; downloadedBytes: number; totalBytes: number | null; done: boolean; error: string | null } | null;
}

export function routeFromLocation(): Route {
  const path = location.pathname.replace(/\/+$/, "");
  const query = new URLSearchParams(location.search);
  const thread = /^\/t\/(.+)$/.exec(path);
  if (thread) return { view: "thread", threadId: decodeURIComponent(thread[1]!) };
  if (path === "/new") return { view: "new", projectPath: query.get("project"), agentId: query.get("agent"), parentId: query.get("parent") || undefined };
  const workflow = /^\/w(?:\/(run|template)\/(.+))?$/.exec(path);
  if (workflow) {
    const id = workflow[2] ? decodeURIComponent(workflow[2]) : null;
    return { view: "workflow", runId: workflow[1] === "run" ? id : null, templateId: workflow[1] === "template" ? id : null };
  }
  const settings = /^\/settings(?:\/(\w+)(?:\/([^/]+))?)?$/.exec(path);
  if (settings) {
    const section = (settings[1] ?? "general") as SettingsSection;
    if (!SETTINGS_SECTIONS.includes(section)) return { view: "settings", section: "general" };
    return { view: "settings", section, item: settings[2] ? decodeURIComponent(settings[2]) : undefined };
  }
  return { view: "empty" };
}

function routeToUrl(route: Route) {
  const keep = new URLSearchParams(location.search);
  for (const key of ["project", "agent", "parent"]) keep.delete(key);
  let path = "/";
  if (route.view === "thread") path = `/t/${encodeURIComponent(route.threadId)}`;
  if (route.view === "settings") path = `/settings/${route.section}${route.item ? `/${encodeURIComponent(route.item)}` : ""}`;
  if (route.view === "workflow") {
    path = route.runId
      ? `/w/run/${encodeURIComponent(route.runId)}`
      : route.templateId
        ? `/w/template/${encodeURIComponent(route.templateId)}`
        : "/w";
  }
  if (route.view === "new") {
    path = "/new";
    if (route.projectPath) keep.set("project", route.projectPath);
    if (route.agentId) keep.set("agent", route.agentId);
    if (route.parentId) keep.set("parent", route.parentId);
  }
  const search = keep.toString();
  return `${path}${search ? `?${search}` : ""}`;
}

const LAST_THREAD_KEY = "arco:last-thread";
let restoringThreadId: string | null = null;

function lastThread() {
  try {
    return localStorage.getItem(LAST_THREAD_KEY);
  } catch {
    return null;
  }
}

function rememberThreadRoute(route: Route) {
  if (route.view === "settings") return;
  try {
    if (route.view === "thread") localStorage.setItem(LAST_THREAD_KEY, route.threadId);
    else localStorage.removeItem(LAST_THREAD_KEY);
  } catch {
    // Browser storage can be disabled.
  }
}

function initialDrawer(panel: string | null): RightDrawer | null {
  if (panel === "raw") return { kind: "raw" };
  if (panel === "changes") return { kind: "changes" };
  return null;
}

const firstRoute = routeFromLocation();

export const useStore = create<State>(() => ({
  connection: "connecting",
  detachPrompt: null,
  app: null,
  agents: [],
  agentsLoading: true,
  signIns: {},
  harnesses: [],
  projects: [],
  settings: null,
  threads: {},
  threadsLoaded: false,
  open: {},
  remote: null,
  route: firstRoute,
  opened: firstRoute.view === "thread" ? { threadId: firstRoute.threadId, above: null } : null,
  filters: sanitizeFilters(getPrefs().filters),
  projectExpanded: getPrefs().projectExpanded ?? {},
  rightDrawer: initialDrawer(new URLSearchParams(location.search).get("panel")),
  paletteOpen: new URLSearchParams(location.search).get("palette") === "1",
  find: null,
  mobileSidebarOpen: new URLSearchParams(location.search).get("sidebar") === "1",
  drafts: {},
  unconfirmedDrafts: {},
  sideQuestions: {},
  sideDrafts: {},
  questionDrafts: {},
  changingOptions: {},
  authLost: false,
  threadsCursor: null,
  projectCursors: {},
  loadingMore: false,
  refreshingThreads: false,
  catalogEpoch: 0,
  loadingProjects: new Set<string>(),
  unreadCompleted: getStoredUnreadCompleted(),
  gitStatus: {},
  worktrees: {},
  voice: null,
  voiceProgress: null,
  updateCheck: null,
  updateChecking: false,
  updateInstalling: false,
  updateConfirm: false,
  updateProgress: null,
}));

const set = useStore.setState;
const get = useStore.getState;

function sortItems(items: Item[]) {
  return items.sort((a, b) => a.ordinal - b.ordinal);
}

export const itemListChanges = new WeakMap<Item[], { previous: WeakRef<Item[]>; from: number }>();

function upsertItem(items: Item[], item: Item, previous?: Item) {
  const previousOrdinal = previous?.ordinal ?? item.ordinal;
  let index = lowerBound(items, (entry) => entry.ordinal >= previousOrdinal);
  while (items[index]?.ordinal === previousOrdinal && items[index]?.id !== item.id) index++;
  if (items[index]?.id !== item.id) index = previous ? items.findIndex((entry) => entry.id === item.id) : -1;
  const next = items.slice();
  let from = index;
  if (index >= 0 && items[index]!.ordinal === item.ordinal) {
    next[index] = item;
  } else {
    if (index >= 0) next.splice(index, 1);
    const insertion = lowerBound(next, (entry) => entry.ordinal > item.ordinal);
    next.splice(insertion, 0, item);
    from = index < 0 ? insertion : Math.min(index, insertion);
  }
  itemListChanges.set(next, { previous: new WeakRef(items), from });
  return next;
}

function patchOpen(threadId: string, patch: (thread: OpenThread) => Partial<OpenThread>) {
  const thread = get().open[threadId];
  if (!thread) return;
  const next = { ...thread, ...patch(thread) };
  set({ open: { ...get().open, [threadId]: next } });
  if (next.items !== thread.items && recentThreads.has(threadId)) trimRecentThreads();
}

const BUSY = new Set<ThreadSummary["status"]>(["running", "awaiting_input"]);

export function needsThreadAttention(thread: ThreadSummary) {
  return BUSY.has(thread.status) || hasUnseenFailure(thread);
}

/** The open conversation, and the child that the drawer beside it shows. */
function shownThreads() {
  const { route, rightDrawer } = get();
  if (route.view !== "thread" || !pageVisible()) return [];
  return rightDrawer?.kind === "child" ? [route.threadId, rightDrawer.threadId] : [route.threadId];
}

function isThreadVisible(threadId: string) {
  return shownThreads().includes(threadId);
}

/** What the host opens is on its own screen, which can be far from here. */
function sayOpenedThere() {
  const { app } = get();
  if (app?.remoteClient) toast.info(translate(resolvedLanguage(usePrefs.getState().language), "open.there", { computer: app.hostname }));
}

function alertThread(thread: ThreadSummary, kind: NotificationKind, key: "notify.finished" | "notify.needsInput" | "notify.failed") {
  const { app, settings } = get();
  const notif = resolvedNotificationSettings(settings);
  if (hasSound(notif.mode)) void playNotificationChime(kind);
  if (!app || app.remoteClient || !hasPopup(notif.mode)) return;
  const lang = resolvedLanguage(usePrefs.getState().language);
  void client()
    .request("app.notify", { title: thread.title, body: translate(lang, key), threadId: thread.id })
    .catch(() => undefined);
}

function markUnread(threadId: string) {
  if (isThreadVisible(threadId) || get().unreadCompleted[threadId]) return;
  badgeClearedOnFocus = false;
  const unreadCompleted = { ...get().unreadCompleted, [threadId]: true };
  set({ unreadCompleted });
  saveUnreadCompleted(unreadCompleted);
}

function noticeCompletion(thread: ThreadSummary) {
  if (!get().threadsLoaded || !tellsUser(thread) || isExcludedCodexThread(thread)) return;
  const current = get().threads[thread.id] ?? get().open[thread.id]?.summary;
  if (thread.archived || current?.archived) return;
  const notif = resolvedNotificationSettings(get().settings);
  const visible = isThreadVisible(thread.id);
  markUnread(thread.id);
  if (notif.onComplete && (!notif.backgroundOnly || !visible)) {
    alertThread(thread, "complete", "notify.finished");
  }
}

/** One shows again when Arco takes back a message of its own that the agent did not want yet. */
const alertedFailures = new Set<string>();

function noticeTransitions(threads: ThreadSummary[]) {
  if (!get().threadsLoaded) return;
  const notif = resolvedNotificationSettings(get().settings);
  for (const thread of threads) {
    const before = get().threads[thread.id] ?? get().open[thread.id]?.summary;
    if (!before) continue;
    // The answer can be read now. An alert waits for the end of the turn, which a hook can still
    // put off.
    if (thread.afterAnswer && !before.afterAnswer && !thread.archived && tellsUser(thread)) markUnread(thread.id);
    // An answer has to come from the user, whoever started the session.
    if (before.status === thread.status || (!tellsUser(thread) && thread.status !== "awaiting_input")) continue;
    const visible = isThreadVisible(thread.id);
    const shouldAlert = !notif.backgroundOnly || !visible;
    if (thread.status === "awaiting_input") {
      if (notif.onInput && shouldAlert) alertThread(thread, "input", "notify.needsInput");
    } else if (hasUnseenFailure(thread) && !alertedFailures.has(thread.unseenFailureId!)) {
      alertedFailures.add(thread.unseenFailureId!);
      if (notif.onError && shouldAlert) alertThread(thread, "error", "notify.failed");
    }
  }
}

function clearUnread(threadId: string) {
  if (!get().unreadCompleted[threadId]) return;
  const unreadCompleted = { ...get().unreadCompleted };
  delete unreadCompleted[threadId];
  set({ unreadCompleted });
  saveUnreadCompleted(unreadCompleted);
}

const seenFailures = new Set<string>();

/** The user looks at these conversations: nothing has to remind of their answer or failure. */
function seeOpen() {
  const { threads, connection } = get();
  for (const threadId of shownThreads()) {
    clearUnread(threadId);
    const thread = threads[threadId];
    const failureId = thread && hasUnseenFailure(thread) ? thread.unseenFailureId : null;
    if (!thread || !failureId || seenFailures.has(failureId) || connection !== "open") continue;
    seenFailures.add(failureId);
    void acknowledgeFailure(thread.id, failureId).catch(() => undefined);
  }
}

async function acknowledgeFailure(threadId: string, failureId: string) {
  const { thread } = await client().request("threads.acknowledgeFailure", { threadId, failureId });
  const current = get().threads[threadId] ?? get().open[threadId]?.summary;
  if (current?.unseenFailureId === failureId) mergeSummaries([thread]);
}

let summaryVersion = 0;
const summaryUpdatedAt = new Map<string, number>();
const summaryRemovedAt = new Map<string, number>();

export function isThreadRemoved(id: string) {
  return summaryRemovedAt.has(id);
}

// The open subscription and the catalogue can deliver the same summary independently.
function sameSummary(a: ThreadSummary | undefined, b: ThreadSummary) {
  if (!a || a === b) return a === b;
  if (a.updatedAt !== b.updatedAt || a.status !== b.status) return false;
  const keys = Object.keys(b) as (keyof ThreadSummary)[];
  return keys.length === Object.keys(a).length && keys.every((key) =>
    a[key] === b[key] || (typeof b[key] === "object" && JSON.stringify(a[key]) === JSON.stringify(b[key])),
  );
}

function mergeSummaries(threads: ThreadSummary[], stale?: string[]) {
  threads = threads.filter((thread) => !isExcludedCodexThread(thread));
  if (threads.length === 0 && !stale?.length) return;
  noticeTransitions(threads);
  const version = ++summaryVersion;
  const state = get();
  let next = state.threads;
  let open = state.open;
  let unreadCompleted = state.unreadCompleted;
  if (stale?.length) {
    next = { ...next };
    for (const id of stale) delete next[id];
  }
  for (const thread of threads) {
    // Even a duplicate protects this row from an older in-flight catalogue read.
    summaryUpdatedAt.set(thread.id, version);
    summaryRemovedAt.delete(thread.id);
    const previous = next[thread.id];
    if (!sameSummary(previous, thread)) {
      if (next === state.threads) next = { ...next };
      next[thread.id] = thread;
    }
    const view = open[thread.id];
    if (view && view.summary !== next[thread.id]) {
      if (open === state.open) open = { ...open };
      open[thread.id] = { ...view, summary: next[thread.id]! };
    }
    if (thread.archived && unreadCompleted[thread.id]) {
      if (unreadCompleted === state.unreadCompleted) unreadCompleted = { ...unreadCompleted };
      delete unreadCompleted[thread.id];
    }
  }
  if (next === state.threads && open === state.open && unreadCompleted === state.unreadCompleted) return;
  set({ threads: next, open, unreadCompleted });
  if (unreadCompleted !== state.unreadCompleted) saveUnreadCompleted(unreadCompleted);
}

function applyThreadEvent(threadId: string, stream: NonNullable<ReturnType<typeof threadEvents.get>>, event: ThreadEvent) {
  switch (event.type) {
    case "item_added":
    case "item_updated": {
      const previous = stream.items.get(event.item.id);
      const item = previous && (itemPageSeq.get(previous) ?? -1) >= stream.seq ? previous : event.item;
      const open = get().open[threadId];
      const outside = !previous && open?.hasMore && item.ordinal < (open.items[0]?.ordinal ?? 0);
      if (outside) olderReads.get(threadId)?.changes.note(item.id, stream.seq);
      // The pending request dock is maintained separately from the loaded rows.
      if ((outside || item === previous) && item.type !== "request") return;
      stream.changed.delete(event.item.id);
      if (item.type === "request" && item.resolution) {
        actions.updateQuestionDraft(threadId, item.id, null);
      }
      patchOpen(threadId, (thread) => {
        if (item.type === "request") {
          const pendingRequests = thread.pendingRequests.filter((request) => request.id !== item.id);
          if (!item.resolution) {
            pendingRequests.push(item);
            sortItems(pendingRequests);
          }
          // An older request may be visible in the dock but outside the current history page.
          if (outside || item === previous) return { pendingRequests };
          stream.items.set(item.id, item);
          return { pendingRequests, items: upsertItem(thread.items, item, previous) };
        }
        stream.items.set(item.id, item);
        return { items: upsertItem(thread.items, item, previous) };
      });
      break;
    }
    case "text_delta": {
        if (!event.delta) return;
        const item = stream.changed.get(event.itemId) ?? stream.items.get(event.itemId);
        if (!item) olderReads.get(threadId)?.changes.note(event.itemId, stream.seq);
        if (!item || (itemPageSeq.get(item) ?? -1) >= stream.seq) return;
        let updated: Item;
        if (item.type === "agent_message" || item.type === "reasoning") {
          updated = { ...item, text: item.text + event.delta };
        } else if (item.type === "tool_call") {
          const content = item.content.slice();
          const first = content[0];
          const last = content.at(-1);
          if (first?.type === "terminal") content[0] = { ...first, output: first.output + event.delta };
          else if (last?.type === "text") content[content.length - 1] = { ...last, text: last.text + event.delta };
          else content.push({ type: "text", text: event.delta });
          updated = { ...item, content };
        } else {
          return;
        }
        if ((updated.type === "agent_message" || updated.type === "reasoning") && !updated.streaming) {
          stream.items.set(updated.id, updated);
          stream.changed.delete(updated.id);
          patchOpen(threadId, (thread) => ({ items: upsertItem(thread.items, updated, item) }));
        } else {
          trackTextDelta(item, updated, event.delta);
          emitLiveText(threadId, updated);
        }
      break;
    }
    case "summary":
      mergeSummaries([event.thread]);
      break;
    case "options":
      patchOpen(threadId, () => ({ options: event.options }));
      break;
    case "commands":
      patchOpen(threadId, () => ({ commands: event.commands }));
      break;
    case "usage":
      patchOpen(threadId, () => ({ usage: event.usage }));
      break;
    case "queue":
      patchOpen(threadId, () => ({ queue: event.messages }));
      break;
  }
}

function viewingThread(id: string) {
  return refs.has(id) || (!recentThreads.has(id) && (opening.has(id) || !!get().open[id]));
}

function handleEvent(event: ServerEvent) {
  handlePastEvent(event, viewingThread);
  switch (event.event) {
    case "thread.event": {
      const { threadId, seq } = event.data;
      const thread = threadEvents.get(threadId);
      if (!thread || seq <= thread.seq) return;
      if (seq !== thread.seq + 1) {
        void actions.openThread(threadId, true);
        return;
      }
      thread.seq = seq;
      applyThreadEvent(threadId, thread, event.data.event);
      break;
    }
    case "threads.upserted":
      mergeSummaries(event.data.threads);
      break;
    case "thread.completed":
      noticeCompletion(event.data.thread);
      break;
    case "workflows.updated":
      upsertRun(event.data.run);
      break;
    case "threads.removed": {
      const version = ++summaryVersion;
      const threads = { ...get().threads };
      const sideDrafts = { ...get().sideDrafts };
      const questionDrafts = { ...get().questionDrafts };
      const unreadCompleted = { ...get().unreadCompleted };
      let unreadChanged = false;
      for (const id of event.data.threadIds) {
        delete threads[id];
        delete sideDrafts[id];
        delete questionDrafts[id];
        summaryUpdatedAt.delete(id);
        summaryRemovedAt.set(id, version);
        if (unreadCompleted[id]) {
          delete unreadCompleted[id];
          unreadChanged = true;
        }
      }
      set({ threads, sideDrafts, questionDrafts, ...(unreadChanged ? { unreadCompleted } : {}) });
      if (unreadChanged) saveUnreadCompleted(unreadCompleted);
      for (const id of event.data.threadIds) {
        if (opening.has(id) || get().open[id] || createdSubscriptions.has(id)) actions.closeThread(id, true);
      }
      const { route, rightDrawer } = get();
      if (route.view === "thread" && event.data.threadIds.includes(route.threadId)) {
        actions.navigate({ view: "empty" }, true);
      } else if (rightDrawer?.kind === "child" && event.data.threadIds.includes(rightDrawer.threadId)) {
        actions.closeDrawer();
      }
      break;
    }
    case "agents.updated":
      set({ agents: event.data.agents, agentsLoading: false });
      break;
    case "agents.signIn": {
      const { agentId, signIn } = event.data;
      const others = Object.entries(get().signIns).filter(([id]) => id !== agentId);
      set({ signIns: Object.fromEntries(signIn ? [...others, [agentId, signIn]] : others) });
      break;
    }
    case "harnesses.updated":
      set({ harnesses: event.data.harnesses });
      break;
    case "settings.changed":
      void hostSettings.changed().catch(() => undefined);
      break;
    case "projects.updated":
      set({ projects: event.data.projects });
      break;
    case "remote.updated":
      set({ remote: event.data.status });
      break;
    case "app.navigate":
      actions.navigate({ view: "thread", threadId: event.data.threadId });
      break;
    case "voice.progress":
      set({ voiceProgress: event.data });
      if (event.data.done) void actions.refreshVoice();
      break;
    case "update.progress":
      set({
        updateProgress: event.data,
        updateConfirm: false,
        updateInstalling: !event.data.done,
      });
      if (event.data.error) toast.error(event.data.error);
      break;
    case "index.progress":
      break;
    case "app.resync":
      void loadLists().catch((error) => toast.error(errorMessage(error)));
      if (useWorkflows.getState().loaded) void workflowActions.load();
      for (const id of Object.keys(get().open)) void actions.openThread(id, true).catch(() => undefined);
      break;
  }
}

const FIRST_PAGE = 500;
const PROJECT_PAGE = 200;
let threadsLoadGen = 0;
let threadsDepth = 1;
const projectPages = new ProjectPages();
const projectDepth = new Map<string, number>();
let projectFilter = "";

function mergePage(rows: ThreadSummary[], started: number) {
  mergeSummaries(rows.filter((t) =>
    (summaryRemovedAt.get(t.id) ?? 0) <= started && (summaryUpdatedAt.get(t.id) ?? 0) <= started));
}

async function loadThreads(sidebarReady?: Promise<void>) {
  const generation = ++threadsLoadGen;
  projectPages.reset();
  childLoads.clear();
  set({ refreshingThreads: true, loadingMore: false, catalogEpoch: generation });
  try {
    await refreshThreads(generation, sidebarReady);
  } finally {
    if (generation === threadsLoadGen) set({ refreshingThreads: false, loadingProjects: new Set<string>() });
  }
}

/** What the host has of these sessions now. One that is gone is null, and one that could not be asked
 *  for has no entry. */
async function lookupThreads(ids: string[]) {
  const found = new Map<string, ThreadSummary | null>();
  const parts: string[][] = [];
  for (let at = 0; at < ids.length; at += THREAD_LOOKUP_LIMIT) parts.push(ids.slice(at, at + THREAD_LOOKUP_LIMIT));
  await Promise.all(parts.map(async (threadIds) => {
    const answer = await client().request("threads.lookup", { threadIds }).catch(() => null);
    if (!answer) return;
    for (const id of threadIds) found.set(id, null);
    for (const thread of answer.threads) found.set(thread.id, thread);
  }));
  return found;
}

async function refreshThreads(generation: number, sidebarReady?: Promise<void>) {
  const startedVersion = summaryVersion;
  const before = get().threads;
  const api = client();
  const listParams = rootListParams();
  const filter = JSON.stringify(listParams);
  if (filter !== projectFilter) {
    projectFilter = filter;
    threadsDepth = 1;
    projectDepth.clear();
    set({ loadingProjects: new Set<string>(), projectCursors: {}, threadsCursor: null });
  }
  const [page, active, known] = await Promise.all([
    readThreadPages(
      (cursor) => api.request("threads.list", { ...listParams, limit: FIRST_PAGE, ...(cursor ? { cursor } : {}) }),
      threadsDepth, () => generation === threadsLoadGen,
    ),
    api.request("threads.active", {}).catch((error: unknown) => {
      if (error instanceof RpcFailure && error.code === "not_found") return { threads: [] };
      throw error;
    }),
    // Neither list has a child that is over, nor a conversation that the filter leaves out, and nobody
    // told of their end while the connection was gone.
    lookupThreads(Object.values(before).filter(needsThreadAttention).map((thread) => thread.id)),
  ]);
  if (!page || generation !== threadsLoadGen) return;

  // Root cursors and per-folder cursors belong to the same refresh generation.
  const windows = new Map<string, NonNullable<Awaited<ReturnType<typeof readThreadPages>>>>();
  const failed = new Set<string>();
  const pending = get().loadingProjects;
  const paths = new Set([...projectDepth.keys(), ...pending]);
  if (page.nextCursor && paths.size) {
    await Promise.all(Array.from(paths, (path) => projectPages.request(path, async (current) => {
      const depth = (projectDepth.get(path) ?? 0) + Number(pending.has(path));
      try {
        const window = await readThreadPages((cursor) => api.request("threads.list", {
          ...listParams, projectPath: path, limit: PROJECT_PAGE, ...(cursor ? { cursor } : {}),
        }), depth, current);
        if (window) windows.set(path, window);
      } catch (error) {
        if (!current()) return;
        failed.add(normalizePathKey(path));
        toast.error(errorMessage(error), {
          label: translate(resolvedLanguage(usePrefs.getState().language), "common.retry"),
          onClick: () => void loadThreads().catch((e) => toast.error(errorMessage(e))),
        });
      }
    })));
    if (generation !== threadsLoadGen) return;
  }

  const extraById = new Map<string, ThreadSummary>();
  // The lists above have no children, so what they lack can still exist.
  let extraScanComplete = false;
  const knownIds = new Set<string>([
    ...page.threads.map((thread) => thread.id),
    ...active.threads.map((thread) => thread.id),
    ...known.keys(),
  ]);
  const missingUnread = new Set(
    Object.entries(get().unreadCompleted)
      .filter(([id, flag]) => flag && !knownIds.has(id) && (summaryUpdatedAt.get(id) ?? 0) <= startedVersion)
      .map(([id]) => id),
  );
  if (missingUnread.size > 0) {
    let cursor: string | undefined;
    for (let pages = 0; pages < 4 && missingUnread.size > 0; pages++) {
      const scan = await api
        .request("threads.list", {
          includeArchived: true,
          includeChildren: true,
          includeInternal: true,
          limit: FIRST_PAGE,
          ...(cursor ? { cursor } : {}),
        })
        .catch(() => null);
      if (generation !== threadsLoadGen) return;
      if (!scan) break;
      for (const thread of scan.threads) {
        if (missingUnread.delete(thread.id)) extraById.set(thread.id, thread);
      }
      if (!scan.nextCursor) {
        extraScanComplete = true;
        break;
      }
      cursor = scan.nextCursor;
    }
  }

  if (sidebarReady) await sidebarReady;
  if (generation !== threadsLoadGen) return;
  const latest = get().threads;
  const open = get().open;
  const removedDuringLoad = (id: string) => (summaryRemovedAt.get(id) ?? 0) > startedVersion;
  const keepNewer = (thread: ThreadSummary) =>
    (summaryUpdatedAt.get(thread.id) ?? 0) > startedVersion && latest[thread.id] ? latest[thread.id]! : thread;

  const map: Record<string, ThreadSummary> = {};
  const projectCursors: State["projectCursors"] = {};
  const inProgress = (thread: ThreadSummary) => !thread.parent && (needsThreadAttention(thread) || thread.live);
  for (const thread of Object.values(latest)) {
    const now = known.get(thread.id);
    if (now !== undefined) {
      if (now && !isExcludedCodexThread(now)) map[now.id] = keepNewer(now);
    } else if (thread.parent || inProgress(thread) || (failed.size && failed.has(normalizePathKey(thread.cwd)))) map[thread.id] = thread;
  }
  for (const path of paths) {
    const window = windows.get(path);
    if (!window) {
      if (!page.nextCursor) projectDepth.delete(path);
      else if (Object.hasOwn(get().projectCursors, path)) projectCursors[path] = get().projectCursors[path]!;
      continue;
    }
    projectDepth.set(path, window.pages);
    projectCursors[path] = window.nextCursor;
    for (const thread of window.threads) if (!isExcludedCodexThread(thread) && !removedDuringLoad(thread.id)) map[thread.id] = keepNewer(thread);
  }
  for (const { summary } of Object.values(open)) {
    if (inProgress(summary) && known.get(summary.id) !== null && !removedDuringLoad(summary.id)) map[summary.id] ??= keepNewer(summary);
  }
  for (const thread of page.threads) if (!isExcludedCodexThread(thread) && !removedDuringLoad(thread.id)) map[thread.id] = keepNewer(thread);
  for (const thread of active.threads) if (!isExcludedCodexThread(thread) && !removedDuringLoad(thread.id)) map[thread.id] = keepNewer(thread);
  for (const [id, ver] of summaryUpdatedAt) {
    if (ver > startedVersion && latest[id] && !removedDuringLoad(id)) map[id] = latest[id]!;
  }

  const unreadCompleted = { ...get().unreadCompleted };
  let unreadChanged = false;
  for (const [id, flag] of Object.entries(unreadCompleted)) {
    if (!flag) continue;
    const verified = map[id] ?? (extraById.has(id) ? keepNewer(extraById.get(id)!) : undefined);
    if (verified) {
      if (verified.archived || !keepsUnread(verified) || isExcludedCodexThread(verified)) {
        delete unreadCompleted[id];
        unreadChanged = true;
      } else {
        map[id] ??= verified;
      }
    } else if (extraScanComplete || removedDuringLoad(id) || known.get(id) === null) {
      delete unreadCompleted[id];
      unreadChanged = true;
    } else if (latest[id] && !latest[id]!.archived) {
      map[id] ??= latest[id]!;
    }
  }
  threadsDepth = page.pages;
  set({
    threads: map,
    threadsLoaded: true,
    threadsCursor: page.nextCursor,
    projectCursors,
    ...(unreadChanged ? { unreadCompleted } : {}),
  });
  if (unreadChanged) saveUnreadCompleted(unreadCompleted);
  // `thread.completed` is not sent again to a client that was away.
  for (const thread of [...page.threads, ...known.values()]) {
    if (thread && map[thread.id] && endedSince(before[thread.id], thread) && !thread.archived && tellsUser(thread)) markUnread(thread.id);
  }
}

/** Whether a turn that was under way is done. An older host says only of a child that it was stopped. */
function endedSince(before: ThreadSummary | undefined, now: ThreadSummary) {
  return !!before && BUSY.has(before.status) && now.status === "idle" && now.lastTurn?.stopReason !== "cancelled";
}

let agentsInflight: Promise<AgentInfo[]> | null = null;
const hostSettings = settingsReads({
  read: () => client().request("settings.get", {}),
  shown: () => get().settings,
  show: (settings) => set({ settings }),
});
const fetchSettings = hostSettings.fetch;

function fetchAgents(refresh: boolean): Promise<AgentInfo[]> {
  if (!refresh && agentsInflight) return agentsInflight;
  set({ agentsLoading: true });
  const promise = client()
    .request(refresh ? "agents.refresh" : "agents.list", {})
    .then(({ agents, signIns }) => {
      const running = (signIns ?? []).map((signIn) => [signIn.agentId, signIn] as const);
      set({ agents, agentsLoading: false, signIns: Object.fromEntries(running) });
      return agents;
    })
    .finally(() => {
      if (agentsInflight === promise) agentsInflight = null;
      set({ agentsLoading: false });
    });
  if (!refresh) agentsInflight = promise;
  return promise;
}

async function loadLists() {
  const api = client();
  const previousSettings = get().settings;
  void fetchAgents(false).catch((error) => toast.error(errorMessage(error)));
  const sidebarReady = Promise.all([
    api.request("projects.list", {}),
    fetchSettings().catch(() => null),
  ]).then(([{ projects }, settings]) =>
    set({ projects, ...(settings && get().settings === previousSettings ? { settings } : {}) }),
  );
  await Promise.all([
    sidebarReady,
    loadThreads(sidebarReady),
    api.request("voice.status", {}).then((voice) => set({ voice })).catch(() => undefined),
  ]);
}

export function isExcludedCodexThread(thread: Pick<ThreadSummary, "agentId" | "origin" | "source">) {
  return harnessOf(thread.agentId) === "codex" && (
    thread.source === "cloud" ||
    thread.origin === "chatgpt" ||
    thread.origin === "Codex desktop catalog (cloud)" ||
    thread.origin === "Codex desktop catalog (remote)"
  );
}

/** Sidebar lists hold root threads only, so child sessions never eat into a page. */
function rootListParams() {
  const { showInternal, sources } = get().filters;
  return {
    includeArchived: true,
    includeChildren: false,
    includeInternal: showInternal,
    ...(sources.length > 0 ? { sources } : {}),
  };
}

const childLoads = new Map<string, Promise<ThreadSummary[]>>();
function loadChildren(threadId: string) {
  const pending = childLoads.get(threadId);
  if (pending) return pending;
  const started = summaryVersion;
  const api = client();
  const generation = threadsLoadGen;
  const current = () => generation === threadsLoadGen && (summaryRemovedAt.get(threadId) ?? 0) <= started;
  const rows: ThreadSummary[] = [];
  const task = readThreadPages(
    (cursor) => api.request("threads.list", {
      parentId: threadId, includeChildren: true, includeInternal: true, includeArchived: true,
      limit: PROJECT_PAGE, ...(cursor ? { cursor } : {}),
    }),
    Infinity, current, rows,
  ).then((page) => {
      if (!page || !current()) return [];
      const ids = new Set(rows.map((row) => row.id));
      const stale: string[] = [];
      for (const thread of Object.values(get().threads)) {
        if (thread.parent?.threadId === threadId && !ids.has(thread.id) && (summaryUpdatedAt.get(thread.id) ?? 0) <= started) stale.push(thread.id);
      }
      const visible = rows.filter((row) => !isExcludedCodexThread(row));
      mergeSummaries(visible.filter((row) => (summaryRemovedAt.get(row.id) ?? 0) <= started && (summaryUpdatedAt.get(row.id) ?? 0) <= started), stale);
      return visible;
    }, (error: unknown) => {
      if (!current()) return [];
      if (rows.length) mergePage(rows, started);
      throw error;
    })
    .finally(() => {
      if (childLoads.get(threadId) === task) childLoads.delete(threadId);
    });
  childLoads.set(threadId, task);
  return task;
}

let prefsLoaded = false;
let prefsLoading: Promise<void> | undefined;

async function loadPrefs() {
  const api = client();
  const remote = await api
    .request("prefs.get", {})
    .then(({ prefs }) => (prefs && typeof prefs === "object" && !Array.isArray(prefs) ? (prefs as PrefsData) : null))
    .catch(() => undefined);
  if (remote === undefined) return;
  const prefs = connectPrefs(remote, (prefs) => api.request("prefs.set", { prefs: prefs as never }));
  set({
    projectExpanded: prefs.projectExpanded ?? get().projectExpanded,
    filters: sanitizeFilters(prefs.filters),
    unreadCompleted: { ...getStoredUnreadCompleted(), ...get().unreadCompleted },
  });
  prefsLoaded = true;
}

async function syncLists() {
  if (prefsLoaded) {
    flushPrefs();
  } else {
    prefsLoading ??= loadPrefs().finally(() => { prefsLoading = undefined; });
    await prefsLoading;
  }
  if (get().connection === "open") await loadLists();
}

let started = false;
let updateCheckTimer: ReturnType<typeof setTimeout> | null = null;
let updateCheckDone = false;
let updateConnection = 0;
let badgeClearedOnFocus = false;
let lastBadgeCount: number | null = null;

function syncBadge() {
  const { app, threads, unreadCompleted, settings, connection } = get();
  if (!app) return;
  const notif = resolvedNotificationSettings(settings);
  const effectiveUnread = notif.badgeClear === "on_window_focus" && badgeClearedOnFocus ? {} : unreadCompleted;
  const count = computeBadgeCount(threads, effectiveUnread, notif);
  if (lastBadgeCount === count) return;
  lastBadgeCount = count;
  if (!app.remoteClient && connection === "open") {
    void client().request("app.setBadge", { count }).catch(() => undefined);
  } else {
    setBrowserBadge(count);
  }
}

export function startSync() {
  if (started) return;
  started = true;
  const initialRoute = get().route;
  let pendingRestore = initialRoute.view === "empty" && location.pathname === "/" ? lastThread() : null;
  if (initialRoute.view === "thread") rememberThreadRoute(initialRoute);
  useStore.subscribe((state, previous) => {
    if (state.route !== previous.route) {
      pendingRestore = null;
      if (state.route.view !== "thread" || state.route.threadId !== restoringThreadId) restoringThreadId = null;
      rememberThreadRoute(state.route);
    }
    if (state.app !== previous.app || state.connection !== previous.connection ||
        state.threads !== previous.threads || state.unreadCompleted !== previous.unreadCompleted ||
        state.settings !== previous.settings) syncBadge();
    if (state.route === previous.route && state.threads === previous.threads && state.rightDrawer === previous.rightDrawer &&
        state.unreadCompleted === previous.unreadCompleted && state.connection === previous.connection) return;
    // What was under way when the connection ended may not have arrived.
    if (state.connection !== previous.connection) seenFailures.clear();
    const { opened, threads } = state;
    const open = opened?.above ? threads[opened.threadId] : undefined;
    // Working again, it goes to its project, and stays there when it is done.
    if (opened && open && isRunning(open)) set({ opened: { ...opened, above: null } });
    seeOpen();
  });
  const unlock = () => unlockNotificationAudio();
  window.addEventListener("pointerdown", unlock, { once: true, passive: true });
  window.addEventListener("keydown", unlock, { once: true, passive: true });
  const api = client();
  api.onEvent(handleEvent);
  api.onStatus((status, { info, reconnected }) => {
    const previous = get().app;
    const drafts = info?.remoteClient && !previous ? restorePairedDrafts() : undefined;
    set({ connection: status, ...(info ? { app: info } : {}), ...(drafts ? { drafts } : {}) });
    if (status === "closed" || (info && previous)) {
      updateConnection++;
      // An update ends the core that reported on it. A download that goes on reports again.
      set({ updateProgress: null, updateInstalling: false, updateChecking: false, updateConfirm: false });
      if (info && previous && info.version !== previous.version) {
        updateCheckDone = false;
        set({ updateCheck: null });
      }
    }
    if (status === "closed") {
      // app.resync also reports a reconnect, but keeps the socket and its subscriptions.
      createdSubscriptions.clear();
      authApi()
        .session()
        .then((session) => {
          if (session !== null) return;
          if (get().app?.remoteClient) {
            draftStorageKey = null;
            legacyDrafts.clear();
            sendAttempts.clear();
            set({ authLost: true, drafts: {}, unconfirmedDrafts: {}, sideDrafts: {}, questionDrafts: {} });
          } else {
            set({ authLost: true });
          }
        })
        .catch(() => undefined);
    }
    if (status !== "open") return;
    lastReportedPresence = undefined;
    reportPresence();
    lastBadgeCount = null;
    syncBadge();
    void syncLists().catch((error) => toast.error(errorMessage(error)));
    // The run on screen is read again first, whatever its place in the list and whatever it was
    // when the connection dropped: it may have moved on meanwhile.
    const route = get().route;
    if (route.view === "workflow" && route.runId) void workflowActions.get(route.runId);
    if (useWorkflows.getState().loaded) void workflowActions.load();
    if (info && hasFullAccess(info) && !updateCheckDone && !updateCheckTimer) {
      updateCheckTimer = setTimeout(() => {
        updateCheckTimer = null;
        if (get().connection !== "open" || !hasFullAccess(get().app)) return;
        void actions.checkUpdate(true).then((result) => {
          if (!result) return;
          updateCheckDone = true;
          if (result.available && result.latestVersion) {
            const lang = resolvedLanguage(usePrefs.getState().language);
            toast.info(translate(lang, "update.availableToast", { version: `v${result.latestVersion}` }));
          }
        });
      }, 4500);
    }
    if (reconnected) for (const id of Object.keys(get().open)) void actions.openThread(id, true).catch(() => undefined);
  });
  api.start();
  window.addEventListener("popstate", () => {
    set(routePatch(routeFromLocation()));
  });
  const seen = () => {
    if (!pageVisible()) return;
    if (pendingRestore) {
      restoringThreadId = pendingRestore;
      actions.navigate({ view: "thread", threadId: pendingRestore }, true);
    }
    const notif = resolvedNotificationSettings(get().settings);
    if (notif.badgeClear === "on_window_focus") {
      if (!badgeClearedOnFocus) {
        badgeClearedOnFocus = true;
        syncBadge();
      }
    }
    seeOpen();
  };
  document.addEventListener("visibilitychange", seen);
  document.addEventListener("visibilitychange", reportPresence);
  window.addEventListener("arco:window-visibility", reportPresence);
  window.addEventListener("arco:window-visibility", seen);
  window.addEventListener("focus", seen);
  if (pendingRestore && pageVisible()) seen();
}

let lastReportedPresence: boolean | undefined;

/** Tells the core whether this page is on screen. */
function reportPresence() {
  if (get().connection !== "open") return;
  const visible = pageVisible();
  if (lastReportedPresence === visible) return;
  lastReportedPresence = visible;
  void client()
    .request("app.presence", { visible })
    .catch(() => undefined);
}

/** What else changes when the route does: child drawers and find belong to the thread they were opened on. */
function routePatch(route: Route): Partial<State> {
  const { find, opened, route: previous } = get();
  const threadId = route.view === "thread" ? route.threadId : null;
  // Navigation can overtake the mount of a newly created thread.
  if (previous.view === "thread" && previous.threadId !== threadId &&
      createdSubscriptions.has(previous.threadId) && !refs.has(previous.threadId)) actions.closeThread(previous.threadId);
  return {
    route,
    opened: threadId === null ? null : opened?.threadId === threadId ? opened : openedNow(threadId),
    mobileSidebarOpen: false,
    ...(leavesChildDrawer(get().route, route) ? { rightDrawer: null } : {}),
    ...(find && (route.view !== "thread" || route.threadId !== find.threadId) ? { find: null } : {}),
  };
}

function leavesChildDrawer(from: Route, to: Route) {
  const drawer = get().rightDrawer;
  const kind = drawer?.kind;
  if (kind !== "child" && kind !== "children" && kind !== "side" && kind !== "files" && kind !== "preview" && !(drawer?.kind === "changes" && drawer.turnId)) return false;
  return from.view !== to.view || (from.view === "thread" && to.view === "thread" && from.threadId !== to.threadId);
}

const gitInflight = new Map<string, Promise<GitStatusResult | null>>();
const worktreeInflight = new Map<string, Promise<WorktreesResult | null>>();
const WORKTREE_PREFETCH_LIMIT = 2;
let worktreePrefetch = new Set<string>();
let prefetchRunning = 0;

function drainWorktreePrefetch() {
  while (prefetchRunning < WORKTREE_PREFETCH_LIMIT && worktreePrefetch.size > 0) {
    const cwd = worktreePrefetch.values().next().value!;
    worktreePrefetch.delete(cwd);
    if (get().worktrees[cwd] || worktreeInflight.has(cwd)) continue;
    prefetchRunning++;
    void actions.refreshWorktrees(cwd).finally(() => {
      prefetchRunning--;
      drainWorktreePrefetch();
    });
  }
}

function snapshotRequests(threadId: string, result: ThreadOpenResult) {
  const requests = result.pendingRequests ?? result.items.filter((item) => item.type === "request" && !item.resolution);
  const saved = get().questionDrafts[threadId];
  if (saved && result.pendingRequests) {
    for (const [id, draft] of Object.entries(saved)) {
      if (!requests.some((item) => item.type === "request" && item.id === id && item.requestId === draft.requestId)) {
        actions.updateQuestionDraft(threadId, id, null);
      }
    }
  }
  return sortItems(requests);
}

function applySnapshot(threadId: string, result: ThreadOpenResult) {
  generations.set(threadId, (generations.get(threadId) ?? 0) + 1);
  const previous = get().open[threadId];
  resetThreadEvents(threadId, result.items, result.seq);
  set({
    open: {
      ...get().open,
      [threadId]: {
        summary: result.thread,
        items: sortItems(result.items),
        pendingRequests: snapshotRequests(threadId, result),
        hasMore: result.hasMore,
        snapshotSeq: result.seq,
        options: result.options,
        commands: result.commands,
        usage: result.usage,
        queue: result.queue ?? [],
        scrollSignal: (previous?.scrollSignal ?? 0) + 1,
        loadingOlder: false,
      },
    },
    threads: { ...get().threads, [threadId]: result.thread },
  });
}

function threadCwd(threadId: string) {
  return get().open[threadId]?.summary.cwd ?? get().threads[threadId]?.cwd ?? null;
}

function places(): Places {
  const { filters, unreadCompleted, opened } = get();
  return { unreadCompleted, showArchived: filters.showArchived, showInternal: filters.showInternal, opened };
}

function openedNow(threadId: string): Opened {
  const { threads } = get();
  const thread = threads[threadId];
  return { threadId, above: thread ? needsUser(thread, places(), busyParents(threads).has(threadId)) : null };
}

/** Threads in sidebar order: those above the projects (same rule as the sidebar), then the pinned
 * and the newest, restricted to what the sidebar would list. Backs Alt+Arrow cycling and Alt+1..9
 * jumps. */
function sidebarOrder() {
  const { threads, filters, projects, settings } = get();
  const prefs = usePrefs.getState();
  const hidden = hiddenProjectKeys(projects);
  const disabled = (agentId: string) =>
    prefs.hideDisabledAgentHistory && settings?.agents[agentId]?.enabled === false && !filters.agentIds.includes(agentId);
  const { waiting, finished } = liftThreads(threads, places());
  const lifted = [...waiting, ...finished];
  const above = new Set(lifted.map((thread) => thread.id));
  const listed = Object.values(threads)
    .filter(
      (thread) =>
        !thread.parent &&
        !above.has(thread.id) &&
        (alwaysListed(thread) ||
          ((prefs.sidebarScope === "all" || thread.source === "arco") &&
            (filters.showArchived || !thread.archived) &&
            (filters.agentIds.length === 0 || filters.agentIds.includes(thread.agentId)) &&
            (filters.sources.length === 0 || filters.sources.includes(thread.source)) &&
            (!thread.internal || filters.showInternal || filters.sources.includes("exec")) &&
            (!isCatalogStub(thread) || filters.showInternal) &&
            (filters.showHidden || !hidden.has(normalizePathKey(thread.cwd))) &&
            !disabled(thread.agentId))),
    )
    .sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updatedAt - a.updatedAt);
  return { lifted, listed };
}

const opening = new Map<string, Promise<void>>();
/** A start or fork subscribes before the first snapshot, even if the open fails. */
const createdSubscriptions = new Set<string>();
function unsubscribe(threadId: string) {
  createdSubscriptions.delete(threadId);
  void client().request("threads.close", { threadId }).catch(() => undefined);
}

const refs = new Map<string, number>();
const RECENT_THREAD_TTL = 30_000;
const RECENT_THREAD_LIMIT = 3;
const RECENT_ITEM_LIMIT = RECENT_THREAD_LIMIT * THREAD_PAGE_SIZE;
const recentThreads = new Map<string, ReturnType<typeof setTimeout>>();

function forgetRecentThread(threadId: string) {
  clearTimeout(recentThreads.get(threadId));
  recentThreads.delete(threadId);
}

function trimRecentThreads() {
  const { open } = get();
  let items = 0;
  for (const id of recentThreads.keys()) items += open[id]?.items.length ?? 0;
  for (const id of recentThreads.keys()) {
    if (recentThreads.size <= RECENT_THREAD_LIMIT && items <= RECENT_ITEM_LIMIT) break;
    items -= open[id]?.items.length ?? 0;
    actions.closeThread(id);
  }
}
const sendAttempts = new Map<string, SendAttempt>();
let draftStorageKey: string | null = null;
// Older tabs stored a single object. Move each entry only when its draft changes.
const legacyDrafts = new Map<string, StoredDraft>();

function restorePairedDrafts() {
  legacyDrafts.clear();
  draftStorageKey = pairedDraftStorageKey(getSession());
  if (!draftStorageKey) return undefined;
  const drafts = new Map(Object.entries(get().drafts));
  try {
    const legacy = sessionStorage.getItem(draftStorageKey);
    if (legacy) {
      try {
        for (const [key, draft] of Object.entries(JSON.parse(legacy) as Record<string, StoredDraft>)) {
          legacyDrafts.set(key, draft);
        }
      } catch { /* An invalid legacy blob must not hide newer drafts. */ }
    }
    const stored = new Map(legacyDrafts);
    const prefix = draftStorageKey + ":";
    for (let i = 0; i < sessionStorage.length; i++) {
      const name = sessionStorage.key(i);
      if (!name?.startsWith(prefix)) continue;
      try {
        stored.set(name.slice(prefix.length), JSON.parse(sessionStorage.getItem(name) ?? "null"));
      } catch { /* Keep other drafts readable. */ }
    }
    for (const [key, draft] of stored) {
      if (!draft || typeof draft.text !== "string" || drafts.has(key)) continue;
      const reviews = Array.isArray(draft.reviews) ? draft.reviews.filter((note) =>
        note && typeof note.id === "string" && typeof note.path === "string" && typeof note.text === "string" &&
        Number.isInteger(note.startLine) && Number.isInteger(note.endLine)) : [];
      const replies = Array.isArray(draft.replies) ? draft.replies.filter((reply) =>
        reply && typeof reply.id === "string" && typeof reply.quote === "string" && typeof reply.text === "string") : [];
      if (!draft.text && !reviews.length && !replies.length) continue;
      const mentioned = Array.isArray(draft.mentioned)
        ? draft.mentioned.filter((path) => typeof path === "string")
        : [];
      drafts.set(key, { text: draft.text, mentioned, attachments: [], reviews, replies });
      if (typeof draft.pending?.id === "string" && typeof draft.pending.target === "string") {
        sendAttempts.set(key, { ...draft.pending, restored: true });
      }
    }
  } catch {
    return undefined;
  }
  return Object.fromEntries(drafts);
}

function persistPairedDraft(key: string) {
  if (!draftStorageKey) return;
  const name = draftStorageKey + ":" + key;
  const draft = get().drafts[key];
  try {
    if (legacyDrafts.delete(key)) {
      if (legacyDrafts.size) sessionStorage.setItem(draftStorageKey, JSON.stringify(Object.fromEntries(legacyDrafts)));
      else sessionStorage.removeItem(draftStorageKey);
    }
    if (draft && (draft.text || draft.reviews.length || draft.replies.length)) {
      const { text, mentioned, reviews, replies } = draft;
      sessionStorage.setItem(name, JSON.stringify({ text, mentioned, reviews, replies, pending: sendAttempts.get(key) }));
    } else sessionStorage.removeItem(name);
  } catch {
    try {
      sessionStorage.removeItem(name);
    } catch {
      return;
    }
  }
}

async function submitDraft<T>(
  key: string,
  target: string,
  request: (receipt: { clientMessageId: string; recoverOnly?: boolean }) => Promise<T>,
): Promise<T> {
  const previous = sendAttempts.get(key);
  const recoverOnly = previous && (previous.restored || previous.target === target);
  const attempt = recoverOnly ? previous : { id: randomId(), target };
  sendAttempts.set(key, attempt);
  persistPairedDraft(key);
  let uncertain = false;
  let deliveryUnknown = false;
  try {
    const result = await request({ clientMessageId: attempt.id, ...(recoverOnly ? { recoverOnly } : {}) });
    if (get().unconfirmedDrafts[key]) {
      const unconfirmedDrafts = { ...get().unconfirmedDrafts };
      delete unconfirmedDrafts[key];
      set({ unconfirmedDrafts });
    }
    return result;
  } catch (error) {
    if (error instanceof RpcFailure) {
      uncertain = error.code === "disconnected" || error.code === "delivery_unknown";
      if (error.code === "delivery_unknown") {
        deliveryUnknown = true;
        set({ unconfirmedDrafts: { ...get().unconfirmedDrafts, [key]: true } });
        const lang = resolvedLanguage(usePrefs.getState().language);
        throw new RpcFailure(error.code, translate(lang, "composer.deliveryUnknown"));
      }
    }
    throw error;
  } finally {
    if (!deliveryUnknown && get().unconfirmedDrafts[key] && !uncertain) {
      const unconfirmedDrafts = { ...get().unconfirmedDrafts };
      delete unconfirmedDrafts[key];
      set({ unconfirmedDrafts });
    }
    if (!uncertain && sendAttempts.get(key) === attempt) {
      sendAttempts.delete(key);
      persistPairedDraft(key);
    }
  }
}
/** Each threads.open gets a generation; a late answer to an older request is dropped. */
const generations = new Map<string, number>();
/** Views left while the thread was still loading; close its subscription once the open lands. */
const closeAfterOpen = new Set<string>();
const olderReads = new Map<string, { generation: number | undefined; promise: Promise<boolean>; changes: PageChanges }>();

function fetchOlderHistory(threadId: string, through?: number): Promise<boolean> {
  const generation = generations.get(threadId);
  const inflight = olderReads.get(threadId);
  if (inflight && inflight.generation === generation) return inflight.promise;
  const thread = get().open[threadId];
  const known = threadEvents.get(threadId)?.items;
  if (!thread?.hasMore || !known) return Promise.resolve(false);

  const isCurrent = () =>
    generations.get(threadId) === generation &&
    get().open[threadId] !== undefined &&
    threadEvents.get(threadId)?.items === known;

  const changes = new PageChanges();
  const fetchPage = (before: number, limit: number) => client().request("threads.items", {
    threadId, before, limit, snapshotSeq: thread.snapshotSeq, deferTerminalOutput: true,
  });
  const promise = readOlderBatch({
    before: thread.items[0]?.ordinal ?? Number.MAX_SAFE_INTEGER,
    loadedCount: thread.items.length,
    through,
    fetchPage,
    isCurrent,
    isKnown: (id) => known.has(id),
  }).then(async (batch) => {
    if (!batch || !isCurrent()) return false;
    // A later page can take long enough for an earlier one to change. Repair only its
    // original range, then check again without yielding before publishing the batch.
    const changed = () => new Error(translate(resolvedLanguage(usePrefs.getState().language), "review.stale"));
    let repaired = false;
    for (const [index, items] of batch.pages.entries()) {
      if (!changes.stale(items)) continue;
      const page = await fetchPage(items.at(-1)!.ordinal + 1, items.length);
      if (!isCurrent()) return false;
      if (page.items.length !== items.length || page.items.some((item, i) =>
        item.id !== items[i]!.id || item.ordinal !== items[i]!.ordinal)) throw changed();
      if (page.seq !== undefined) for (const item of page.items) itemPageSeq.set(item, page.seq);
      batch.pages[index] = page.items;
      repaired = true;
    }
    if (repaired && batch.pages.some((items) => changes.stale(items))) throw changed();
    patchOpen(threadId, (current) => ({
      items: prependHistory(current.items, batch.pages, known),
      hasMore: batch.hasMore,
      loadingOlder: false,
    }));
    return true;
  }).catch(async (error) => {
    if (!(error instanceof RpcFailure) || error.code !== "history_changed") throw error;
    if (isCurrent()) await (opening.get(threadId) ?? actions.openThread(threadId, true));
    return false;
  }).finally(() => {
    if (olderReads.get(threadId)?.promise !== promise) return;
    olderReads.delete(threadId);
    if (isCurrent() && get().open[threadId]?.loadingOlder) {
      patchOpen(threadId, () => ({ loadingOlder: false }));
    }
  });
  olderReads.set(threadId, { generation, promise, changes });
  patchOpen(threadId, () => ({ loadingOlder: true }));
  return promise;
}

/** The agent left processes running, and the user has not said yet that they may end. */
const isLeftover = (error: unknown): error is RpcFailure => error instanceof RpcFailure && error.code === "background_work";

export const actions = {
  navigate(route: Route, replace = false) {
    const url = routeToUrl(route);
    if (replace) history.replaceState(null, "", url);
    else if (url !== `${location.pathname}${location.search}`) history.pushState(null, "", url);
    set(routePatch(route));
  },

  /** Alt+ArrowUp/Down: previous/next sidebar-listed thread. */
  cycleThread(delta: 1 | -1) {
    const { lifted, listed } = sidebarOrder();
    const order = [...lifted, ...listed];
    if (order.length === 0) return;
    const route = get().route;
    const current = route.view === "thread" ? order.findIndex((thread) => thread.id === route.threadId) : -1;
    const next = order[(current + delta + order.length) % order.length]!;
    if (route.view !== "thread" || next.id !== route.threadId) actions.navigate({ view: "thread", threadId: next.id });
  },

  /** Alt+1..9: jump straight to the nth thread that waits for the user, finished or works. */
  jumpToActive(index: number) {
    const { lifted, listed } = sidebarOrder();
    const thread = [...lifted, ...listed.filter(isRunning)][index];
    if (thread) actions.navigate({ view: "thread", threadId: thread.id });
  },

  openRawDrawer() {
    set({ rightDrawer: { kind: "raw" } });
  },

  openChangesDrawer(turnId?: string, path?: string) {
    set({ rightDrawer: { kind: "changes", turnId, path } });
  },

  toggleChangesDrawer() {
    const drawer = get().rightDrawer;
    set({ rightDrawer: drawer?.kind === "changes" && !drawer.turnId ? null : { kind: "changes" } });
  },

  openChildrenDrawer(parentId: string) {
    set({ rightDrawer: { kind: "children", parentId } });
    void loadChildren(parentId).catch(() => undefined);
  },

  openChildDrawer(threadId: string, fromParentId?: string, launchParentId?: string) {
    set({ rightDrawer: { kind: "child", threadId, fromParentId, launchParentId } });
  },

  /** Every session linked to a parent, including ones no tool call points at. */
  fetchChildren(parentId: string): Promise<ThreadSummary[]> {
    return loadChildren(parentId);
  },

  toggleSidebar() {
    setSidebarCollapsed(!usePrefs.getState().sidebarCollapsed);
  },

  /** All that the sidebar lists as finished goes back to its project, also what is open. */
  readFinished() {
    const { threads, opened } = get();
    const unreadCompleted = { ...get().unreadCompleted };
    for (const { id } of liftThreads(threads, places()).finished) delete unreadCompleted[id];
    set({ unreadCompleted, opened: opened?.above === "finished" ? { ...opened, above: null } : opened });
    saveUnreadCompleted(unreadCompleted);
  },

  restoreUnread(threadId: string) {
    const thread = get().threads[threadId];
    if (!thread || thread.archived || !keepsUnread(thread) || isThreadVisible(threadId) || get().unreadCompleted[threadId]) return;
    badgeClearedOnFocus = false;
    const unreadCompleted = { ...get().unreadCompleted, [threadId]: true };
    set({ unreadCompleted });
    saveUnreadCompleted(unreadCompleted);
  },

  closeDrawer() {
    set({ rightDrawer: null });
  },

  toggleRawDrawer() {
    set({ rightDrawer: get().rightDrawer?.kind === "raw" ? null : { kind: "raw" } });
  },

  openThread(threadId: string, force = false): Promise<void> {
    void checkPast(threadId, force, true);
    if (!force && get().open[threadId]) return Promise.resolve();
    const inflight = opening.get(threadId);
    if (inflight && !force) return inflight;
    const generation = (generations.get(threadId) ?? 0) + 1;
    generations.set(threadId, generation);
    if (get().open[threadId]?.loadingOlder) patchOpen(threadId, () => ({ loadingOlder: false }));
    const promise = client()
      .request("threads.open", { threadId, limit: THREAD_PAGE_SIZE, deferTerminalOutput: true })
      .then((result) => {
        if (generations.get(threadId) !== generation) return;
        if (closeAfterOpen.has(threadId)) return;
        createdSubscriptions.delete(threadId);
        if (restoringThreadId === threadId) restoringThreadId = null;
        resetThreadEvents(threadId, result.items, result.seq);
        const { open, threads } = get();
        set({
          open: {
            ...open,
            [threadId]: {
              summary: result.thread,
              items: sortItems(result.items),
              pendingRequests: snapshotRequests(threadId, result),
              hasMore: result.hasMore,
              snapshotSeq: result.seq,
              options: result.options,
              commands: result.commands,
              usage: result.usage,
              queue: result.queue ?? [],
              scrollSignal: open[threadId]?.scrollSignal ?? 0,
              loadingOlder: false,
            },
          },
          ...(shallow(threads[threadId], result.thread) ? {} : { threads: { ...threads, [threadId]: result.thread } }),
        });
        if (recentThreads.has(threadId)) trimRecentThreads();
        if (result.thread.childCount > 0) void loadChildren(threadId).catch(() => undefined);
      })
      .catch((error) => {
        if (generations.get(threadId) !== generation) return;
        if (restoringThreadId === threadId && error instanceof RpcFailure && error.code === "not_found") {
          actions.navigate({ view: "empty" }, true);
          return;
        }
        toast.error(errorMessage(error));
        throw error;
      })
      .finally(() => {
        if (opening.get(threadId) !== promise) return;
        opening.delete(threadId);
        if (closeAfterOpen.delete(threadId)) unsubscribe(threadId);
      });
    opening.set(threadId, promise);
    return promise;
  },

  /** Keeps a thread open while at least one view shows it. */
  retain(threadId: string) {
    refs.set(threadId, (refs.get(threadId) ?? 0) + 1);
    forgetRecentThread(threadId);
    closeAfterOpen.delete(threadId);
    void actions.openThread(threadId).catch(() => undefined);
  },

  release(threadId: string, keepRecent = false) {
    const count = (refs.get(threadId) ?? 1) - 1;
    if (count > 0) {
      refs.set(threadId, count);
      return;
    }
    refs.delete(threadId);
    setTimeout(() => {
      if (refs.has(threadId) || recentThreads.has(threadId)) return;
      const { route, open } = get();
      const thread = open[threadId];
      if (keepRecent && route.view === "thread" && route.threadId !== threadId &&
          thread && thread.items.length <= RECENT_ITEM_LIMIT) {
        recentThreads.set(threadId, setTimeout(() => actions.closeThread(threadId), RECENT_THREAD_TTL));
        trimRecentThreads();
      } else {
        actions.closeThread(threadId);
      }
    }, 0);
  },

  closeThread(threadId: string, removed = false) {
    forgetRecentThread(threadId);
    // Older hosts can install an in-flight subscription after announcing removal.
    const cancelled = removed && opening.delete(threadId);
    if (cancelled) {
      generations.set(threadId, (generations.get(threadId) ?? 0) + 1);
      closeAfterOpen.delete(threadId);
    }
    const waitingForOpen = opening.has(threadId);
    if (waitingForOpen) closeAfterOpen.add(threadId);
    if (get().open[threadId]) {
      const open = { ...get().open };
      delete open[threadId];
      threadEvents.delete(threadId);
      set({ open });
    } else if (!cancelled && !createdSubscriptions.has(threadId)) return;
    if (!waitingForOpen) unsubscribe(threadId);
  },

  /** Reads ahead as one snapshot. A response from before a reopen or rollback is dropped. */
  async loadOlder(threadId: string): Promise<"loaded" | "failed" | "skipped"> {
    const generation = generations.get(threadId);
    try {
      return await fetchOlderHistory(threadId) ? "loaded" : "skipped";
    } catch (error) {
      if (generations.get(threadId) !== generation || !get().open[threadId]) return "skipped";
      toast.error(errorMessage(error));
      return "failed";
    }
  },

  /** Loads older pages until the item at `ordinal` is loaded or the history ends. */
  async loadThrough(threadId: string, ordinal: number) {
    const generation = generations.get(threadId);
    // A scroll request may already own the current batch. Wait for it before starting a jump
    // farther back, so both callers share the same cursor and neither overwrites the other's page.
    while (generations.get(threadId) === generation) {
      const thread = get().open[threadId];
      const before = thread?.items[0]?.ordinal;
      if (!thread?.hasMore || before === undefined || before <= ordinal) return;
      if (!await fetchOlderHistory(threadId, ordinal)) return;
      const after = get().open[threadId]?.items[0]?.ordinal;
      if (after === undefined || after >= before) return;
    }
  },

  openFind(threadId: string, query?: string, target: string | null = null) {
    const current = get().find;
    const kept = current?.threadId === threadId ? current.query : "";
    set({ find: { threadId, query: query ?? kept, target, focus: (current?.focus ?? 0) + 1 } });
  },

  setFindQuery(query: string) {
    const current = get().find;
    if (current) set({ find: { ...current, query, target: null } });
  },

  closeFind() {
    if (get().find) set({ find: null });
  },

  async send(threadId: string, content: ContentBlock[], mode: ThreadSendMode) {
    patchOpen(threadId, (thread) => ({ scrollSignal: thread.scrollSignal + 1 }));
    // The user writes on below the cards of the children that failed, and has seen them by then.
    for (const child of Object.values(get().threads)) {
      if (child.parent?.delegated && child.parent.threadId === threadId && hasUnseenFailure(child)) {
        void acknowledgeFailure(child.id, child.unseenFailureId!).catch(() => undefined);
      }
    }
    await submitDraft(threadId, threadId, (receipt) =>
      client().request("threads.send", { threadId, content, mode, ...receipt }),
    ).catch((error: unknown) => {
      // The conversation may have gone on in another thread since this one was opened.
      void checkPast(threadId);
      throw error;
    });
  },

  async forkThread(threadId: string, turnId?: string) {
    try {
      const result = await client().request("threads.fork", { threadId, ...(turnId ? { turnId } : {}) });
      createdSubscriptions.add(result.thread.id);
      set({ threads: { ...get().threads, [result.thread.id]: result.thread } });
      actions.navigate({ view: "thread", threadId: result.thread.id });
    } catch (error) {
      toast.error(errorMessage(error));
    }
  },

  async cancelQueued(threadId: string, queueId: string) {
    await client()
      .request("threads.cancelQueued", { threadId, queueId })
      .catch((error) => toast.error(errorMessage(error)));
  },

  async editQueued(threadId: string, entry: QueuedMessage) {
    const language = resolvedLanguage(usePrefs.getState().language);
    if (entry.content.some((block) => block.type === "image" && !block.data)) {
      toast.info(translate(language, "composer.editQueuedImageUnavailable"));
      return false;
    }
    let uncertain = false;
    try {
      await client().request("threads.editQueued", { threadId, queueId: entry.id });
    } catch (error) {
      if (!(error instanceof RpcFailure) || error.code !== "disconnected") {
        toast.error(errorMessage(error));
        return false;
      }
      uncertain = true;
    }
    actions.restoreDraft(threadId, entry.content);
    if (uncertain) toast.info(translate(language, "composer.editQueuedUnknown"));
    return true;
  },

  async steerQueued(threadId: string, queueId: string, stopAndSend = false) {
    try {
      await client().request("threads.steerQueued", { threadId, queueId, stopAndSend });
      patchOpen(threadId, (thread) => ({ scrollSignal: thread.scrollSignal + 1 }));
    } catch (error) {
      toast.error(errorMessage(error));
    }
  },

  async start(agentId: string, cwd: string, content: ContentBlock[], options: Record<string, string>, parentId?: string) {
    const target = JSON.stringify([agentId, cwd, Object.entries(options).sort()]);
    const { thread } = await submitDraft(parentId ? `child:${parentId}` : "new", target, async (receipt) => {
      const result = await client().request("threads.start", { agentId, cwd, content, options, parentId, ...receipt });
      if (!receipt.recoverOnly && !result.thread.parent?.delegated) createdSubscriptions.add(result.thread.id);
      return result;
    });
    mergeSummaries([thread]);
    if (parentId) {
      if (!refs.has(thread.id) && createdSubscriptions.has(thread.id)) actions.closeThread(thread.id);
      const route = get().route;
      if (route.view === "new" && route.parentId === parentId) {
        actions.navigate({ view: "thread", threadId: parentId }, true);
      }
      return thread;
    }
    // The first message is accepted. ThreadView owns opening this ID and any retries.
    actions.navigate({ view: "thread", threadId: thread.id });
    return thread;
  },

  async interrupt(threadId: string) {
    await client().request("threads.interrupt", { threadId }).catch((error) => toast.error(errorMessage(error)));
  },

  updateQuestionDraft(threadId: string, itemId: string, draft: QuestionDraft | null) {
    const saved = get().questionDrafts;
    if (!draft && !saved[threadId]?.[itemId]) return;
    const next = { ...saved[threadId] };
    if (draft) next[itemId] = draft;
    else delete next[itemId];
    const questionDrafts = { ...saved };
    if (Object.keys(next).length) questionDrafts[threadId] = next;
    else delete questionDrafts[threadId];
    set({ questionDrafts });
  },

  async respond(threadId: string, requestId: string, resolution: RequestResolution) {
    if (requestId.startsWith("arco:suggested-reply:") && resolution.type === "answered" && get().changingOptions[threadId]) return;
    try {
      await client().request("threads.respond", { threadId, requestId, resolution });
    } catch (error) {
      const message = errorMessage(error);
      toast.error(message);
      if (error instanceof RpcFailure && error.code === "not_found") {
        void actions.openThread(threadId, true).catch((failure) => toast.error(errorMessage(failure)));
      }
      return message;
    }
  },

  async setOption(threadId: string, optionId: string, value: string) {
    if (get().changingOptions[threadId]) return false;
    set({ changingOptions: { ...get().changingOptions, [threadId]: true } });
    const shown = get().open[threadId]?.options;
    try {
      const { options } = await client().request("threads.setOption", { threadId, optionId, value });
      // A report that arrived meanwhile is at least as new as this answer.
      patchOpen(threadId, (thread) => (thread.options === shown ? { options } : {}));
      return options.some((option) => option.id === optionId && option.currentValue === value);
    } catch (error) {
      toast.error(errorMessage(error));
      void actions.openThread(threadId, true);
      return false;
    } finally {
      const changingOptions = { ...get().changingOptions };
      delete changingOptions[threadId];
      set({ changingOptions });
    }
  },

  async updateThread(threadId: string, patch: { title?: string; archived?: boolean; pinned?: boolean }): Promise<boolean> {
    try {
      const { thread } = await client().request("threads.update", { threadId, ...patch });
      mergeSummaries([thread]);
      return true;
    } catch (error) {
      toast.error(errorMessage(error));
      return false;
    }
  },

  /** `leftover` when the agent left processes running, which `force` allows to end. */
  async setThreadDeleted(threadId: string, deleted: boolean, purge?: true, force?: true): Promise<boolean | "leftover"> {
    try {
      await client().request("threads.setDeleted", { threadId, deleted, purge, force });
      return true;
    } catch (error) {
      if (!force && isLeftover(error)) return "leftover";
      toast.error(errorMessage(error));
      return false;
    }
  },

  async acknowledgeFailure(threadId: string, failureId: string) {
    try {
      await acknowledgeFailure(threadId, failureId);
    } catch (error) {
      toast.error(errorMessage(error));
    }
  },

  refreshGitStatus(cwd: string): Promise<GitStatusResult | null> {
    const inflight = gitInflight.get(cwd);
    if (inflight) return inflight;
    const promise = client()
      .request("workspace.gitStatus", { cwd })
      .then((status) => {
        set({ gitStatus: { ...get().gitStatus, [cwd]: status } });
        return status;
      })
      .catch(() => null)
      .finally(() => gitInflight.delete(cwd));
    gitInflight.set(cwd, promise);
    return promise;
  },

  prefetchWorktrees(paths: string[]) {
    worktreePrefetch = new Set(paths);
    drainWorktreePrefetch();
  },

  refreshWorktrees(cwd: string): Promise<WorktreesResult | null> {
    const inflight = worktreeInflight.get(cwd);
    if (inflight) return inflight;
    const promise = client()
      .request("workspace.worktrees", { cwd })
      .then((result) => {
        set({ worktrees: { ...get().worktrees, [cwd]: result } });
        return result;
      })
      .catch(() => null)
      .finally(() => worktreeInflight.delete(cwd));
    worktreeInflight.set(cwd, promise);
    return promise;
  },

  /** `leftover` as in `setThreadDeleted`. */
  async rollbackThread(threadId: string, beforeTurnId: string, lastSeenUserMessageId: string, content: ContentBlock[], force?: true) {
    const previous = get().drafts[threadId] ?? emptyDraft;
    const restoredImages = actions.restoreDraft(threadId, content);
    const preserved = get().drafts[threadId];
    try {
      const result = await client().request("threads.rollback", { threadId, beforeTurnId, lastSeenUserMessageId, force });
      applySnapshot(threadId, result);
      const cwd = result.thread.cwd;
      if (cwd) void actions.refreshGitStatus(cwd);
      return { keepDraft: true, restoredImages, leftover: false };
    } catch (error) {
      const leftover = !force && isLeftover(error);
      if (!leftover) toast.error(errorMessage(error));
      const rejected = error instanceof RpcFailure && [
        "bad_request", "busy", "background_work", "not_found", "not_resumable", "auth_required", "unauthorized",
      ].includes(error.code);
      if (rejected && get().drafts[threadId] === preserved) actions.updateDraft(threadId, () => previous);
      return { keepDraft: !rejected, restoredImages, leftover };
    }
  },

  openSideDrawer() {
    set({ rightDrawer: { kind: "side" } });
  },

  setSideDraft(threadId: string, text: string) {
    const sideDrafts = { ...get().sideDrafts };
    if (text) sideDrafts[threadId] = text;
    else delete sideDrafts[threadId];
    set({ sideDrafts });
  },

  clearSide(threadId: string) {
    const { [threadId]: _, ...sideQuestions } = get().sideQuestions;
    set({ sideQuestions });
  },

  askSide(threadId: string, question: string) {
    const earlier = get().sideQuestions[threadId] ?? [];
    const id = ++sideQuestionSeq;
    set({ sideQuestions: { ...get().sideQuestions, [threadId]: [...earlier, { id, question, answer: null, error: null }] } });
    const settle = (patch: Partial<SideQuestion>) => {
      const entries = get().sideQuestions[threadId];
      if (!entries) return;
      const settled = entries.map((entry) => (entry.id === id ? { ...entry, ...patch } : entry));
      set({ sideQuestions: { ...get().sideQuestions, [threadId]: settled } });
    };
    client()
      .request("threads.sideQuestion", { threadId, question })
      .then(({ answer }) => settle({ answer }))
      .catch((error: unknown) => settle({ error: errorMessage(error) }));
  },

  async rewindFiles(threadId: string, userMessageId: string, dryRun: boolean): Promise<RewindFilesResult> {
    const result = await client().request("threads.rewindFiles", { threadId, userMessageId, dryRun, displaysSkippedLinks: true });
    if (!dryRun && result.canRewind) {
      const cwd = threadCwd(threadId);
      if (cwd) void actions.refreshGitStatus(cwd);
    }
    return result;
  },

  openPreviewDrawer(cwd: string, path: string, line?: number) {
    if (cwd) {
      const drawer = get().rightDrawer;
      const focus = drawer?.kind === "files" && drawer.cwd === cwd ? drawer.focus : 0;
      set({ rightDrawer: { kind: "files", cwd, focus, file: { path, line } } });
    } else {
      set({ rightDrawer: { kind: "preview", cwd, path, ...(line ? { line } : {}) } });
    }
  },
  openFilesDrawer(cwd: string) {
    const drawer = get().rightDrawer;
    const current = drawer?.kind === "files" && drawer.cwd === cwd ? drawer : null;
    set({ rightDrawer: { kind: "files", cwd, focus: (current?.focus ?? 0) + 1, file: current?.file } });
  },
  closeWorkspaceFile() {
    const drawer = get().rightDrawer;
    if (drawer?.kind === "files") set({ rightDrawer: { ...drawer, file: undefined, focus: drawer.focus + 1 } });
  },

  async openExternal(cwd: string, target: OpenTarget, path?: string, line?: number) {
    await client()
      .request("workspace.openExternal", { cwd, target, ...(path ? { path } : {}), ...(line ? { line } : {}) })
      .then(sayOpenedThere)
      .catch((error) => toast.error(errorMessage(error)));
  },

  async detach(threadId: string, force = false): Promise<boolean> {
    try {
      await client().request("threads.detach", force ? { threadId, force } : { threadId });
      return true;
    } catch (error) {
      if (!force && isLeftover(error)) {
        useStore.setState({ detachPrompt: { threadId, message: error.message } });
      } else {
        toast.error(errorMessage(error));
      }
      return false;
    }
  },

  dismissDetachPrompt() {
    useStore.setState({ detachPrompt: null });
  },

  async addProject(path: string) {
    const project = await client().request("projects.add", { path });
    if (!get().projects.some((p) => p.path === project.path)) set({ projects: [...get().projects, project] });
    return project;
  },

  /** Next page of the flat, newest-first list. */
  async loadMoreThreads() {
    const cursor = get().threadsCursor;
    if (!cursor || get().loadingMore || get().refreshingThreads) return;
    const generation = threadsLoadGen;
    const started = summaryVersion;
    set({ loadingMore: true });
    try {
      const page = await client().request("threads.list", { ...rootListParams(), limit: FIRST_PAGE, cursor });
      if (generation !== threadsLoadGen) return;
      mergePage(page.threads, started);
      threadsDepth++;
      set({ threadsCursor: page.nextCursor === cursor ? null : page.nextCursor });
    } catch (error) {
      if (generation === threadsLoadGen) toast.error(errorMessage(error));
    } finally {
      if (generation === threadsLoadGen) set({ loadingMore: false });
    }
  },

  loadProjectThreads(path: string) {
    if (get().refreshingThreads || get().projectCursors[path] === null) return Promise.resolve();
    const version = projectPages.version;
    set({ loadingProjects: new Set(get().loadingProjects).add(path) });
    return projectPages.request(path, async (current) => {
      let cursor = get().projectCursors[path];
      for (let pageIndex = 0; pageIndex < 4 && cursor !== null; pageIndex++) {
        const started = summaryVersion;
        const page = await client().request("threads.list", {
          projectPath: path, ...rootListParams(), limit: PROJECT_PAGE, ...(cursor ? { cursor } : {}),
        });
        if (!current()) return;
        const known = get().threads;
        const overlap = page.threads.length > 0 && page.threads.every((t) => known[t.id]);
        mergePage(page.threads, started);
        cursor = page.nextCursor === cursor ? null : page.nextCursor;
        projectDepth.set(path, (projectDepth.get(path) ?? 0) + 1);
        set({ projectCursors: { ...get().projectCursors, [path]: cursor } });
        if (!overlap) break;
      }
    }).catch((error: unknown) => {
      if (version === projectPages.version) toast.error(errorMessage(error));
    }).finally(() => {
      if (version !== projectPages.version) return;
      const loadingProjects = new Set(get().loadingProjects);
      loadingProjects.delete(path);
      set({ loadingProjects });
    });
  },

  refreshAgents() {
    return fetchAgents(true);
  },

  /** What the core knows about the agents already, without looking at them again. */
  loadAgents() {
    return fetchAgents(false);
  },

  async archiveProjectThreads(path: string) {
    return client().request("projects.archiveThreads", { path });
  },

  async setThreadsArchived(threadIds: string[], archived: boolean) {
    try {
      for (let i = 0; i < threadIds.length; i += 8) {
        const chunk = threadIds.slice(i, i + 8);
        const results = await Promise.all(chunk.map((threadId) => client().request("threads.update", { threadId, archived })));
        mergeSummaries(results.map((r) => r.thread));
      }
    } catch (error) {
      toast.error(errorMessage(error));
    }
  },
  /** Resolves to false when the folder stays listed because sessions still point at it. */
  async removeProject(path: string) {
    await client().request("projects.remove", { path });
    const { projects } = await client().request("projects.list", {});
    set({ projects });
    return !projects.some((project) => project.path === path);
  },

  async updateProject(path: string, patch: { name?: string; pinned?: boolean; hidden?: boolean }) {
    try {
      const project = await client().request("projects.update", { path, ...patch });
      set({ projects: get().projects.map((p) => (p.path === path ? project : p)) });
    } catch (error) {
      toast.error(errorMessage(error));
    }
  },

  /** Records an explicit choice so the default expand rule no longer applies to this project. */
  toggleProject(path: string, currentlyCollapsed: boolean) {
    const projectExpanded = { ...get().projectExpanded, [path]: currentlyCollapsed };
    savePrefs({ projectExpanded });
    set({ projectExpanded });
  },

  setSettings(settings: Settings) {
    set({ settings });
  },

  async ensureSettings() {
    const previous = get().settings;
    const settings = await fetchSettings();
    if (get().settings === previous) set({ settings });
  },

  setFilters(patch: Partial<Filters>) {
    const previous = get().filters;
    const filters = { ...previous, ...patch };
    savePrefs({ filters }, true);
    set({ filters });
    if ((prefsLoaded || get().threadsLoaded) && (filters.showInternal !== previous.showInternal || filters.sources.join(",") !== previous.sources.join(","))) {
      void loadThreads().catch((error) => toast.error(errorMessage(error)));
    }
  },

  updateDraft(key: string, update: (draft: Draft) => Draft) {
    const previous = get().drafts[key] ?? emptyDraft;
    const draft = update(previous);
    const changed = draft.text !== previous.text || draft.attachments !== previous.attachments || draft.mentioned !== previous.mentioned ||
      draft.reviews !== previous.reviews || draft.replies !== previous.replies;
    if (!changed) return;
    sendAttempts.delete(key);
    const drafts = { ...get().drafts };
    if (draft.text || draft.attachments.length || draft.mentioned.length || draft.reviews.length || draft.replies.length) drafts[key] = draft;
    else delete drafts[key];
    if (get().unconfirmedDrafts[key]) {
      const unconfirmedDrafts = { ...get().unconfirmedDrafts };
      delete unconfirmedDrafts[key];
      set({ drafts, unconfirmedDrafts });
    } else {
      set({ drafts });
    }
    persistPairedDraft(key);
  },
  stageReview(key: string, note: DraftReview) {
    actions.updateDraft(key, (draft) => {
      if (draft.reviews.some((existing) => existing.id === note.id)) return draft;
      return { ...draft, reviews: [...draft.reviews, note] };
    });
  },

  /** Puts a sent message back in the composer, above whatever is already there. Returns false when
   * part of it has no data left to restore. */
  restoreDraft(key: string, content: ContentBlock[]): boolean {
    const text = content.flatMap((block) => (block.type === "text" ? [block.text] : [])).join("\n");
    const mentioned = content.flatMap((block) => (block.type === "file" ? [block.path] : []));
    const images = content.filter((block) => block.type === "image");
    const attachments = images.flatMap(({ mimeType, data }) =>
      data ? [{ id: nextAttachmentId(), mimeType, data, url: `data:${mimeType};base64,${data}` }] : [],
    );
    actions.updateDraft(key, (current) => ({
      ...current,
      text: [text, current.text].filter((part) => part.trim()).join("\n\n"),
      attachments: [...attachments, ...current.attachments],
      mentioned: [...new Set([...mentioned, ...current.mentioned])],
    }));
    return attachments.length === images.length;
  },

  dismissUnconfirmedDraft(key: string) {
    if (!get().unconfirmedDrafts[key]) return;
    const unconfirmedDrafts = { ...get().unconfirmedDrafts };
    delete unconfirmedDrafts[key];
    set({ unconfirmedDrafts });
  },

  confirmVerbatimResend(key: string) {
    sendAttempts.delete(key);
    persistPairedDraft(key);
    if (get().unconfirmedDrafts[key]) {
      const unconfirmedDrafts = { ...get().unconfirmedDrafts };
      delete unconfirmedDrafts[key];
      set({ unconfirmedDrafts });
    }
  },

  async refreshVoice() {
    try {
      const voice = await client().request("voice.status", {});
      set({ voice });
      return voice;
    } catch {
      return null;
    }
  },

  /** Downloads a local voice model (the active one when `modelId` is omitted). A model
   * downloaded on purpose becomes the active one. */
  async installVoice(modelId?: string): Promise<boolean> {
    set({ voiceProgress: { stage: "downloading_runtime", downloadedBytes: 0, totalBytes: 1, done: false, error: null } });
    try {
      const voice = await client().request("voice.install", modelId ? { modelId } : {});
      set({ voice, voiceProgress: null });
      if (modelId && voice.activeModelId !== modelId) await actions.useVoiceModel(modelId);
      return true;
    } catch (error) {
      set({ voiceProgress: null });
      toast.error(errorMessage(error));
      void actions.refreshVoice();
      return false;
    }
  },

  async uninstallVoice(modelId?: string) {
    try {
      const voice = await client().request("voice.uninstall", modelId ? { modelId } : {});
      set({ voice, voiceProgress: null });
    } catch (error) {
      toast.error(errorMessage(error));
    }
  },

  async useVoiceModel(modelId: string): Promise<VoiceStatus | null> {
    try {
      const settings = await client().request("settings.update", { patch: { voice: { modelId } } as never });
      set({ settings });
      return await actions.refreshVoice();
    } catch (error) {
      toast.error(errorMessage(error));
      return null;
    }
  },

  async checkUpdate(silent = false): Promise<UpdateCheckResult | null> {
    const { updateChecking, updateInstalling, updateConfirm, updateProgress } = get();
    if (updateChecking || updateInstalling || updateConfirm) return null;
    const connection = updateConnection;
    set({ updateChecking: true });
    try {
      const updateCheck = await client().request("app.checkUpdate", {});
      if (connection !== updateConnection) return null;
      // Keep newer progress from a download started on another device.
      set({ updateCheck, updateChecking: false, ...(get().updateProgress === updateProgress ? { updateProgress: null } : {}) });
      return updateCheck;
    } catch (error) {
      if (connection !== updateConnection) return null;
      set({ updateChecking: false });
      if (!silent) toast.error(errorMessage(error));
      return null;
    }
  },

  dismissUpdateConfirm() {
    set({ updateConfirm: false });
  },

  async installUpdate(force = false) {
    const { app, updateCheck, updateInstalling, updateChecking, updateConfirm } = get();
    if (updateInstalling || updateChecking || !updateCheck?.available || force !== updateConfirm) return;
    if (!updateCheck.canAutoInstall) {
      if (updateCheck.releaseUrl?.startsWith("https://")) window.open(updateCheck.releaseUrl, "_blank", "noopener,noreferrer");
      return;
    }
    if (app?.remoteClient && !force) {
      // The host asks nothing on its own screen then, because nobody may be there.
      set({ updateConfirm: true });
      return;
    }
    const connection = updateConnection;
    set({ updateInstalling: true, updateProgress: null, updateConfirm: false });
    try {
      const result = await client().request("app.installUpdate", force ? { force } : {});
      if (connection !== updateConnection || get().updateProgress) return;
      if (result.openedExternal) sayOpenedThere();
      if (!result.restarting) {
        set({ updateInstalling: false });
      }
    } catch (error) {
      if (connection !== updateConnection || get().updateProgress) return;
      if (!force && error instanceof RpcFailure && error.code === "background_work") {
        set({ updateInstalling: false, updateConfirm: true });
      } else {
        set({ updateInstalling: false });
        toast.error(errorMessage(error));
      }
    }
  },
};

/** Keys of the projects the user hid. Hiding covers threads whose folder is the project itself,
 * not projects in its subfolders; the core's search applies the same rule. */
export function hiddenProjectKeys(projects: readonly Pick<Project, "path" | "hidden">[]) {
  return new Set(projects.filter((project) => project.hidden).map((project) => normalizePathKey(project.path)));
}

/** Threads that live in a project the user hid stay out of lists and search unless shown. */
export function useHiddenFilter() {
  const projects = useStore((s) => s.projects);
  const showHidden = useStore((s) => s.filters.showHidden);
  const hidden = hiddenProjectKeys(projects);
  return (thread: ThreadSummary) => showHidden || !hidden.has(normalizePathKey(thread.cwd));
}

/** The host's own window, not another device: what opens on the host is in front of this user. */
export function useIsLocalDesktop() {
  return useStore((s) => s.app !== null && !s.app.remoteClient);
}

/** Whether the host does for this device whatever it does for its own window. One with an older Arco
 *  keeps its settings, its programs and what opens on its screen to itself. */
export const hasFullAccess = (app: AppInfo | null) => app !== null && (!app.remoteClient || app.fullAccess);

export function useFullAccess() {
  return useStore((s) => hasFullAccess(s.app));
}

/** The host's settings can only be read. Nothing is said about a host that has not answered yet. */
export function useReadOnlyHost() {
  return useStore((s) => s.app !== null && !hasFullAccess(s.app));
}
