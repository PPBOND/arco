import { AgentIcon } from "../AgentIcon";
import { PicturesContext } from "../ui/ZoomableImage";
import { GroupImages, isImageStep } from "./ImageStep";
import { expectSizes, type ImageSource } from "./inlineImages";
import { replyPictures } from "./Markdown";
import { AgentCards } from "./AgentCards";
import { ChildNews } from "./MessageSource";
import { conversationPictures } from "./pictures";
import { foldedPreambleIds } from "./foldedPreambles";
import { ArrowDownIcon, FilePenIcon, FileTextIcon, GlobeIcon, ImageIcon, SparklesIcon, TerminalIcon, WrenchIcon } from "~/components/icons";
import { createContext, Fragment, memo, type ReactNode, use, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ContentBlock, Item, ItemOf, RewindFilesResult } from "~/api/types";
import { type MessageKey, type Translate, useT } from "~/i18n";
import { pageVisible } from "~/lib/pageVisible";
import { formatDuration } from "~/lib/format";
import { atWork, turnRunning } from "~/lib/turnRunning";
import { lowerBound } from "~/lib/lowerBound";
import { isCatalogStub } from "~/lib/sidebarPlaces";
import { cn } from "~/lib/utils";
import { streamText, threadEvents, useLiveItem } from "~/state/liveText";
import { canLoadEarlier, findPast, loadEarlier, type PastSegment, pastSegment, takeoverItem, usePast } from "~/state/pastHistory";
import { actions, itemListChanges, type OpenThread, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { useNow } from "../hooks";
import { editedFilesByTurn, TurnChangesCard } from "../drawer/ChangesPanel";
import { LeftoverWarning } from "../LeftoverWarning";
import { Button } from "../ui/button";
import { Dialog, DialogDescription, DialogPopup, DialogTitle } from "../ui/overlay";
import { WorkingMark } from "../ui/Activity";
import { Spinner } from "../ui/primitives";
import { START_CHILD_TOOL } from "~/lib/childSessions";
import { isChildEnd, isStart } from "./childActivity";
import { type Gap, TakeoverLine, useSuccessor } from "./Takeover";
import { ThreadCwdContext, UnobservedCallsContext, unobservedBefore } from "./threadContext";
import { AnswerFooter, AgentMessage, NoticeRow, PlanCard, Reasoning, reasoningPreview, RequestItem, ToolCallRow, toolTitle, TurnEnd, UserMessage } from "./Items";
import { stripRefTagsToMarkdown } from "./math";
import { useTimelineWindow } from "./timelineWindow";
import { diffStats } from "./ToolDetails";
import {
  type FollowMode,
  type VisibleAnchor,
  captureVisibleAnchor,
  clearInteractedScroller,
  findRowByItemId,
  hasScrollableHistory,
  isScrollbarHit,
  isTimelineScrollTarget,
  markInteractedScroller,
  scrollAnchorDelta,
  timelineScrollKeyDirection,
} from "./timelineScroll";
import { type FindOccurrence, FindRevealContext, ThreadFindBar, collectFindRanges, useFindHighlights, useFindReveal } from "./threadFind";
import { doneWords, isCarried, nowWords } from "./stepWords";
import { StepRevealContext, StepsContext, useStepReveal, WorkLogRow } from "./WorkLog";
import { TimelineRail, timelineMarkers, type TimelineMarker } from "./TimelineRail";
import { AgentSelectionActions } from "./AgentSelectionActions";

/** The window counts rendered rows, not items: a long run of tool calls folds into one row. */
const INITIAL_ROWS = 60;
const PAGE_ROWS = 40;
/** Older history starts loading this far (or one screen, if taller) before the reader reaches it. */
const AUTO_LOAD_PX = 600;
const BOTTOM_SLACK = 48;
const USER_INTENT_MS = 320;
const TOUCH_DRAG_PX = 10;
const MAX_ANCHOR_BACKFILL_PAGES = 3;

interface ScrollMemory {
  following: boolean;
  anchorItemId: string | null;
  anchorOffset: number;
  start: number | null;
}

/** Where the reader left each thread, so coming back restores their reading position or stays pinned to the bottom. */
const scrollMemory = new Map<string, ScrollMemory>();
/** Preserves active-turn elapsed clock across WorkingRow hide/show within the same turn. */
const activeRunStarts = new Map<string, { turnKey: string; startedAt: number }>();

function resolveWorkingStart(threadId: string, turnKey: string, seedTs: number | null, remote: boolean) {
  const existing = activeRunStarts.get(threadId);
  if (existing && existing.turnKey === turnKey) return existing.startedAt;
  const now = Date.now();
  const startedAt = !remote && seedTs !== null && Math.abs(now - seedTs) < 3_600_000 ? Math.min(now, seedTs) : now;
  activeRunStarts.set(threadId, { turnKey, startedAt });
  return startedAt;
}

export function isPendingRequest(item: Item): item is ItemOf<"request"> {
  return item.type === "request" && item.resolution === null;
}

function isLogRow(item: Item) {
  return (
    item.type === "reasoning" ||
    item.type === "tool_call" ||
    item.type === "notice" ||
    (item.type === "request" && item.resolution !== null)
  );
}

function isStartupConfigNotice(text: string) {
  return (
    text.includes("unrecognized configuration setting") ||
    text.includes("Under-development features enabled:") ||
    text.includes("suppress_unstable_features_warning")
  );
}

/** Intermediate work that folds into a group; everything else stays on the timeline. */
function isFoldable(item: Item, preambles: Set<string>) {
  switch (item.type) {
    case "agent_message":
      return preambles.has(item.id);
    case "reasoning":
      return true;
    case "tool_call":
      return item.childThreadIds.length === 0;
    case "notice":
      return item.level === "info" || (item.level === "warning" && isStartupConfigNotice(item.text));
    case "request":
      return item.resolution !== null;
    default:
      return false;
  }
}

type Segment = { kind: "item"; item: Item } | { kind: "group"; id: string; items: Item[]; live: boolean; agents?: undefined }
  /** Steps that each started an agent, one after the other. */
  | { kind: "group"; id: string; items: ItemOf<"tool_call">[]; live: false; agents: true }
  /** Ends an earlier segment of the conversation. The item only gives the row its place. */
  | { kind: "takeover"; item: Item };

function startsAgent(item: Item): item is ItemOf<"tool_call"> {
  return item.type === "tool_call" && item.name === START_CHILD_TOOL && isStart(item);
}

function segment(items: Item[], running: boolean, preambles: Set<string>): Segment[] {
  const segments: Segment[] = [];
  for (const item of items) {
    const last = segments.at(-1);
    if (startsAgent(item)) {
      if (last?.kind === "group" && last.agents) last.items.push(item);
      else segments.push({ kind: "group", id: item.id, items: [item], live: false, agents: true });
    } else if (!isFoldable(item, preambles)) segments.push({ kind: "item", item });
    else if (last?.kind === "group" && !last.agents) last.items.push(item);
    else segments.push({ kind: "group", id: item.id, items: [item], live: false });
  }
  if (!running) return segments;
  // The group holding the latest step keeps one shape between steps, so that step stays in view
  // until the next one replaces it. Only a steer in the same turn may follow a live group.
  for (let index = segments.length - 1; index >= 0; index -= 1) {
    const current = segments[index]!;
    if (current.kind === "group") {
      if (current.agents) break;
      const turnId = current.items.at(-1)!.turnId;
      current.live = segments
        .slice(index + 1)
        .every((entry) => entry.kind === "item" && entry.item.type === "user_message" && !!turnId && entry.item.turnId === turnId);
      break;
    }
    if (current.item.type !== "user_message") break;
  }
  return segments;
}

function isUnsettled(item: Item) {
  return (
    ((item.type === "agent_message" || item.type === "reasoning") && item.streaming) ||
    (item.type === "tool_call" && (item.status === "in_progress" || item.status === "pending")) ||
    isPendingRequest(item)
  );
}

/**
 * Answer text per turn. A real `turn_end` owns its answer; a turn that the native history
 * closed without one gets a copy-only footer on its last settled answer.
 */
function answersByTurn(items: Item[], running: boolean, preambles: Set<string>) {
  type Span = { start: number; end: number };
  const ends = new Map<string, Span>();
  const fallbacks = new Map<string, Span>();
  const seenTurnIds = new Set<string>();
  const sources: string[] = [];
  let start = 0;
  let lastAnswer: string | null = null;
  let unsettled = false;
  const close = (final: boolean) => {
    if (lastAnswer && !unsettled && !(final && running)) {
      fallbacks.set(lastAnswer, { start, end: sources.length });
    }
    start = sources.length;
    lastAnswer = null;
    unsettled = false;
  };
  for (const item of items) {
    if (item.type === "user_message") {
      const opensTurn = !item.turnId || !seenTurnIds.has(item.turnId);
      if (item.turnId) seenTurnIds.add(item.turnId);
      if (opensTurn) close(false);
    } else if (item.type === "turn_end") {
      if (lastAnswer) ends.set(item.id, { start, end: sources.length });
      start = sources.length;
      lastAnswer = null;
      unsettled = false;
    } else {
      if (isUnsettled(item)) unsettled = true;
      if (item.type === "agent_message" && !item.streaming && !preambles.has(item.id) && item.text.trim()) {
        sources.push(item.text);
        lastAnswer = item.id;
      }
    }
  }
  close(true);
  return {
    ends,
    fallbacks,
    read: (span: Span) => {
      const parts: string[] = [];
      for (let index = span.start; index < span.end; index++) {
        parts.push(stripRefTagsToMarkdown(sources[index]!));
      }
      return parts.join("\n\n");
    },
  };
}

function first(segment: Segment) {
  return segment.kind === "group" ? segment.items[0]! : segment.item;
}

function last(segment: Segment) {
  return segment.kind === "group" ? segment.items.at(-1)! : segment.item;
}

/** Arco tells of child sessions there, and the user wrote nothing. */
function isNews(item: Item) {
  return item.type === "user_message" && item.from?.type === "arco";
}

/** Whether the agent answers this message. News that joined a running turn interrupts nobody. */
function isAnswered(message: Segment, before: Segment | undefined) {
  const item = last(message);
  return item.type === "user_message" && (!isNews(item) || !before || last(before).type === "turn_end");
}

function rowKey(segment: Segment) {
  return segment.kind === "group" ? `group:${segment.id}` : segment.item.id;
}

function spacing(previous: Segment | undefined, current: Segment) {
  if (!previous || previous.kind === "takeover") return "";
  const before = last(previous);
  const item = first(current);
  if (item.type === "turn_end") return "pt-1.5";
  if (before.type === "turn_end") return "pt-6";
  if (item.type === "user_message") return "pt-6";
  if (isNews(before)) return "pt-4";
  const prevLog = previous.kind === "group" || isLogRow(before);
  const currLog = current.kind === "group" || isLogRow(item);
  if (prevLog && currLog) return "";
  if (currLog || prevLog) return "pt-2";
  return "pt-4";
}

interface RowPart {
  segments: Segment[];
  keys: string[];
  answers: ReturnType<typeof answersByTurn>;
  lastTurnEndId: string | null;
  changedFiles: ReturnType<typeof editedFilesByTurn>;
  markers: TimelineMarker[];
}

interface ClosedRows {
  part: RowPart;
  end: number;
  ordinal: number;
  turnIds: Set<string>;
}

interface RowModel {
  closed: ClosedRows | undefined;
  active: RowPart;
  segments: Segment[];
  keys: string[];
  markers: TimelineMarker[];
  lastTurnEndId: string | null;
}

const rowModels = new WeakMap<Item[], Map<number, RowModel>>();

function buildPart(items: Item[], running: boolean, dockRequests: boolean, turnIds?: Set<string>): RowPart {
  const visibleItems = items.filter((item) => {
    if (item.type === "request" && item.resolution && item.requestId.startsWith("arco:suggested-reply:")) return false;
    if (turnIds && item.turnId) turnIds.add(item.turnId);
    return (
      (item.type !== "agent_message" || item.streaming || item.text.trim() !== "") &&
      (item.type !== "reasoning" || item.streaming || item.text.trim() !== "") &&
      !isChildEnd(item) &&
      !(dockRequests && isPendingRequest(item))
    );
  });
  const preambles = foldedPreambleIds(visibleItems, running);
  const segments = segment(visibleItems, running, preambles);
  let lastTurnEndId: string | null = null;
  for (let index = segments.length - 1; index >= 0; index -= 1) {
    const entry = segments[index]!;
    if (entry.kind === "item" && entry.item.type === "turn_end") {
      lastTurnEndId = entry.item.id;
      break;
    }
  }
  return {
    segments,
    keys: segments.map(rowKey),
    answers: answersByTurn(items, running, preambles),
    lastTurnEndId,
    changedFiles: editedFilesByTurn(items),
    markers: timelineMarkers(items),
  };
}

/** A live update reuses the completed prefix unless it touched those items. */
function buildRows(items: Item[], running: boolean, dockRequests: boolean): RowModel {
  const variant = Number(running) * 2 + Number(dockRequests);
  let models = rowModels.get(items);
  if (!models) {
    models = new Map();
    rowModels.set(items, models);
  }
  const cached = models.get(variant);
  if (cached) return cached;
  const change = itemListChanges.get(items);
  const previousItems = change?.previous.deref();
  const previousModels = previousItems ? rowModels.get(previousItems) : undefined;
  const previous = previousModels?.get(variant) ?? previousModels?.get(variant ^ 2);
  const end = items.findLastIndex((item) => item.type === "turn_end") + 1;
  const ordinal = items[end - 1]?.ordinal;
  let closed: ClosedRows | undefined;
  if (ordinal !== undefined && (end === items.length || ordinal < items[end]!.ordinal)) {
    if (previous?.closed?.end === end && (change?.from ?? 0) >= end) {
      closed = previous.closed;
    } else {
      const completed = end === items.length ? items : items.slice(0, end);
      const turnIds = new Set<string>();
      closed = { part: buildPart(completed, false, dockRequests, turnIds), end, ordinal, turnIds };
    }
  }
  let tail = closed ? items.slice(end) : items;
  // Edits can arrive late from a completed turn. Preserve whole-history grouping in that case.
  if (closed && tail.some((item) => item.turnId && closed!.turnIds.has(item.turnId) &&
    !(item.type === "request" && item.requestId.startsWith("arco:suggested-reply:")))) {
    closed = undefined;
    tail = items;
  }
  const active = buildPart(tail, running, dockRequests);
  const stablePrefix = previous && previous.closed === closed;
  const keys = stablePrefix && previous.active.keys.length === active.keys.length &&
      active.keys.every((key, index) => key === previous.active.keys[index])
    ? previous.keys
    : closed ? (active.keys.length ? closed.part.keys.concat(active.keys) : closed.part.keys) : active.keys;
  const markers = stablePrefix && previous.active.markers.length === active.markers.length &&
      active.markers.every((marker, index) => {
        const prior = previous.active.markers[index]!;
        return prior.id === marker.id && prior.ordinal === marker.ordinal &&
          prior.approval === marker.approval && prior.label === marker.label;
      })
    ? previous.markers
    : closed ? (active.markers.length ? closed.part.markers.concat(active.markers) : closed.part.markers) : active.markers;
  const model = {
    closed,
    active,
    segments: closed ? (active.segments.length ? closed.part.segments.concat(active.segments) : closed.part.segments) : active.segments,
    keys,
    markers,
    lastTurnEndId: active.lastTurnEndId ?? closed?.part.lastTurnEndId ?? null,
  };
  models.set(variant, model);
  return model;
}

function rowAtOrdinal(segments: Segment[], ordinal: number) {
  return lowerBound(segments, (segment) => last(segment).ordinal >= ordinal);
}

function rowContaining(segments: Segment[], itemId: string, ordinal: number) {
  for (let index = rowAtOrdinal(segments, ordinal); index < segments.length; index += 1) {
    const row = segments[index]!;
    if (first(row).ordinal > ordinal) break;
    if (row.kind !== "group") {
      if (row.item.id === itemId) return index;
    } else {
      let offset = lowerBound(row.items, (item) => item.ordinal >= ordinal);
      while (row.items[offset]?.ordinal === ordinal) {
        if (row.items[offset]!.id === itemId) return index;
        offset += 1;
      }
    }
  }
  return -1;
}

interface PastPart {
  segment: PastSegment;
  model: RowModel;
  /** Its rows, with the line that says who took over at their end, and the index of the first one. */
  rows: Segment[];
  at: number;
}

interface PastRows {
  parts: PastPart[];
  segments: Segment[];
  keys: string[];
  markers: TimelineMarker[];
}

const NO_PAST: PastRows = { parts: [], segments: [], keys: [], markers: [] };
const pastRows = new WeakMap<PastSegment[], PastRows>();

/** The rows of the loaded earlier segments, in front of those of the open thread. */
function buildPast(history: PastSegment[] | undefined): PastRows {
  if (!history?.length) return NO_PAST;
  let built = pastRows.get(history);
  if (built) return built;
  let at = 0;
  const parts = history.map((segment): PastPart => {
    const model = buildRows(segment.items, false, false);
    const part = { segment, model, rows: model.segments.concat({ kind: "takeover", item: takeoverItem(segment) }), at };
    at += part.rows.length;
    return part;
  });
  const segments = parts.flatMap((part) => part.rows);
  built = { parts, segments, keys: segments.map(rowKey), markers: parts.flatMap((part) => part.model.markers) };
  pastRows.set(history, built);
  return built;
}

const cuts = new WeakMap<Item[], { begins: number; items: Item[] }>();

/** The open thread can hold earlier segments as well. Those are shown in their own place. */
function presentItems(items: Item[], begins: number): Item[] {
  if ((items[0]?.ordinal ?? begins) >= begins) return items;
  const cut = cuts.get(items);
  if (cut?.begins === begins) return cut.items;
  const at = lowerBound(items, (item) => item.ordinal >= begins);
  const present = items.slice(at);
  // A live update keeps the rows before it, see `buildRows`.
  const change = itemListChanges.get(items);
  const previous = change?.previous.deref();
  const before = previous && cuts.get(previous);
  if (change && before?.begins === begins) itemListChanges.set(present, { previous: new WeakRef(before.items), from: change.from - at });
  cuts.set(items, { begins, items: present });
  return present;
}

/** Whether messages of the present segment are still to be loaded. */
function lacksOlder(thread: OpenThread | undefined, begins: number) {
  return !!thread?.hasMore && (thread.items[0]?.ordinal ?? Infinity) > begins;
}

function itemAt(threadId: string, itemId: string) {
  return pastSegment(usePast.getState()[threadId], itemId)?.byId.get(itemId) ?? threadEvents.get(threadId)?.items.get(itemId);
}

const ItemView = memo(function ItemView({
  item: baseItem,
  threadId,
  readAnswer,
  isLastTurn,
  onFork,
  forkLabel,
  onEdit,
  onRewindFiles,
}: {
  item: Item;
  threadId: string;
  readAnswer?: () => string;
  isLastTurn?: boolean;
  onFork?: () => void;
  forkLabel?: string;
  onEdit?: () => void;
  onRewindFiles?: () => void;
}) {
  const item = useLiveItem(threadId, baseItem);
  switch (item.type) {
    case "user_message":
      if (item.from?.type === "arco") return <ChildNews item={item} news={item.from.children} />;
      return <UserMessage item={item} onEdit={onEdit} onRewindFiles={onRewindFiles} />;
    case "agent_message":
      return <AgentMessage item={item} source={baseItem} />;
    case "reasoning":
      return <Reasoning item={item} source={baseItem} />;
    case "tool_call":
      return <ToolCallRow item={item} threadId={threadId} />;
    case "plan":
      return <PlanCard item={item} />;
    case "request":
      return <RequestItem item={item} threadId={threadId} />;
    case "notice":
      return <NoticeRow item={item} />;
    case "turn_end":
      return <TurnEnd item={item} readAnswer={readAnswer} isLast={isLastTurn} onFork={onFork} forkLabel={forkLabel} />;
  }
});

function Changes({ additions, deletions }: { additions: number; deletions: number }) {
  return (
    <span className="ms-1.5 tabular-nums">
      <span className="text-diff-addition-foreground">+{additions}</span>{" "}
      <span className="text-diff-deletion-foreground">−{deletions}</span>
    </span>
  );
}

function plural(t: Translate, n: number, one: MessageKey, many: MessageKey) {
  return n === 1 ? t(one) : t(many, { n });
}

/** What a run of steps did, in words with the icon of such a step. A file or command that is the
 *  only one of its kind goes by its name. */
function workSummary(items: Item[], t: Translate): { icon?: ReactNode; text: ReactNode }[] {
  let failed = 0, web = 0, images = 0, additions = 0, deletions = 0;
  const read: ItemOf<"tool_call">[] = [], edits: ItemOf<"tool_call">[] = [], commands: ItemOf<"tool_call">[] = [];
  for (const tool of items) {
    if (tool.type !== "tool_call") continue;
    if (tool.status === "failed") failed++;
    if (isImageStep(tool)) images += Number(tool.status === "completed");
    else if (tool.kind === "execute") commands.push(tool);
    else if (tool.kind === "read" || tool.kind === "search") read.push(tool);
    else if (tool.kind === "fetch" || tool.kind === "mcp") web++;
    else if (tool.kind === "edit" || tool.kind === "delete" || tool.kind === "move") {
      edits.push(tool);
      const stats = diffStats(tool.content);
      additions += stats.additions;
      deletions += stats.deletions;
    }
  }
  const words = (tools: ItemOf<"tool_call">[], one: MessageKey, many: MessageKey) =>
    (tools.length === 1 && doneWords(tools[0]!, toolTitle(tools[0]!, t), t)) || plural(t, tools.length, one, many);
  const parts: ReturnType<typeof workSummary> = [];
  if (read.length) parts.push({ icon: <FileTextIcon />, text: words(read, "group.readOne", "group.read") });
  if (edits.length) parts.push({
    icon: <FilePenIcon />,
    text: (
      <>
        {words(edits, "group.editedOne", "group.edited")}
        {additions + deletions > 0 ? <Changes additions={additions} deletions={deletions} /> : null}
      </>
    ),
  });
  if (commands.length) parts.push({ icon: <TerminalIcon />, text: words(commands, "group.ranOne", "group.ran") });
  if (web) parts.push({ icon: <GlobeIcon />, text: plural(t, web, "group.webOne", "group.web") });
  if (images) parts.push({ icon: <ImageIcon />, text: plural(t, images, "group.imagesOne", "group.images") });
  if (!parts.length) parts.push(items.every((item) => item.type === "reasoning")
    ? { icon: <SparklesIcon />, text: t("item.thought") }
    : { icon: <WrenchIcon />, text: plural(t, items.length, "group.workedOne", "group.worked") });
  if (failed) parts.push({
    text: <span className="text-destructive-foreground">{plural(t, failed, "group.failedOne", "group.failed")}</span>,
  });
  return parts;
}

const STEP_PAGE = 32;
const FollowingTimeline = createContext(false);

function GroupItems({ items, threadId }: { items: Item[]; threadId: string }) {
  const t = useT();
  const find = use(FindRevealContext);
  const step = use(StepRevealContext);
  // Keep inspected steps mounted when a live group grows or a page is prepended.
  const following = use(FollowingTimeline);
  const [first, setFirst] = useState<number>();
  const tail = Math.max(0, items.length - STEP_PAGE);
  let start = first === undefined ? tail : Math.min(tail, lowerBound(items, item => item.ordinal >= first));
  if (start && (find || step)) {
    const target = items.findIndex(item => item.id === find?.itemId || item.id === step?.id);
    if (target >= 0 && target < start) start = target;
  }
  const visible = items[start]!.ordinal;
  useLayoutEffect(() => {
    if (!following || start < tail) setFirst(current => Math.min(current ?? visible, visible));
  }, [following, start, tail, visible]);
  return (
    <StepsContext value={true}>
      {start > 0 && (
        <Button size="xs" variant="outline" onClick={() => setFirst(items[Math.max(0, start - STEP_PAGE)]!.ordinal)}>
          {t("thread.loadOlder")}
        </Button>
      )}
      <div className="work-steps mb-1" onFocusCapture={() => setFirst(visible)} onPointerDownCapture={() => setFirst(visible)}>
        {(start ? items.slice(start) : items).map((item) => {
          const beside = item.type === "agent_message";
          return (
            <div
              key={item.id}
              data-item-id={item.id}
              data-beside={beside || undefined}
              className={beside ? "py-1 ps-6 [&_.chat-markdown]:text-xs [&_.chat-markdown]:text-muted-foreground" : undefined}
            >
              <ItemView item={item} threadId={threadId} />
            </div>
          );
        })}
      </div>
    </StepsContext>
  );
}

/** The mark and the name of the agent that answers. */
function Speaker({ threadId }: { threadId: string }) {
  const agentId = useStore((s) => (s.threads[threadId] ?? s.open[threadId]?.summary)?.agentId) ?? threadId.split(":")[0]!;
  const name = useStore((s) => s.agents.find((agent) => agent.id === agentId)?.name);
  return (
    <div className="mb-1.5 flex items-center gap-2">
      <span className="grid size-6 shrink-0 place-items-center rounded-lg border border-foreground/9 bg-card"><AgentIcon agentId={agentId} className="size-3.5" /></span>
      <span className="truncate text-[13px] font-semibold">{name ?? agentId}</span>
    </div>
  );
}

const WorkGroup = memo(function WorkGroup({ id, items, live, working, threadId, className, speaks }: {
  id: string; items: Item[]; live: boolean; working: boolean; threadId: string; className: string; speaks: boolean;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const contains = (itemId: string) => items.some((item) => item.id === itemId);
  useFindReveal(contains, () => setOpen(true));
  useStepReveal(contains, () => setOpen(true));
  const last = items.at(-1)!;
  // The line at the end shows the step under way. Without that line, as while an approval waits,
  // the step keeps a row of its own below the group.
  const carried = live && working && isCarried(last);
  const tail = live && !working && items.length > 1 ? last : undefined;
  const row = (content: ReactNode) => (
    <div data-row-id={`group:${id}`} data-work-group={live ? "live" : "done"} className={content ? className : undefined}>
      {content && speaks ? <Speaker threadId={threadId} /> : null}
      {content}
    </div>
  );
  if (items.length === 1 && last.type !== "agent_message") {
    return row(carried && !open ? null : (
      <div data-item-id={last.id}>
        <ItemView item={last} threadId={threadId} />
      </div>
    ));
  }

  const done = carried || tail ? items.slice(0, -1) : items;
  return row(
    <>
      <WorkLogRow
        expanded={open}
        onToggle={() => setOpen(!open)}
        aside={open ? null : <GroupImages items={done} />}
        label={
          <span title={plural(t, done.length, "group.workedOne", "group.worked")}>
            {workSummary(done, t).map(({ icon, text }, index) => (
              <span key={index} className={cn(index > 0 && "ms-4")}>
                {icon ? <span className="me-1.5 inline-block align-[-2px] text-icon-muted [&>svg]:size-3.5">{icon}</span> : null}
                {text}
              </span>
            ))}
          </span>
        }
      >
        {open ? <GroupItems items={tail ? done : items} threadId={threadId} /> : null}
      </WorkLogRow>
      {tail && (
        <div data-item-id={tail.id}>
          <ItemView item={tail} threadId={threadId} />
        </div>
      )}
    </>,
  );
});

/** The turn's own line: what the agent does now, and for how long the turn has run. Its mark is the
 *  only one that moves in the conversation. */
function WorkingRow({ threadId, turnKey, seedTs, step, onOpen }: {
  threadId: string; turnKey: string; seedTs: number | null; step?: Item; onOpen?: (id: string) => void;
}) {
  const t = useT();
  const remote = useStore((s) => !!s.app?.remoteClient);
  const now = useNow(1000);
  const [startedAt] = useState(() => resolveWorkingStart(threadId, turnKey, seedTs, remote));
  const elapsed = formatDuration(Math.max(0, now - startedAt));
  return (
    <div className="mt-2.5">
      {step ? <StepUnderWay threadId={threadId} step={step} elapsed={elapsed} onOpen={onOpen} />
        : <NowLine text={t("now.work")} elapsed={elapsed} />}
    </div>
  );
}

function StepUnderWay({ threadId, step, elapsed, onOpen }: {
  threadId: string; step: Item; elapsed: string; onOpen?: (id: string) => void;
}) {
  const t = useT();
  const item = useLiveItem(threadId, step);
  if (item.type === "tool_call") {
    return <NowLine text={nowWords(item, toolTitle(item, t), t)} elapsed={elapsed} onClick={isCarried(item) ? () => onOpen?.(item.id) : undefined} />;
  }
  if (item.type === "reasoning") {
    const detail = reasoningPreview(streamText(item)?.tail ?? item.text.slice(-4096), true);
    return <NowLine text={t("item.thinking")} detail={detail} elapsed={elapsed} onClick={detail ? () => onOpen?.(item.id) : undefined} />;
  }
  return <NowLine text={t("now.reply")} elapsed={elapsed} />;
}

function NowLine({ text, detail, elapsed, onClick }: { text: string; detail?: string; elapsed: string; onClick?: () => void }) {
  const Row = onClick ? "button" : "div";
  return (
    <Row
      type={onClick ? "button" : undefined}
      onClick={onClick}
      className={cn(
        "flex min-h-7 w-full min-w-0 items-center gap-2 px-0.5 text-start text-[13px] leading-5 text-foreground/80",
        onClick && "cursor-pointer rounded-md transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
      )}
    >
      <WorkingMark className="-ms-0.5 size-6" />
      <span className="min-w-0 max-w-[70%] shrink-0 truncate font-medium">{text}</span>
      {detail ? <span className="min-w-0 truncate text-muted-foreground">{detail}</span> : null}
      <span className="shrink-0 tabular-nums text-muted-foreground">· {elapsed}</span>
    </Row>
  );
}

/** What the end of a turn shows below its last answer. */
function turnClose({ closed, active }: RowModel, item: Item) {
  const { answers, changedFiles } = closed && item.ordinal <= closed.ordinal ? closed.part : active;
  const answer = item.type === "turn_end" ? answers.ends.get(item.id) : answers.fallbacks.get(item.id);
  const closesTurn = item.type === "turn_end" || (item.type === "agent_message" && answer);
  return {
    readAnswer: answer ? () => answers.read(answer) : undefined,
    files: closesTurn && item.turnId ? changedFiles.get(item.turnId) : undefined,
  };
}

/** Rows of an earlier segment. They are there to read: the conversation goes on in another place, so
 * nothing here can be edited, taken back, forked or answered. */
const PastSegmentRows = memo(function PastSegmentRows({ part, from, to, previous, next, threadId, gap }: {
  part: PastPart; from: number; to: number; previous?: Segment; next?: PastSegment; threadId: string; gap: Gap | null;
}) {
  const t = useT();
  const { segment, model } = part;
  const cwd = useStore((s) => (s.threads[segment.threadId] ?? s.open[threadId]?.summary)?.cwd ?? null);
  const pictures = useCallback(() => conversationPictures(segment.items, cwd, t), [segment.items, cwd, t]);
  const rows = part.rows.slice(from, to);
  return (
    <ThreadCwdContext value={cwd}>
      <PicturesContext value={pictures}>
        <UnobservedCallsContext value={Infinity}>
          {rows.map((current, index) => {
            const preceding = rows[index - 1] ?? previous;
            if (current.kind === "takeover") {
              const empty = part.rows.length === 1 && !segment.hasMore;
              return <TakeoverLine key={current.item.id} rowId={current.item.id} threadId={threadId} next={next}
                note={segment.gone ? "gone" : empty ? "empty" : null} gap={gap} />;
            }
            const speaks = !!preceding && isAnswered(preceding, rows[index - 2]) && first(current).type !== "user_message";
            if (current.kind === "group") {
              return <WorkGroup key={`group:${current.id}`} id={current.id} items={current.items} live={false} working={false}
                threadId={segment.threadId} className={spacing(preceding, current)} speaks={speaks} />;
            }
            const { item } = current;
            const { readAnswer, files } = turnClose(model, item);
            return (
              <div key={item.id} data-item-id={item.id} data-row-id={item.id} className={spacing(preceding, current)}>
                {speaks ? <Speaker threadId={segment.threadId} /> : null}
                <ItemView item={item} threadId={segment.threadId} readAnswer={item.type === "turn_end" ? readAnswer : undefined} />
                {item.turnId && files?.length ? <TurnChangesCard files={files} turnId={item.turnId} /> : null}
                {item.type === "agent_message" && readAnswer ? <div className="mt-1.5"><AnswerFooter readAnswer={readAnswer} /></div> : null}
              </div>
            );
          })}
        </UnobservedCallsContext>
      </PicturesContext>
    </ThreadCwdContext>
  );
});

const TimelineRows = memo(function TimelineRows({ rows, previous, bottom, model, items, threadId }: {
  rows: Segment[]; previous?: Segment; bottom: number; model: RowModel; items: Item[]; threadId: string;
}) {
  const t = useT();
  const cwd = useStore((s) => s.open[threadId]?.summary.cwd ?? null);
  const threadStatus = useStore((s) => s.open[threadId]?.summary.status);
  const running = threadStatus === "running" || threadStatus === "awaiting_input";
  const afterAnswer = useStore((s) => s.open[threadId]?.summary.afterAnswer);
  const working = useStore((s) => turnRunning(s.open[threadId]?.summary.status, s.open[threadId]?.pendingRequests)) && !afterAnswer;
  // The core says so only while an answer is the last thing in the turn.
  const answered = afterAnswer ? items.findLast((item) => item.type !== "notice")?.id : undefined;
  const forkCaps = useStore((s) => {
    const summary = s.threads[threadId] ?? s.open[threadId]?.summary;
    if (!summary?.resumable || summary.status === "running" || summary.status === "awaiting_input") return 0;
    const fork = s.agents.find((agent) => agent.id === summary.agentId)?.capabilities.fork;
    return (fork?.atTurn ? 1 : 0) | (fork?.whole ? 2 : 0);
  });
  const canForkAtTurn = (forkCaps & 1) !== 0;
  const canForkWhole = (forkCaps & 2) !== 0;
  const historyCaps = useStore((s) => {
    const summary = s.threads[threadId] ?? s.open[threadId]?.summary;
    if (!summary?.resumable || summary.status === "running" || summary.status === "awaiting_input") return 0;
    const edit = s.agents.find((agent) => agent.id === summary.agentId)?.capabilities.historyEdit;
    return (edit?.rollbackConversation ? 1 : 0) | (edit?.rewindFiles ? 2 : 0) | (edit?.previewRewindFiles ? 4 : 0);
  });
  const succeeded = !!useSuccessor(threadId);
  const canEdit = !succeeded && (historyCaps & 1) !== 0;
  const canRewind = !succeeded && (historyCaps & 2) !== 0;
  const canPreviewRewind = (historyCaps & 4) !== 0;
  const [historyEdit, setHistoryEdit] = useState<HistoryEditTarget | null>(null);
  const loaded = useStore((s) => s.open[threadId]?.items) ?? items;
  const hasMore = useStore((s) => !!s.open[threadId]?.hasMore);
  const editable = useMemo(() => (canEdit ? turnOpeners(loaded, hasMore) : new Set<string>()), [canEdit, loaded, hasMore]);
  const observed = useStore((s) => !!(s.threads[threadId] ?? s.open[threadId]?.summary)?.live) || running;
  const { lastTurnEndId } = model;
  const { lastUserMessageId, latestTurnStart } = useMemo(() => {
    const latest = loaded.findLast((item) => item.type === "user_message");
    return {
      lastUserMessageId: latest?.id,
      latestTurnStart: latest?.turnId ? loaded.find((item) => item.type === "user_message" && item.turnId === latest.turnId) : undefined,
    };
  }, [loaded]);
  const segments = rows;

  const forkFor = (item: Item, isLastTurn: boolean): { onFork?: () => void; forkLabel?: string } => {
    if (item.type !== "turn_end") return {};
    const turnId = item.turnId;
    if (canForkAtTurn && turnId) return { onFork: () => void actions.forkThread(threadId, turnId), forkLabel: t("item.forkFromHere") };
    if (canForkWhole && isLastTurn) return { onFork: () => void actions.forkThread(threadId), forkLabel: t("thread.fork") };
    return {};
  };

  const unobserved = useMemo(() => unobservedBefore(observed, items), [observed, items]);

  const led = useStore((s) => !!(s.threads[threadId] ?? s.open[threadId]?.summary)?.parentLed);
  const { turnKey, seedTs } = useMemo(() => {
    let lastEndIdx = -1;
    for (let index = items.length - 1; index >= 0; index -= 1) {
      if (items[index]!.type === "turn_end") {
        lastEndIdx = index;
        break;
      }
    }
    const tail = items.slice(lastEndIdx + 1);
    // A message begins the turn, except for a child that only its parent sets to work. What the
    // user says to that one comes in the middle.
    const sent = led ? undefined : tail.find((entry) => entry.type === "user_message");
    const first = sent ?? tail.find((entry) => entry.type !== "user_message" && entry.ts !== null);
    return {
      turnKey: lastEndIdx >= 0 ? items[lastEndIdx]!.id : "init",
      seedTs: first?.ts ?? null,
    };
  }, [items, led]);

  const [revealed, setRevealed] = useState<{ id: string; nonce: number } | null>(null);
  // The last thing in the turn that has not ended. An approval has its own card.
  const under = working ? items.findLast((item) => item.type !== "request" && isUnsettled(item)
    && !(item.type === "tool_call" && item.status === "pending")) : undefined;

  const pictures = useCallback(
    () => conversationPictures(useStore.getState().open[threadId]?.items ?? [], cwd, t),
    [threadId, cwd, t],
  );

  return (
    <ThreadCwdContext value={cwd}>
      <PicturesContext value={pictures}>
      <StepRevealContext value={revealed}>
      <UnobservedCallsContext value={unobserved}>
        {segments.map((current, index) => {
          const preceding = segments[index - 1] ?? previous;
          const speaks = !!preceding && isAnswered(preceding, segments[index - 2]) && first(current).type !== "user_message";
          if (current.kind === "takeover") return null;
          if (current.kind === "group" && current.agents) {
            return (
              <div key={`group:${current.id}`} data-row-id={`group:${current.id}`} className={spacing(preceding, current)}>
                {speaks ? <Speaker threadId={threadId} /> : null}
                <AgentCards items={current.items} threadId={threadId} />
              </div>
            );
          }
          if (current.kind === "group") {
            return (
              <WorkGroup key={`group:${current.id}`} id={current.id} items={current.items} live={current.live}
                working={current.live && working} threadId={threadId} className={spacing(preceding, current)} speaks={speaks} />
            );
          }
          const isLastTurn = current.item.type === "turn_end" && current.item.id === lastTurnEndId;
          const fork = forkFor(current.item, isLastTurn);
          const item = current.item;
          const { readAnswer, files } = turnClose(model, item);
          const { turnId } = item;
          const isUser = item.type === "user_message";
          const undoId = isLastTurn && canRewind && !running && latestTurnStart && latestTurnStart.turnId === turnId ? latestTurnStart.id : null;
          return (
            <div key={item.id} data-item-id={item.id} data-row-id={item.id} className={spacing(preceding, current)}>
              {speaks ? <Speaker threadId={threadId} /> : null}
              <ItemView
                item={item}
                threadId={threadId}
                readAnswer={item.type === "turn_end" ? readAnswer : undefined}
                isLastTurn={isLastTurn}
                onFork={fork.onFork}
                forkLabel={fork.forkLabel}
                onEdit={isUser && turnId && lastUserMessageId && editable.has(item.id)
                  ? () => setHistoryEdit({ kind: "edit", turnId, lastUserMessageId, content: item.content })
                  : undefined}
                onRewindFiles={isUser && canRewind ? () => setHistoryEdit({ kind: "rewind", userMessageId: item.id }) : undefined}
              />
              {turnId && files?.length ? (
                <TurnChangesCard files={files} turnId={turnId}
                  onUndo={undoId ? () => setHistoryEdit({ kind: "rewind", userMessageId: undoId }) : undefined} />
              ) : null}
              {item.type === "agent_message" && (readAnswer || item.id === answered) ? (
                <div className="mt-1.5">
                  <AnswerFooter readAnswer={readAnswer ?? (() => stripRefTagsToMarkdown(item.text))}
                    runs={item.id === answered ? afterAnswer : undefined} />
                </div>
              ) : null}
            </div>
          );
        })}
      </UnobservedCallsContext>
      </StepRevealContext>
      </PicturesContext>
      {bottom > 0 ? <div aria-hidden style={{ height: bottom }} /> : null}
      {working ? <WorkingRow key={`${threadId}:${turnKey}`} threadId={threadId} turnKey={turnKey} seedTs={seedTs}
        step={under} onOpen={(id) => setRevealed((last) => ({ id, nonce: (last?.nonce ?? 0) + 1 }))} /> : null}
      {historyEdit?.kind === "edit" ? (
        <EditDialog threadId={threadId} edit={historyEdit} onClose={() => setHistoryEdit(null)} />
      ) : historyEdit?.kind === "rewind" ? (
        <RewindFilesDialog
          threadId={threadId}
          userMessageId={historyEdit.userMessageId}
          canPreview={canPreviewRewind}
          onClose={() => setHistoryEdit(null)}
        />
      ) : null}
    </ThreadCwdContext>
  );
});

type EditTarget = { kind: "edit"; turnId: string; lastUserMessageId: string; content: ContentBlock[] };
type HistoryEditTarget = EditTarget | { kind: "rewind"; userMessageId: string };

/** A message that joined a running turn cannot be taken back alone, so only the one that opened the
 * turn can be edited. The oldest loaded turn may open on a page that is not loaded yet. */
function turnOpeners(items: Item[], hasMore: boolean) {
  const opened = new Set<string>();
  if (hasMore && items[0]?.turnId) opened.add(items[0].turnId);
  const openers = new Set<string>();
  for (const item of items) {
    if (item.type !== "user_message" || !item.turnId || opened.has(item.turnId)) continue;
    opened.add(item.turnId);
    if (!isNews(item)) openers.add(item.id);
  }
  return openers;
}

function EditDialog({ threadId, edit, onClose }: { threadId: string; edit: EditTarget; onClose: () => void }) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [leftover, setLeftover] = useState(false);
  const confirm = () => {
    setBusy(true);
    void actions.rollbackThread(threadId, edit.turnId, edit.lastUserMessageId, edit.content, leftover || undefined).then(({ keepDraft, restoredImages, leftover }) => {
      setBusy(false);
      if (leftover) setLeftover(true);
      if (!keepDraft) return;
      if (!restoredImages) toast.info(t("history.imagesNotRestored"));
      onClose();
      requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(`textarea[data-composer="${CSS.escape(threadId)}"]`)?.focus());
    });
  };
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogPopup className="max-w-md" showClose={!busy}>
        <div className="flex flex-col gap-4 p-5">
          <div className="flex flex-col gap-1.5 pe-8">
            <DialogTitle>{t("history.rollbackTitle")}</DialogTitle>
            <DialogDescription>{t("history.rollbackBody")}</DialogDescription>
          </div>
          {leftover ? <LeftoverWarning /> : null}
          <div className="flex justify-end gap-2">
            <Button variant="ghost" disabled={busy} onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button variant={leftover ? "destructive" : undefined} disabled={busy} onClick={confirm}>
              {busy ? <Spinner className="size-3.5" /> : null}
              {t(leftover ? "history.leftoverConfirm" : "history.rollbackConfirm")}
            </Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}

type RewindState =
  | { phase: "loading" }
  | { phase: "ready"; result: RewindFilesResult | null }
  | { phase: "error"; message: string }
  | { phase: "skipped"; count: number };

function RewindFilesDialog({
  threadId,
  userMessageId,
  canPreview,
  onClose,
}: {
  threadId: string;
  userMessageId: string;
  canPreview: boolean;
  onClose: () => void;
}) {
  const t = useT();
  const [state, setState] = useState<RewindState>(canPreview ? { phase: "loading" } : { phase: "ready", result: null });
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!canPreview) return;
    let cancelled = false;
    actions
      .rewindFiles(threadId, userMessageId, true)
      .then((result) => !cancelled && setState({ phase: "ready", result }))
      .catch((error: unknown) => !cancelled && setState({ phase: "error", message: errorMessage(error) }));
    return () => {
      cancelled = true;
    };
  }, [threadId, userMessageId, canPreview]);

  const confirm = () => {
    setBusy(true);
    actions
      .rewindFiles(threadId, userMessageId, false)
      .then((result) => {
        const skippedLinks = Array.isArray(result.skippedLinks) ? result.skippedLinks.length : result.skippedLinks;
        if (!result.canRewind) setState({ phase: "ready", result });
        else if (skippedLinks > 0) setState({ phase: "skipped", count: skippedLinks });
        else {
          toast.success(t("history.rewound"));
          onClose();
        }
      })
      .catch((error: unknown) => setState({ phase: "error", message: errorMessage(error) }))
      .finally(() => setBusy(false));
  };

  const preview = state.phase === "ready" ? state.result : null;
  const failure =
    state.phase === "error" ? state.message : preview && !preview.canRewind ? (preview.error ?? t("history.rewindUnavailable")) : null;
  const ready = state.phase === "ready" && !failure;

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogPopup className="max-w-md" showClose={!busy}>
        <div className="flex min-h-0 flex-col gap-4 p-5">
          <div className="flex flex-col gap-1.5 pe-8">
            <DialogTitle>{t(state.phase === "skipped" ? "history.rewound" : "history.rewindTitle")}</DialogTitle>
            {ready ? <DialogDescription>{t("history.rewindBody")}</DialogDescription> : null}
          </div>
          {state.phase === "skipped" ? (
            <p className="rounded-lg border border-warning/32 bg-warning-surface px-3 py-2 text-sm text-warning-foreground">
              {t("history.rewoundSkipped", { n: state.count })}
            </p>
          ) : state.phase === "loading" ? (
            <div className="flex items-center gap-2 text-sm text-muted-foreground">
              <Spinner className="size-3.5" />
              {t("history.checking")}
            </div>
          ) : failure ? (
            <p className="rounded-lg border border-destructive/24 bg-destructive/4 px-3 py-2 text-sm text-destructive-foreground">{failure}</p>
          ) : preview ? (
            <RewindPreview result={preview} />
          ) : null}
          <div className="flex justify-end gap-2">
            {ready ? (
              <>
                <Button variant="ghost" disabled={busy} onClick={onClose}>
                  {t("common.cancel")}
                </Button>
                <Button disabled={busy} onClick={confirm}>
                  {busy ? <Spinner className="size-3.5" /> : null}
                  {t("history.rewindConfirm")}
                </Button>
              </>
            ) : (
              <Button variant="ghost" onClick={onClose}>
                {t("common.close")}
              </Button>
            )}
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}

function RewindPreview({ result }: { result: RewindFilesResult }) {
  const t = useT();
  const files = result.filesChanged;
  return (
    <div className="flex min-h-0 flex-col gap-2">
      {files.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("history.rewindNoFiles")}</p>
      ) : (
        <>
          <div className="flex items-baseline justify-between gap-2 text-xs text-muted-foreground">
            <span>{t("history.rewindFileList", { n: files.length })}</span>
            {result.insertions || result.deletions ? (
              <span className="font-mono tabular-nums">
                <span className="text-diff-addition-foreground">+{result.insertions ?? 0}</span>{" "}
                <span className="text-diff-deletion-foreground">−{result.deletions ?? 0}</span>
              </span>
            ) : null}
          </div>
          <ul className="max-h-48 overflow-y-auto rounded-lg border bg-muted/40 px-3 py-2 font-mono text-xs">
            {files.map((file) => (
              <li key={file} className="truncate py-0.5" title={file}>
                {file}
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

/** A thread's items. The timeline owns the scroller: it windows long threads, loads older
 * pages on demand and stays pinned to the bottom while streaming unless the user scrolled up. */
export function Timeline({
  threadId,
  footer,
  dockRequests = false,
  isPrimary = false,
}: {
  threadId: string;
  footer?: React.ReactNode;
  dockRequests?: boolean;
  isPrimary?: boolean;
}) {
  return <ScrollingTimeline key={threadId} threadId={threadId} footer={footer} dockRequests={dockRequests} isPrimary={isPrimary} />;
}

function ScrollingTimeline({
  threadId,
  footer,
  dockRequests,
  isPrimary,
}: {
  threadId: string;
  footer?: React.ReactNode;
  dockRequests: boolean;
  isPrimary: boolean;
}) {
  const t = useT();
  const thread = useStore((s) => s.open[threadId]);
  const past = usePast((s) => s[threadId]);
  const history = past?.history;
  const begins = history?.first ?? 0;
  const earlier = buildPast(history?.segments);
  const pastCount = earlier.segments.length;
  const items = useMemo(() => {
    const page = presentItems(thread?.items ?? [], begins);
    if (dockRequests || !thread?.pendingRequests.length) return page;
    const older = thread.pendingRequests.filter(item => item.ordinal < (page[0]?.ordinal ?? Infinity));
    return older.length ? [...older, ...page] : page;
  }, [dockRequests, thread?.items, thread?.pendingRequests, begins]);
  const cwd = thread?.summary.cwd ?? null;
  const measured = useMemo(() => ({ pages: new WeakSet<Item[]>(), replies: new WeakSet<Item>() }), [threadId, cwd]);
  // The pictures of a page have their room before the reader gets to them.
  useEffect(() => {
    const sources: ImageSource[] = [];
    const scan = (list: Item[]) => {
      if (measured.pages.has(list)) return;
      const change = itemListChanges.get(list);
      const previous = change?.previous.deref();
      const start = change && previous && measured.pages.has(previous) ? Math.max(0, change.from) : 0;
      for (let i = start; i < list.length; i++) {
        const item = list[i]!;
        if (item.type !== "agent_message" || item.streaming || measured.replies.has(item)) continue;
        measured.replies.add(item);
        for (const picture of replyPictures(item.text, cwd)) sources.push(picture.source);
      }
      measured.pages.add(list);
    };
    history?.segments.forEach(segment => scan(segment.items));
    scan(items);
    if (sources.length) expectSizes(sources);
  }, [history?.segments, items, cwd, measured]);
  const scrollerRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const [memory] = useState(() => scrollMemory.get(threadId));
  const initialFollowing = memory ? memory.following : true;
  const [followMode, setFollowMode] = useState<FollowMode>(initialFollowing ? "following" : "released");
  const followRef = useRef(followMode);
  const changeFollowMode = useCallback((mode: FollowMode) => {
    if (followRef.current === mode) return;
    followRef.current = mode;
    setFollowMode(mode);
  }, []);
  const atBottomRef = useRef(initialFollowing);
  const restoredRef = useRef(false);
  const prependAnchorRef = useRef<VisibleAnchor | null>(null);
  const loadingOlderRef = useRef(false);
  const [stalled, setStalled] = useState(false);
  const stalledRef = useRef(stalled);
  stalledRef.current = stalled;
  const backfillPagesRef = useRef(0);
  const backfillingRef = useRef(false);
  const mountedRef = useRef(true);
  const pointerScrollRef = useRef(false);
  const draggedDownRef = useRef(false);
  const draggingInsideRef = useRef(false);
  const middleAutoscrollRef = useRef(false);
  const userUpUntilRef = useRef(0);
  const olderIntentUntilRef = useRef(0);
  const userDownUntilRef = useRef(0);
  const upwardAccumRef = useRef(0);
  const downwardAccumRef = useRef(0);
  const lastScrollRef = useRef({ top: 0, maxTop: 0 });
  const restoreAnchorRef = useRef<VisibleAnchor | null>(
    memory?.anchorItemId ? { itemId: memory.anchorItemId, offset: memory.anchorOffset } : null,
  );
  const lastAnchorRef = useRef(restoreAnchorRef.current);
  const [atBottom, setAtBottom] = useState(initialFollowing);
  const [startOrdinal, setStartOrdinal] = useState<number | null>(initialFollowing ? null : (memory?.start ?? null));
  const [restoreTick, setRestoreTick] = useState(0);
  const startOrdinalRef = useRef(startOrdinal);
  startOrdinalRef.current = startOrdinal;

  const running = atWork(thread?.summary);
  const model = useMemo(() => buildRows(items, running, dockRequests), [items, running, dockRequests]);
  const segments = useMemo(() => (pastCount ? earlier.segments.concat(model.segments) : model.segments), [earlier, pastCount, model.segments]);
  const keys = useMemo(() => (pastCount ? earlier.keys.concat(model.keys) : model.keys), [earlier, pastCount, model.keys]);
  const segmentsRef = useRef(segments);
  segmentsRef.current = segments;
  const anchoredRow = startOrdinal === null ? segments.length : rowAtOrdinal(segments, startOrdinal);
  const unread = lacksOlder(thread, begins);
  const firstRow = anchoredRow < segments.length ? anchoredRow : Math.max(unread ? pastCount : 0, segments.length - INITIAL_ROWS);
  const inPast = firstRow < pastCount;
  // Earlier segments show once the present one is complete. A reader who is there already stays there.
  const lacksOwn = unread && !inPast;
  const lacksOwnRef = useRef(lacksOwn);
  lacksOwnRef.current = lacksOwn;
  const firstRowRef = useRef(firstRow);
  firstRowRef.current = firstRow;
  const effectiveStart = segments[firstRow] ? first(segments[firstRow]).ordinal : (items[0]?.ordinal ?? 0);
  const effectiveStartRef = useRef(effectiveStart);
  effectiveStartRef.current = effectiveStart;
  const windowRows = useMemo(() => ({
    keys,
    estimate: (index: number) => {
      const row = segments[index]!;
      if (row.kind === "group" && row.agents) return Math.ceil(row.items.length / 2) * 206;
      return row.kind !== "item" || row.item.type === "turn_end" ? 48 : 104;
    },
  }), [keys]);
  const pastError = past?.error ?? null;
  const lacksPast = !!thread && (canLoadEarlier(history) || (!!past && history === undefined && (!!pastError || past.loading)));
  const canLoadMore = firstRow > 0 || lacksOwn || lacksPast;
  const loadingOlder = lacksOwn ? !!thread?.loadingOlder : !!past?.loading;
  // The present segment is short, so there is room for what came before.
  const fillsRef = useRef(false);
  fillsRef.current = !unread && !!history && !history.segments.length && canLoadEarlier(history);
  const restoreAnchorId = restoreAnchorRef.current?.itemId;
  const savedAnchor = !restoredRef.current && restoreAnchorId
    ? itemAt(threadId, restoreAnchorId)
    : undefined;
  const savedRow = savedAnchor ? segments[rowContaining(segments, savedAnchor.id, savedAnchor.ordinal)] : undefined;
  const showingLatestWhileRestoring = !restoredRef.current && !initialFollowing && !savedRow;
  const rowWindow = useTimelineWindow(
    windowRows, firstRow, scrollerRef, contentRef, canLoadMore,
    followMode === "following" || showingLatestWhileRestoring, savedRow ? rowKey(savedRow) : undefined,
  );
  const { start: windowStart, end: windowEnd, reveal: revealWindow, reconcileViewport } = rowWindow;
  const reconcileViewportRef = useRef(reconcileViewport);
  reconcileViewportRef.current = reconcileViewport;
  const ownStart = Math.max(windowStart, pastCount) - pastCount;
  const ownEnd = Math.max(windowEnd, pastCount) - pastCount;
  const rows = useMemo(() => model.segments.slice(ownStart, ownEnd), [model.segments, ownStart, ownEnd]);
  const allMarkers = useMemo(
    () => (pastCount && !lacksOwn ? earlier.markers.concat(model.markers) : model.markers),
    [earlier, pastCount, lacksOwn, model.markers],
  );
  const markers = isPrimary ? allMarkers : [];

  const renderedRow = useCallback((scroller: HTMLElement, itemId: string) => {
    const item = itemAt(threadId, itemId);
    const rows = segmentsRef.current;
    const index = item ? rowContaining(rows, itemId, item.ordinal) : -1;
    return findRowByItemId(scroller, index >= 0 ? first(rows[index]!).id : itemId);
  }, [threadId]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const syncAtBottom = useCallback((next: boolean) => {
    if (atBottomRef.current === next) return;
    atBottomRef.current = next;
    setAtBottom(next);
  }, []);

  const persistMemory = useCallback(
    (scroller: HTMLDivElement | null, following: boolean) => {
      if (!restoredRef.current) return;
      const anchor = following ? null : (
        scroller ? captureVisibleAnchor(scroller, contentRef.current, lastAnchorRef.current?.row) : lastAnchorRef.current
      );
      if (!anchor && !following) return;
      if (anchor) lastAnchorRef.current = anchor;
      else if (following) lastAnchorRef.current = null;
      scrollMemory.set(threadId, {
        following,
        anchorItemId: anchor?.itemId ?? null,
        anchorOffset: anchor?.offset ?? 0,
        start: following ? null : startOrdinalRef.current,
      });
    },
    [threadId],
  );

  const writeScrollTop = useCallback((scroller: HTMLDivElement, target: number, maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight)) => {
    const clamped = Math.max(0, Math.min(target, maxTop));
    if (Math.abs(scroller.scrollTop - clamped) > 0.5) {
      scroller.scrollTop = clamped;
    }
    upwardAccumRef.current = 0;
    downwardAccumRef.current = 0;
    lastScrollRef.current = { top: scroller.scrollTop, maxTop };
  }, []);

  const commitRelease = useCallback(
    (scroller: HTMLDivElement) => {
      const wasFollowing = followRef.current === "following";
      changeFollowMode("released");
      if (wasFollowing && startOrdinalRef.current === null) {
        setStartOrdinal(effectiveStartRef.current);
      }
      const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
      syncAtBottom(maxTop - scroller.scrollTop < BOTTOM_SLACK);
      persistMemory(scroller, false);
    },
    [changeFollowMode, persistMemory, syncAtBottom],
  );

  const stopRestoring = useCallback((scroller: HTMLDivElement) => {
    if (restoredRef.current || followRef.current === "following") return;
    restoredRef.current = true;
    commitRelease(scroller);
    setRestoreTick((tick) => tick + 1);
  }, [commitRelease]);

  const pinToBottom = useCallback(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
    const prev = lastScrollRef.current;
    const userUp =
      performance.now() <= userUpUntilRef.current ||
      pointerScrollRef.current ||
      middleAutoscrollRef.current ||
      draggingInsideRef.current;
    if (restoredRef.current && userUp && maxTop >= prev.maxTop && scroller.scrollTop < prev.top - 1) {
      commitRelease(scroller);
      return;
    }
    writeScrollTop(scroller, maxTop, maxTop);
    persistMemory(scroller, true);
  }, [commitRelease, persistMemory, writeScrollTop]);

  /** The only place the window returns to the tail: the reader explicitly came back to the latest
   * messages. Pinning and scrolling never trim, so loading older rows cannot be undone in a loop. */
  const enterFollow = useCallback(
    (scrollNow: boolean) => {
      changeFollowMode("following");
      restoredRef.current = true;
      middleAutoscrollRef.current = false;
      olderIntentUntilRef.current = 0;
      syncAtBottom(true);
      const scroller = scrollerRef.current;
      const atExactBottom = !scroller || scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= 2;
      if ((scrollNow || atExactBottom) && startOrdinalRef.current !== null) setStartOrdinal(null);
      if (scrollNow && scroller) writeScrollTop(scroller, Infinity);
      persistMemory(scroller, true);
    },
    [changeFollowMode, persistMemory, syncAtBottom, writeScrollTop],
  );

  const showOlderRows = useCallback((scroller: HTMLDivElement, rows: Segment[], start: number) => {
    const firstOlder = rows[start];
    if (!firstOlder) return;
    const anchor = captureVisibleAnchor(scroller, contentRef.current);
    const item = anchor ? itemAt(threadId, anchor.itemId) : undefined;
    const anchorRow = item ? rowContaining(rows, item.id, item.ordinal) : -1;
    if (anchor && anchorRow >= start) {
      const bottom = anchor.row && anchor.row.getBoundingClientRect().bottom - scroller.getBoundingClientRect().top;
      prependAnchorRef.current = { ...anchor, bottom };
      revealWindow(rowKey(rows[anchorRow]!));
    } else {
      // A scrollbar jump or an offscreen click can leave the old virtual window outside the
      // viewport. Mount the new first row before another automatic fetch can run.
      prependAnchorRef.current = { itemId: first(firstOlder).id, offset: 0 };
      revealWindow(rowKey(firstOlder));
    }
    setStartOrdinal(first(firstOlder).ordinal);
  }, [threadId, revealWindow]);

  /** All rows that are loaded, of which the last render may not know yet, and the first that may show. */
  const loadedRows = useCallback(() => {
    const thread = useStore.getState().open[threadId];
    const history = usePast.getState()[threadId]?.history;
    if (!thread) return { rows: [], lowest: 0 };
    const begins = history?.first ?? 0;
    const earlier = buildPast(history?.segments).segments;
    const own = buildRows(presentItems(thread.items, begins), atWork(thread.summary), dockRequests).segments;
    return { rows: earlier.concat(own), lowest: lacksOlder(thread, begins) && lacksOwnRef.current ? earlier.length : 0 };
  }, [threadId, dockRequests]);

  const revealOlder = useCallback(async () => {
    const current = useStore.getState().open[threadId];
    const scroller = scrollerRef.current;
    if (!current || !scroller || loadingOlderRef.current) return;
    const row = firstRowRef.current;
    const own = lacksOwnRef.current;
    const shown = own ? loadedRows().lowest : 0;
    if (row > shown) {
      showOlderRows(scroller, segmentsRef.current, Math.max(shown, row - PAGE_ROWS));
      return;
    }
    if (own && (!current.hasMore || current.loadingOlder)) return;
    const start = effectiveStartRef.current;
    const before = current.items.length;
    loadingOlderRef.current = true;
    const fetched = own ? await actions.loadOlder(threadId) : (await loadEarlier(threadId)) ? "loaded" : "failed";
    loadingOlderRef.current = false;
    const currentScroller = scrollerRef.current;
    const after = useStore.getState().open[threadId];
    if (!mountedRef.current || !currentScroller || !after || fetched === "skipped") return;
    if (fetched === "failed" || (own && after.items.length <= before)) {
      setStalled(true);
      if (own) return;
    }
    const { rows, lowest } = loadedRows();
    const index = rowAtOrdinal(rows, start);
    if (index <= lowest || index === rows.length) return;
    showOlderRows(currentScroller, rows, Math.max(lowest, index - PAGE_ROWS));
  }, [threadId, loadedRows, showOlderRows]);

  /** A folded tool group can keep the viewport near the top after a page arrives.
   * Require fresh upward input before loading another batch. */
  const continueUpward = useCallback(() => {
    const scroller = scrollerRef.current;
    if (!scroller?.clientHeight || !pageVisible() || !restoredRef.current || prependAnchorRef.current || loadingOlderRef.current || stalledRef.current) return;
    const fills = fillsRef.current && scroller.scrollHeight <= scroller.clientHeight + 1;
    if (performance.now() > olderIntentUntilRef.current && !fills) return;
    if (followRef.current === "following" && scroller.scrollHeight > scroller.clientHeight + 1) return;
    if (scroller.scrollTop > Math.max(AUTO_LOAD_PX, scroller.clientHeight)) return;
    olderIntentUntilRef.current = 0;
    void revealOlder();
  }, [revealOlder]);
  const continueUpwardRef = useRef(continueUpward);
  continueUpwardRef.current = continueUpward;

  const loaded = !!thread;
  // A failure stops the loading. It is over once the segments could be read again.
  useEffect(() => { if (!pastError) setStalled(false); }, [pastError]);

  // A new snapshot holds only the latest page. Whoever reads above it must find nothing missing on the way back.
  const [gapError, setGapError] = useState<string | null>(null);
  const [gapTry, setGapTry] = useState(0);
  const firstOwnOrdinal = thread?.items[0]?.ordinal;
  useEffect(() => {
    if (!unread || !inPast) return;
    let left = false;
    setGapError(null);
    actions.loadThrough(threadId, begins).catch((error: unknown) => { if (!left) setGapError(errorMessage(error)); });
    return () => { left = true; };
  }, [threadId, unread, inPast, begins, firstOwnOrdinal, gapTry]);
  const gapLoading = !!thread?.loadingOlder;
  const gap = useMemo<Gap | null>(
    () => (unread && inPast ? { loading: gapLoading, error: gapError, retry: () => setGapTry((n) => n + 1) } : null),
    [unread, inPast, gapLoading, gapError],
  );

  const findOpen = useStore((s) => isPrimary && s.find?.threadId === threadId);
  const findQuery = useStore((s) => (isPrimary && s.find?.threadId === threadId ? s.find.query : ""));
  const findQueryRef = useRef(findQuery);
  findQueryRef.current = findQuery;
  const [findTarget, setFindTarget] = useState<(FindOccurrence & { nonce: number }) | null>(null);
  const [railTarget, setRailTarget] = useState<{ itemId: string; nonce: number } | null>(null);
  const findActive = findOpen ? findTarget : null;
  const revealSeqRef = useRef(0);
  const appliedRevealRef = useRef(0);
  const [content, setContent] = useState<HTMLDivElement | null>(null);
  const attachContent = useCallback((element: HTMLDivElement | null) => {
    contentRef.current = element;
    setContent(element);
  }, []);
  useFindHighlights(findOpen ? content : null, findQuery, findActive);
  const revealContext = useMemo(() => (findActive ? { itemId: findActive.itemId, nonce: findActive.nonce } : railTarget), [findActive, railTarget]);
  const revealNonceRef = useRef<number | undefined>(undefined);
  revealNonceRef.current = revealContext?.nonce;

  useEffect(() => {
    if (findOpen) return;
    revealSeqRef.current += 1;
    setFindTarget(null);
  }, [findOpen]);

  const readingOrdinal = useCallback(() => {
    const scroller = scrollerRef.current;
    const anchor = scroller ? captureVisibleAnchor(scroller, contentRef.current) : null;
    return (anchor && itemAt(threadId, anchor.itemId)?.ordinal) ?? Number.MAX_SAFE_INTEGER;
  }, [threadId]);

  /** Moves the reader to a find match: loads history back to it, stops following, widens the
   * window to its row, and lets folds that hide it open before scrolling it to the middle. */
  const revealFind = useCallback(
    function reveal(occurrence: FindOccurrence | null) {
      setRailTarget(null);
      const seq = ++revealSeqRef.current;
      if (!occurrence) {
        setFindTarget(null);
        return;
      }
      void (async () => {
        let target = occurrence;
        try {
          const begins = usePast.getState()[threadId]?.history?.first ?? 0;
          await actions.loadThrough(threadId, Math.max(begins, occurrence.ordinal));
          if (occurrence.ordinal < begins) {
            const item = await findPast(threadId, occurrence.itemId, occurrence.ordinal);
            if (!item) return;
            target = { ...occurrence, itemId: item.id, ordinal: item.ordinal };
          }
        } catch (error) {
          if (seq !== revealSeqRef.current || !mountedRef.current) return;
          toast.error(t("past.failed", { error: errorMessage(error) }), {
            label: t("common.retry"),
            onClick: () => {
              if (mountedRef.current && seq === revealSeqRef.current) reveal(occurrence);
            },
          });
          return;
        }
        const scroller = scrollerRef.current;
        const current = useStore.getState().open[threadId];
        if (seq !== revealSeqRef.current || !mountedRef.current || !scroller || !current) return;
        const all = loadedRows().rows;
        const row = rowContaining(all, target.itemId, target.ordinal);
        if (row < 0) return;
        restoredRef.current = true;
        if (followRef.current === "following") commitRelease(scroller);
        const rowStart = first(all[row]!).ordinal;
        if (rowStart < effectiveStartRef.current) setStartOrdinal(rowStart);
        revealWindow(rowKey(all[row]!));
        setFindTarget({ ...target, nonce: seq });
      })();
    },
    [threadId, loadedRows, commitRelease, revealWindow, t],
  );

  const revealMarker = (marker: TimelineMarker) => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const row = rowContaining(segments, marker.id, marker.ordinal);
    if (row < 0) {
      const docked = document.querySelector<HTMLElement>(`[data-docked-request][data-item-id="${CSS.escape(marker.id)}"]`);
      docked?.scrollIntoView({ block: "nearest" });
      docked?.focus({ preventScroll: true });
      return;
    }
    restoredRef.current = true;
    if (followRef.current === "following") commitRelease(scroller);
    const start = first(segments[row]!).ordinal;
    if (start < effectiveStartRef.current) setStartOrdinal(start);
    revealWindow(rowKey(segments[row]!));
    setFindTarget(null);
    setRailTarget({ itemId: marker.id, nonce: ++revealSeqRef.current });
  };

  useLayoutEffect(() => {
    if (!railTarget) return;
    const frame = requestAnimationFrame(() => {
      if (railTarget.nonce !== revealSeqRef.current) return;
      appliedRevealRef.current = railTarget.nonce;
      const scroller = scrollerRef.current;
      if (!scroller) return;
      const element = contentRef.current?.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(railTarget.itemId)}"]`)
        ?? renderedRow(scroller, railTarget.itemId);
      if (!element) return;
      changeFollowMode("released");
      const offset = element.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
      writeScrollTop(scroller, scroller.scrollTop + offset - 16);
      syncAtBottom(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop < BOTTOM_SLACK);
      persistMemory(scroller, false);
    });
    return () => cancelAnimationFrame(frame);
  }, [railTarget, changeFollowMode, persistMemory, renderedRow, syncAtBottom, writeScrollTop]);

  useLayoutEffect(() => {
    if (!findActive) return;
    const frame = requestAnimationFrame(() => {
      if (findActive.nonce !== revealSeqRef.current) return;
      appliedRevealRef.current = findActive.nonce;
      const scroller = scrollerRef.current;
      const element = contentRef.current?.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(findActive.itemId)}"]`);
      if (!scroller || !element) return;
      const ranges = collectFindRanges(element, findQueryRef.current).filter((entry) => entry.itemId === findActive.itemId);
      const match = ranges[Math.min(findActive.occurrence, ranges.length - 1)];
      const rect = (match?.range ?? element).getBoundingClientRect();
      const box = scroller.getBoundingClientRect();
      const offset = rect.top - box.top - (scroller.clientHeight - Math.min(rect.height, scroller.clientHeight)) / 2;
      changeFollowMode("released");
      writeScrollTop(scroller, scroller.scrollTop + offset);
      const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
      syncAtBottom(maxTop - scroller.scrollTop < BOTTOM_SLACK);
      persistMemory(scroller, false);
    });
    return () => cancelAnimationFrame(frame);
  }, [findActive, changeFollowMode, persistMemory, syncAtBottom, writeScrollTop]);

  const threadStatus = thread?.summary.status;
  useEffect(() => {
    if (threadStatus && threadStatus !== "running" && threadStatus !== "awaiting_input") {
      activeRunStarts.delete(threadId);
    }
  }, [threadId, threadStatus]);

  const scrollSignal = thread?.scrollSignal ?? 0;
  const snapshotSeq = thread?.snapshotSeq;
  const firstLoadedOrdinal = items[0]?.ordinal;
  const prevScrollSignalRef = useRef<number | null>(null);
  const prevSnapshotSeqRef = useRef<number | undefined>(undefined);
  const prevFirstLoadedRef = useRef<number | undefined>(undefined);

  useLayoutEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller?.clientHeight || !pageVisible()) return;

    if (!loaded) {
      if (followRef.current === "following") writeScrollTop(scroller, scroller.scrollHeight);
      return;
    }

    const previousSnapshot = prevSnapshotSeqRef.current;
    const previousFirstLoaded = prevFirstLoadedRef.current;
    prevSnapshotSeqRef.current = snapshotSeq;
    prevFirstLoadedRef.current = firstLoadedOrdinal;
    if (prevScrollSignalRef.current === null) {
      prevScrollSignalRef.current = scrollSignal;
    } else if (scrollSignal !== prevScrollSignalRef.current) {
      prevScrollSignalRef.current = scrollSignal;
      restoredRef.current = true;
      prependAnchorRef.current = null;
      enterFollow(true);
      return;
    }

    const snapshotReplaced = previousSnapshot !== undefined && previousSnapshot !== snapshotSeq;
    const olderRowsDropped = previousFirstLoaded !== undefined && firstLoadedOrdinal !== undefined &&
      previousFirstLoaded < firstLoadedOrdinal;
    if ((snapshotReplaced || olderRowsDropped) &&
        restoredRef.current && followRef.current === "released" && lastAnchorRef.current) {
      // A refreshed snapshot may only contain the latest page. Recover the reading
      // position just as when a detached thread is opened again.
      restoreAnchorRef.current = lastAnchorRef.current;
      restoredRef.current = false;
      backfillPagesRef.current = 0;
      prependAnchorRef.current = null;
      setRestoreTick((tick) => tick + 1);
      return;
    }

    if (!restoredRef.current) {
      if (followRef.current === "following") {
        restoredRef.current = true;
        enterFollow(true);
        return;
      }

      const anchor = restoreAnchorRef.current;
      if (anchor) {
        const anchorId = anchor.itemId;
        const row = renderedRow(scroller, anchorId);
        if (row) {
          // Preserve the restored window after the initial anchor stops controlling it.
          const rowId = row.dataset.rowId;
          if (rowId) revealWindow(rowId);
          restoredRef.current = true;
          const delta = scrollAnchorDelta(scroller, row, anchor.offset);
          writeScrollTop(scroller, scroller.scrollTop + delta);
          const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
          syncAtBottom(maxTop - scroller.scrollTop < BOTTOM_SLACK);
          persistMemory(scroller, false);
          return;
        }
        const inItems = itemAt(threadId, anchorId);
        if (inItems) {
          if (inItems.ordinal < effectiveStart) setStartOrdinal(inItems.ordinal);
          const index = rowContaining(segments, anchorId, inItems.ordinal);
          if (index >= 0) {
            revealWindow(rowKey(segments[index]!));
            return;
          }
        }
        // An earlier segment that is no longer loaded is not among the pages of this thread.
        if (!inItems && thread.hasMore && !anchorId.startsWith("past:") &&
            (backfillingRef.current || backfillPagesRef.current < MAX_ANCHOR_BACKFILL_PAGES)) {
          // Keep the loaded tail in view while the saved message is still outside the snapshot.
          writeScrollTop(scroller, Infinity);
          if (backfillingRef.current) return;
          backfillingRef.current = true;
          backfillPagesRef.current += 1;
          const beforeCount = items.length;
          void actions.loadOlder(threadId).finally(() => {
            backfillingRef.current = false;
            if (!mountedRef.current || restoredRef.current || followRef.current === "following") return;
            const afterItems = useStore.getState().open[threadId]?.items ?? [];
            if (afterItems.length <= beforeCount) {
              backfillPagesRef.current = MAX_ANCHOR_BACKFILL_PAGES;
            } else {
              const earliest = afterItems[0]?.ordinal ?? null;
              if (earliest !== null) setStartOrdinal(earliest);
            }
            setRestoreTick((n) => n + 1);
          });
          return;
        }
      }

      enterFollow(true);
      return;
    }

    const prependAnchor = prependAnchorRef.current;
    if (prependAnchor) {
      prependAnchorRef.current = null;
      const row = renderedRow(scroller, prependAnchor.itemId);
      if (row) {
        const delta = prependAnchor.bottom === undefined ? scrollAnchorDelta(scroller, row, prependAnchor.offset)
          : row.getBoundingClientRect().bottom - scroller.getBoundingClientRect().top - prependAnchor.bottom;
        writeScrollTop(scroller, scroller.scrollTop + delta);
        if (followRef.current === "released") persistMemory(scroller, false);
      }
      return;
    }

    if (followRef.current === "released") {
      if (revealContext?.nonce === revealSeqRef.current && appliedRevealRef.current !== revealContext.nonce) return;
      /** Rows above the reader can shrink, as when a finished turn folds its narration. */
      const anchor = lastAnchorRef.current;
      const row = anchor ? renderedRow(scroller, anchor.itemId) : null;
      if (anchor && row) {
        const delta = scrollAnchorDelta(scroller, row, anchor.offset);
        if (Math.abs(delta) > 0.5) writeScrollTop(scroller, scroller.scrollTop + delta);
      } else {
        reconcileViewport();
      }
      return;
    }

    if (!pointerScrollRef.current) {
      pinToBottom();
    }
  }, [
    loaded,
    effectiveStart,
    items,
    segments,
    scrollSignal,
    snapshotSeq,
    firstLoadedOrdinal,
    restoreTick,
    windowStart,
    windowEnd,
    rowWindow.measurements,
    thread?.hasMore,
    threadId,
    enterFollow,
    persistMemory,
    pinToBottom,
    reconcileViewport,
    revealContext,
    renderedRow,
    revealWindow,
    syncAtBottom,
    writeScrollTop,
  ]);

  useLayoutEffect(() => {
    return () => {
      if (!restoredRef.current) return;
      const following = followRef.current === "following";
      const scroller = scrollerRef.current;
      const anchor = !following && scroller?.clientHeight && pageVisible()
        ? captureVisibleAnchor(scroller, contentRef.current, lastAnchorRef.current?.row) ?? lastAnchorRef.current
        : lastAnchorRef.current;
      scrollMemory.set(threadId, {
        following,
        anchorItemId: following ? null : (anchor?.itemId ?? null),
        anchorOffset: following ? 0 : (anchor?.offset ?? 0),
        start: following ? null : startOrdinalRef.current,
      });
    };
  }, [threadId]);

  useEffect(() => {
    const content = contentRef.current;
    const scroller = scrollerRef.current;
    if (!content || !scroller) return;
    let frame = 0;
    const onViewportChange = () => {
      if (frame || !pageVisible()) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (!scroller.isConnected || !scroller.clientHeight || !pageVisible() || prependAnchorRef.current) return;
        if (!restoredRef.current) {
          setRestoreTick((tick) => tick + 1);
          return;
        }
        if (followRef.current === "following") {
          if (!pointerScrollRef.current) pinToBottom();
        } else {
          if (revealNonceRef.current === revealSeqRef.current && appliedRevealRef.current !== revealNonceRef.current) return;
          reconcileViewportRef.current();
          const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
          const top = scroller.scrollTop;
          lastScrollRef.current = { top, maxTop };
          syncAtBottom(maxTop - top < BOTTOM_SLACK);
          persistMemory(scroller, false);
        }
        continueUpwardRef.current();
      });
    };
    const observer = new ResizeObserver(onViewportChange);
    observer.observe(content);
    observer.observe(scroller);
    document.addEventListener("visibilitychange", onViewportChange);
    window.addEventListener("arco:window-visibility", onViewportChange);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      document.removeEventListener("visibilitychange", onViewportChange);
      window.removeEventListener("arco:window-visibility", onViewportChange);
    };
  }, [persistMemory, pinToBottom, syncAtBottom]);

  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    let touch: { x: number; y: number; target: EventTarget | null } | null = null;

    const finishPointerInteraction = () => {
      const wasPointerScroll = pointerScrollRef.current;
      const didDragDown = draggedDownRef.current;
      pointerScrollRef.current = false;
      draggedDownRef.current = false;
      draggingInsideRef.current = false;
      if (!wasPointerScroll || !scroller.isConnected) return;
      if (followRef.current === "following") {
        pinToBottom();
      } else if (didDragDown) {
        const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        if (maxTop - scroller.scrollTop < BOTTOM_SLACK) enterFollow(false);
      }
    };

    const onUpwardInput = () => {
      const deadline = performance.now() + USER_INTENT_MS;
      userUpUntilRef.current = deadline;
      olderIntentUntilRef.current = deadline;
      if (hasScrollableHistory(scroller)) stopRestoring(scroller);
      continueUpward();
    };

    const onWheel = (event: WheelEvent) => {
      if (event.ctrlKey) return;
      markInteractedScroller(scroller);
      if (event.deltaY < 0 && isTimelineScrollTarget(event.target, scroller, event.deltaY, event)) {
        onUpwardInput();
      } else if (event.deltaY > 0 && followRef.current === "released") {
        if (isTimelineScrollTarget(event.target, scroller, event.deltaY, event)) {
          userDownUntilRef.current = performance.now() + USER_INTENT_MS;
          const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
          if (maxTop - scroller.scrollTop <= 2) enterFollow(false);
        }
      }
    };

    const onTouchStart = (event: TouchEvent) => {
      markInteractedScroller(scroller);
      if (event.touches.length !== 1) {
        touch = null;
        return;
      }
      const point = event.touches[0]!;
      touch = { x: point.clientX, y: point.clientY, target: event.target };
    };

    const onTouchMove = (event: TouchEvent) => {
      if (!touch || event.touches.length !== 1) return;
      const point = event.touches[0]!;
      const dy = point.clientY - touch.y;
      const dx = point.clientX - touch.x;
      if (Math.abs(dy) < TOUCH_DRAG_PX) return;
      if (Math.abs(dy) <= Math.abs(dx) * 1.2) return;
      if (dy > 0 && isTimelineScrollTarget(touch.target, scroller, -1)) {
        onUpwardInput();
      } else if (dy < 0 && followRef.current === "released" && isTimelineScrollTarget(touch.target, scroller, 1)) {
        userDownUntilRef.current = performance.now() + USER_INTENT_MS;
        const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        if (maxTop - scroller.scrollTop <= 2) enterFollow(false);
      }
      touch.x = point.clientX;
      touch.y = point.clientY;
    };

    const onTouchEnd = () => {
      touch = null;
    };

    const onPointerDown = (event: PointerEvent) => {
      markInteractedScroller(scroller);
      if (event.button === 1) {
        const interactive = event.target instanceof Element && event.target.closest("a, button");
        if (!interactive && hasScrollableHistory(scroller)) {
          middleAutoscrollRef.current = true;
          stopRestoring(scroller);
        }
        return;
      }
      middleAutoscrollRef.current = false;
      if (isScrollbarHit(scroller, event.clientX, event.target)) {
        pointerScrollRef.current = true;
        draggedDownRef.current = false;
        if (event.button === 0) stopRestoring(scroller);
      } else if (event.button === 0) {
        draggingInsideRef.current = true;
      }
    };

    const onFocusIn = () => {
      markInteractedScroller(scroller);
    };

    const onWindowPointerDown = (event: PointerEvent) => {
      if (!(event.target instanceof Node) || !scroller.contains(event.target)) {
        middleAutoscrollRef.current = false;
      }
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") middleAutoscrollRef.current = false;
      if (event.key === "Tab" && event.target instanceof Node && scroller.contains(event.target)) {
        userUpUntilRef.current = performance.now() + USER_INTENT_MS;
        stopRestoring(scroller);
        return;
      }
      const direction = timelineScrollKeyDirection(event, scroller, isPrimary);
      if (direction === "up") {
        onUpwardInput();
      } else if (direction === "down" && followRef.current === "released") {
        userDownUntilRef.current = performance.now() + USER_INTENT_MS;
        const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        if (maxTop - scroller.scrollTop <= 2) enterFollow(false);
      }
    };

    scroller.addEventListener("wheel", onWheel, { passive: true, capture: true });
    scroller.addEventListener("touchstart", onTouchStart, { passive: true });
    scroller.addEventListener("touchmove", onTouchMove, { passive: true, capture: true });
    scroller.addEventListener("touchend", onTouchEnd, { passive: true });
    scroller.addEventListener("touchcancel", onTouchEnd, { passive: true });
    scroller.addEventListener("pointerdown", onPointerDown, { passive: true, capture: true });
    scroller.addEventListener("focusin", onFocusIn, { passive: true });
    window.addEventListener("pointerdown", onWindowPointerDown, { passive: true });
    window.addEventListener("pointerup", finishPointerInteraction, { passive: true });
    window.addEventListener("pointercancel", finishPointerInteraction, { passive: true });
    window.addEventListener("blur", finishPointerInteraction);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      pointerScrollRef.current = false;
      draggedDownRef.current = false;
      draggingInsideRef.current = false;
      middleAutoscrollRef.current = false;
      clearInteractedScroller(scroller);
      scroller.removeEventListener("wheel", onWheel, true);
      scroller.removeEventListener("touchstart", onTouchStart);
      scroller.removeEventListener("touchmove", onTouchMove, true);
      scroller.removeEventListener("touchend", onTouchEnd);
      scroller.removeEventListener("touchcancel", onTouchEnd);
      scroller.removeEventListener("pointerdown", onPointerDown, true);
      scroller.removeEventListener("focusin", onFocusIn);
      window.removeEventListener("pointerdown", onWindowPointerDown);
      window.removeEventListener("pointerup", finishPointerInteraction);
      window.removeEventListener("pointercancel", finishPointerInteraction);
      window.removeEventListener("blur", finishPointerInteraction);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [continueUpward, enterFollow, isPrimary, pinToBottom, stopRestoring]);

  useEffect(() => {
    if (!canLoadMore || stalled) return;
    const frame = requestAnimationFrame(continueUpward);
    return () => cancelAnimationFrame(frame);
  }, [canLoadMore, stalled, continueUpward, loaded, firstRow, segments.length, restoreTick, loadingOlder]);

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      {findOpen ? (
        <div className="pointer-events-none absolute inset-x-0 top-2 z-20 flex justify-end px-(--workspace-gutter)">
          <ThreadFindBar threadId={threadId} ready={loaded} readingOrdinal={readingOrdinal} onReveal={revealFind} />
        </div>
      ) : null}
      <div
        ref={scrollerRef}
        data-timeline
        tabIndex={-1}
        onScroll={(event) => {
          const el = event.currentTarget;
          const maxTop = Math.max(0, el.scrollHeight - el.clientHeight);
          const top = el.scrollTop;
          rowWindow.update(el, top);
          const distanceFromBottom = maxTop - top;
          const nearBottom = distanceFromBottom < BOTTOM_SLACK;
          const prev = lastScrollRef.current;
          const delta = top - prev.top;
          lastScrollRef.current = { top, maxTop };

          if (delta < 0 && maxTop >= prev.maxTop) {
            upwardAccumRef.current += -delta;
            downwardAccumRef.current = 0;
          } else if (delta > 0 && maxTop >= prev.maxTop) {
            downwardAccumRef.current += delta;
            upwardAccumRef.current = 0;
            if (pointerScrollRef.current) draggedDownRef.current = true;
          } else {
            upwardAccumRef.current = 0;
            downwardAccumRef.current = 0;
          }

          if (!restoredRef.current) {
            const userUp = performance.now() <= userUpUntilRef.current ||
              pointerScrollRef.current || middleAutoscrollRef.current || draggingInsideRef.current;
            if (showingLatestWhileRestoring && userUp && delta < 0 && maxTop >= prev.maxTop) {
              stopRestoring(el);
            }
            return;
          }

          const now = performance.now();
          if (delta < 0 && (pointerScrollRef.current || middleAutoscrollRef.current || draggingInsideRef.current)) {
            olderIntentUntilRef.current = now + USER_INTENT_MS;
          }
          if (followRef.current === "following") {
            if (!prependAnchorRef.current && upwardAccumRef.current >= 1 && maxTop >= prev.maxTop) {
              const userUp =
                now <= userUpUntilRef.current ||
                pointerScrollRef.current ||
                middleAutoscrollRef.current ||
                draggingInsideRef.current;
              upwardAccumRef.current = 0;
              if (userUp) {
                commitRelease(el);
                continueUpward();
              } else {
                pinToBottom();
              }
            }
            return;
          }

          const movedDownNow = delta > 0 && maxTop >= prev.maxTop && downwardAccumRef.current >= 1;
          const explicitDownAtEnd = now <= userDownUntilRef.current && distanceFromBottom <= 2;
          if (nearBottom && !pointerScrollRef.current && (movedDownNow || explicitDownAtEnd)) {
            enterFollow(false);
            return;
          }
          syncAtBottom(nearBottom);
          persistMemory(el, false);
          if (delta < 0) continueUpward();
        }}
        className={cn(
          "min-h-0 flex-1 overflow-y-auto overscroll-contain outline-none [overflow-anchor:none] [scrollbar-gutter:stable]",
          isPrimary && "thread-scrollbar",
        )}
      >
        <div ref={attachContent} className="mx-auto w-full max-w-[calc(var(--chat-content-max-width)_+_2_*_var(--workspace-gutter))] ps-(--workspace-gutter) pe-[var(--thread-rail-width,var(--workspace-gutter))] pt-4 pb-8">
          {canLoadMore ? (
            <div data-older className="mb-4 flex items-center justify-center gap-2 text-xs text-muted-foreground">
              {pastError && !lacksOwn ? <span role="alert" title={pastError} className="min-w-0 truncate">{t("past.failed", { error: pastError })}</span> : null}
              <Button
                size="xs"
                variant={pastError && !lacksOwn ? "outline" : "ghost-muted"}
                className="shrink-0"
                onClick={() => {
                  setStalled(false);
                  void revealOlder();
                }}
                disabled={loadingOlder}
              >
                {loadingOlder ? <Spinner className="size-3" /> : null}
                {loadingOlder ? t("thread.loadingOlder") : stalled || (pastError && !lacksOwn) ? t("common.retry") : t("thread.loadOlder")}
              </Button>
            </div>
          ) : null}
          {!thread ? (
            <div className="flex justify-center py-16">
              <Spinner className="text-muted-foreground" />
            </div>
          ) : windowEnd <= windowStart ? (
            turnRunning(thread.summary.status, thread.pendingRequests) ? (
              <WorkingRow key={`${threadId}:empty`} threadId={threadId} turnKey="empty" seedTs={null} />
            ) : (
              <div className="mx-auto max-w-md py-16 text-center text-sm text-muted-foreground">
                {isCatalogStub(thread.summary) ? (
                  <>
                    <p>{thread.summary.origin === "Codex desktop catalog (remote)" ? t("thread.emptyCatalogRemote") : t("thread.emptyCatalogCloud")}</p>
                    {thread.summary.preview ? (
                      <p className="mt-2 break-all font-mono text-xs text-muted-foreground/80">{thread.summary.preview}</p>
                    ) : null}
                  </>
                ) : (
                  t("thread.empty")
                )}
              </div>
            )
          ) : (
            <Fragment>
              <div ref={rowWindow.origin} aria-hidden />
              {rowWindow.top > 0 ? <div aria-hidden style={{ height: rowWindow.top }} /> : null}
              <FindRevealContext value={revealContext}>
                {earlier.parts.map((part, index) => {
                  const from = Math.max(windowStart - part.at, 0);
                  const to = Math.min(windowEnd - part.at, part.rows.length);
                  return from < to ? (
                    <PastSegmentRows key={part.segment.seq} part={part} from={from} to={to} threadId={threadId}
                      previous={part.at + from > firstRow ? segments[part.at + from - 1] : undefined}
                      next={earlier.parts[index + 1]?.segment} gap={index + 1 === earlier.parts.length ? gap : null} />
                  ) : null;
                })}
                <FollowingTimeline value={followMode === "following"}>
                  <TimelineRows rows={rows} previous={pastCount + ownStart > firstRow ? segments[pastCount + ownStart - 1] : undefined}
                    bottom={rowWindow.bottom} model={model} items={items} threadId={threadId} />
                </FollowingTimeline>
              </FindRevealContext>
            </Fragment>
          )}
          {footer}
        </div>
      </div>
      {isPrimary && !findOpen ? <TimelineRail markers={markers} onJump={revealMarker} /> : null}
      {isPrimary && thread?.summary.resumable ? <AgentSelectionActions key={threadId} threadId={threadId} viewport={scrollerRef} /> : null}
      {loaded && !atBottom ? (
        <div className="pointer-events-none absolute inset-x-0 bottom-3 z-10 flex justify-center">
          <Button
            size="xs"
            variant="outline"
            className="pointer-events-auto rounded-full shadow-md"
            onClick={() => {
              revealSeqRef.current += 1;
              setFindTarget(null);
              setRailTarget(null);
              enterFollow(true);
            }}
          >
            <ArrowDownIcon />
            {t("thread.jumpLatest")}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
