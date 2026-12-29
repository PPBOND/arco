import {
  BotIcon,
  CheckIcon,
  CircleAlertIcon,
  CircleCheckIcon,
  CircleDashedIcon,
  CircleDotIcon,
  CopyIcon,
  CodeIcon,
  ExternalLinkIcon,
  EyeIcon,
  FileIcon,
  FilePenIcon,
  FileTextIcon,
  FolderInputIcon,
  GitForkIcon,
  GlobeIcon,
  HandIcon,
  InfoIcon,
  LightbulbIcon,
  ListTodoIcon,
  MessageSquareTextIcon,
  PencilIcon,
  PlugIcon,
  SearchIcon,
  TerminalIcon,
  Trash2Icon,
  TriangleAlertIcon,
  Undo2Icon,
  WrenchIcon,
  XIcon,
} from "~/components/icons";
import { memo, use, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { client } from "~/api/client";
import type { ItemOf, Question, ToolKind } from "~/api/types";
import { htmlLangTag, type Translate, useLang, useT } from "~/i18n";
import { CHILD_TOOL_TITLES } from "~/lib/childSessions";
import { clockTime, formatDuration, formatTokens } from "~/lib/format";
import { splitHandoff } from "~/lib/handoff";
import { stoppable } from "~/lib/turnRunning";
import { cn, copyText } from "~/lib/utils";
import { streamText } from "~/state/liveText";
import { storedItem } from "~/state/pastHistory";
import { actions, useStore } from "~/state/store";
import { AgentIcon } from "../AgentIcon";
import { Button } from "../ui/button";
import { Tip } from "../ui/overlay";
import { Kbd, Spinner, StopMark } from "../ui/primitives";
import { ImageStep, isImageStep } from "./ImageStep";
import { ZoomableImage } from "../ui/ZoomableImage";
import { carriedKey } from "./inlineImages";
import { CalledText } from "./CalledText";
import { ChildResultIcon } from "./ChildOutcome";
import { childActivity, childDuration, childReport, childResult, childTaskDescription, childTaskTitle, exitCodeOf, isChildWait, isStart } from "./childActivity";
import { Markdown, StreamingMarkdown } from "./Markdown";
import { ParentName } from "./MessageSource";
import { QuotedHistory } from "./Takeover";
import { useUnobservedBefore } from "./threadContext";
import { useFindReveal } from "./threadFind";
import { DiffBlock, JsonBlock, TerminalBlock, TextBlock, diffStats } from "./ToolDetails";
import { doneWords, nowWords } from "./stepWords";
import { StepsContext, useStepReveal, WorkLogDetails, WorkLogRow } from "./WorkLog";

const toolIcons: Record<ToolKind, typeof WrenchIcon> = {
  read: FileTextIcon,
  edit: FilePenIcon,
  delete: Trash2Icon,
  move: FolderInputIcon,
  search: SearchIcon,
  execute: TerminalIcon,
  think: LightbulbIcon,
  fetch: GlobeIcon,
  agent: BotIcon,
  mcp: PlugIcon,
  other: WrenchIcon,
};

function Timestamp({ ts }: { ts: number | null }) {
  const lang = useLang();
  if (!ts) return null;
  return (
    <span className="hidden shrink-0 text-2xs tabular-nums text-muted-foreground/70 opacity-0 transition-opacity group-hover/timeline-row:opacity-100 sm:inline">
      {clockTime(ts, false, htmlLangTag(lang))}
    </span>
  );
}

const COLLAPSE_HEIGHT_PX = 176;

function CollapsibleUserText({ itemId, text }: { itemId: string; text: string }) {
  const t = useT();
  const innerRef = useRef<HTMLDivElement>(null);
  const [overflowing, setOverflowing] = useState<boolean | null>(null);
  const [expanded, setExpanded] = useState(false);
  useFindReveal((id) => id === itemId, () => setExpanded(true));

  useLayoutEffect(() => {
    const el = innerRef.current;
    if (!el) return;
    const measure = () => setOverflowing(el.scrollHeight > COLLAPSE_HEIGHT_PX + 12);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [text]);

  return (
    <>
      <div
        className={cn(
          overflowing === null && !expanded && "max-h-[188px] overflow-hidden",
          overflowing &&
            !expanded &&
            "max-h-44 overflow-hidden [mask-image:linear-gradient(to_bottom,black_calc(100%-1.75rem),transparent)]",
        )}
      >
        <div ref={innerRef} data-find-text className="chat-prose whitespace-pre-wrap break-words text-sm leading-relaxed">
          <CalledText text={text} />
        </div>
      </div>
      {overflowing ? (
        <Button
          size="xs"
          variant="ghost-muted"
          aria-expanded={expanded}
          className="mt-1 -ms-1.5 h-6 text-xs"
          onClick={() => setExpanded((v) => !v)}
        >
          {expanded ? t("item.showLess") : t("item.showFull")}
        </Button>
      ) : null}
    </>
  );
}

type Answer = { question: string; answer: string };

function questionReply(text: string): Answer[] | null {
  const start = "<send_user_message_question_reply>";
  const end = "</send_user_message_question_reply>";
  if (text.length < start.length + end.length || text.length > 256 * 1024) return null;
  const trimmed = text.trimStart();
  if (!trimmed.startsWith(start)) return null;
  const envelope = trimmed.trimEnd();
  if (!envelope.endsWith(end) || new TextEncoder().encode(text).length > 256 * 1024) return null;
  try {
    const rows: unknown = JSON.parse(envelope.slice(start.length, -end.length));
    if (!Array.isArray(rows) || !rows.length || rows.length > 64) return null;
    for (const row of rows) {
      if (!row || typeof row.question !== "string" || typeof row.answer !== "string" || !row.answer.trim()
        || typeof row.questionItemId !== "string" || Object.keys(row).length !== 3) return null;
      const id: unknown = JSON.parse(row.questionItemId);
      if (!Array.isArray(id) || id.length !== 3 || id[0] !== "request_user_input_async" || typeof id[1] !== "string"
        || !id[1] || !Number.isInteger(id[2]) || id[2] < 0 || id[2] > 0xffffffff) return null;
    }
    return rows;
  } catch {
    return null;
  }
}

export const UserMessage = memo(function UserMessage({
  item,
  onEdit,
  onRewindFiles,
}: {
  item: ItemOf<"user_message">;
  onEdit?: () => void;
  onRewindFiles?: () => void;
}) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  const handoff = useMemo(() => splitHandoff(item.content), [item.content]);
  const content = handoff?.content ?? item.content;
  const text = content.map((block) => (block.type === "text" ? block.text : "")).join("\n");
  const answers = useMemo(() => content.length === 1 ? questionReply(text) : null, [text, content.length]);
  const images = content.filter((block) => block.type === "image");
  const files = content.filter((block) => block.type === "file");
  const parentId = item.from?.type === "parent" ? item.from.threadId : null;
  return (
    <div className="group flex flex-col items-end gap-1">
      {parentId ? <ParentName threadId={parentId} /> : null}
      {handoff ? <QuotedHistory quotes={handoff.quotes} /> : null}
      {images.length > 0 ? (
        <div className="flex max-w-[80%] flex-wrap justify-end gap-1.5">
          {images.map((image, index) => {
            const src = image.data ? `data:${image.mimeType};base64,${image.data}` : image.uri;
            return src ? <ZoomableImage key={index} src={src} alt={t("item.image")} slide={carriedKey(item.id, index)} className="max-h-40 max-w-56 rounded-xl border object-contain" /> : null;
          })}
        </div>
      ) : null}
      {answers ? (
        <div className="chat-prose flex w-full min-w-0 items-start gap-3 rounded-xl bg-foreground/[0.045] px-4 py-3.5 dark:bg-foreground/[0.09] text-sm leading-[1.55]">
          <CircleCheckIcon className="mt-0.5 size-4 shrink-0 text-success" />
          <div className="min-w-0 flex-1">
            <div className="text-[0.93em] font-medium">{t("request.answered")}</div>
            {answers.map((entry, index) => (
              <div key={index} data-find-text className="mt-2 whitespace-pre-wrap [overflow-wrap:anywhere]">
                {entry.question && <div className="mb-0.5 text-[0.93em] text-muted-foreground">{entry.question}</div>}
                <div>{entry.answer}</div>
              </div>
            ))}
          </div>
        </div>
      ) : text ? (
        <div className={cn("min-w-0 max-w-[80%] rounded-[18px] rounded-br-md px-4 py-2.5", parentId ? "border border-input" : "bg-message text-message-foreground")}>
          <CollapsibleUserText itemId={item.id} text={text} />
          {files.length > 0 ? (
            <div className="mt-2 flex flex-wrap gap-1.5">
              {files.map((file, index) =>
                file.type === "file" ? (
                  <span key={index} className="inline-flex max-w-full items-center gap-1 rounded-md bg-background/60 px-1.5 py-0.5 font-mono text-xs text-muted-foreground">
                    <FileIcon className="size-3 shrink-0" />
                    <span className="truncate">{file.path}</span>
                  </span>
                ) : null,
              )}
            </div>
          ) : null}
        </div>
      ) : null}
      <div className="flex items-center gap-1.5 pe-1 text-xs tabular-nums text-muted-foreground opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100 pointer-coarse:opacity-100">
        <span>{clockTime(item.ts)}</span>
        <Button
          size="icon-xs"
          variant="ghost-muted"
          className="size-5"
          aria-label={t("common.copy")}
          onClick={() => {
            const visible = answers ? answers.flatMap(({ question, answer }) => [question, answer]).filter(Boolean).join("\n") : text;
            void copyText(visible).then(() => {
              setCopied(true);
              setTimeout(() => setCopied(false), 1200);
            });
          }}
        >
          {copied ? <CheckIcon className="size-3" /> : <CopyIcon className="size-3" />}
        </Button>
        {onRewindFiles ? (
          <Tip label={t("history.rewindFiles")}>
            <Button size="icon-xs" variant="ghost-muted" className="size-5" aria-label={t("history.rewindFiles")} onClick={onRewindFiles}>
              <Undo2Icon className="size-3" />
            </Button>
          </Tip>
        ) : null}
        {onEdit ? (
          <Tip label={t("history.rollback")}>
            <Button size="icon-xs" variant="ghost-muted" className="size-5" aria-label={t("history.rollback")} onClick={onEdit}>
              <PencilIcon className="size-3" />
            </Button>
          </Tip>
        ) : null}
      </div>
    </div>
  );
});

export const AgentMessage = memo(function AgentMessage({ item, source }: { item: ItemOf<"agent_message">; source: object }) {
  return (
    <div data-find-text data-agent-passage className="chat-answer min-w-0 px-0.5 text-sm leading-relaxed">
      {item.text ? (item.streaming
        ? <StreamingMarkdown text={item.text} source={source} append={streamText(item)} className="streaming" />
        : <Markdown text={item.text} previewImages />) : null}
      {item.streaming && !item.text ? <span className="inline-block h-3.5 w-1.5 animate-pulse rounded-[1px] bg-foreground/55" /> : null}
    </div>
  );
});

/** While thinking streams, the newest heading (or sentence) shows progress; afterwards the start. */
export function reasoningPreview(text: string, streaming: boolean) {
  const flat = (value: string) => value.replace(/\*\*/g, "").replace(/\s+/g, " ").trim();
  if (!streaming) return flat(text);
  const heading = [...text.matchAll(/^[ \t]*\*\*(.+?)\*\*[ \t]*$/gm)].at(-1)?.[1];
  if (heading) return flat(heading);
  const paragraph = text.split(/\n\s*\n/).map(flat).filter(Boolean).at(-1) ?? "";
  let start = 0;
  let previous = 0;
  for (let index = 0; index < paragraph.length - 1; index += 1) {
    const char = paragraph[index]!;
    if ("。！？".includes(char) || (".!?".includes(char) && paragraph[index + 1] === " ")) {
      previous = start;
      start = index + 1;
    }
  }
  const last = paragraph.slice(start).trim();
  return start > 0 && last.length < 12 ? paragraph.slice(previous).trim() : last;
}

export const Reasoning = memo(function Reasoning({ item, source }: { item: ItemOf<"reasoning">; source: object }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const detailsRef = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  useStepReveal((id) => id === item.id, () => setOpen(true));
  const append = item.streaming ? streamText(item) : undefined;
  const preview = reasoningPreview(item.streaming ? append?.tail ?? item.text.slice(-4096) : item.text, item.streaming);
  useLayoutEffect(() => {
    const details = detailsRef.current;
    if (details && item.streaming && following.current) details.scrollTop = details.scrollHeight;
  }, [item.text, item.streaming, open]);
  return (
    <WorkLogRow
      icon={<LightbulbIcon className="size-4" />}
      expanded={open && !!preview}
      onToggle={
        preview
          ? () => {
              following.current = true;
              setOpen(!open);
            }
          : undefined
      }
      label={
        <span className="flex min-w-0 items-baseline gap-1.5">
          <span className="shrink-0">
            {item.streaming ? t("item.thinking") : t("item.thought")}
          </span>
          {!open && preview ? <span className="min-w-0 truncate text-muted-foreground">{preview}</span> : null}
        </span>
      }
      trailing={<Timestamp ts={item.ts} />}
    >
      {open && preview ? (
        <WorkLogDetails
          ref={detailsRef}
          onScroll={(event) => {
            const details = event.currentTarget;
            following.current = details.scrollHeight - details.scrollTop - details.clientHeight < 24;
          }}
          className="max-h-96 overflow-auto text-sm text-muted-foreground"
        >
          <div data-agent-passage>
            {item.streaming ? <StreamingMarkdown text={item.text} source={source} append={append} /> : <Markdown text={item.text} />}
          </div>
        </WorkLogDetails>
      ) : null}
    </WorkLogRow>
  );
});

const SHELL_WRAPPER =
  /^"?(?:[^"]*[\\/])?(?:pwsh|powershell|bash|sh|zsh|cmd)(?:\.exe)?"?\s+(?:-(?:NoProfile|NoLogo|NonInteractive)\s+)*(?:-Command|-c|-lc|\/c)\s+([\s\S]+)$/i;

/** Agents often run commands through a shell wrapper; show the command the user cares about. */
export function unwrapShell(command: string) {
  const match = SHELL_WRAPPER.exec(command.trim());
  if (!match) return command;
  const inner = match[1]!.trim();
  const quote = inner[0];
  return (quote === '"' || quote === "'") && inner.endsWith(quote) && inner.length > 1 ? inner.slice(1, -1) : inner;
}

export function toolTitle(item: ItemOf<"tool_call">, t: Translate) {
  const own = item.name && CHILD_TOOL_TITLES[item.name];
  if (own) return t(own);
  if (isChildWait(item)) return t("now.children");
  const report = childReport(item);
  if (report === "started") return t("drawer.child");
  if (report === "interacted") return t("item.messageChild");
  if (item.kind === "execute") {
    const lines = unwrapShell(item.title).split("\n").filter((line) => line.trim());
    return lines.length > 1 ? `${lines[0]} …` : (lines[0] ?? item.title);
  }
  const diffs = item.content.filter((block) => block.type === "diff");
  if (item.kind === "edit" && diffs.length > 0 && !/[./\\]/.test(item.title)) {
    const names = diffs.map((block) => (block as { path: string }).path.split(/[\\/]/).at(-1) ?? block.path);
    return `${item.title} · ${names.slice(0, 3).join(", ")}${names.length > 3 ? ` +${names.length - 3}` : ""}`;
  }
  return item.title;
}

function toolSummary(item: ItemOf<"tool_call">) {
  const stats = diffStats(item.content);
  if (stats.additions + stats.deletions === 0) return null;
  return (
    <span className="shrink-0 tabular-nums">
      <span className="text-diff-addition-foreground">+{stats.additions}</span>{" "}
      <span className="text-diff-deletion-foreground">−{stats.deletions}</span>
    </span>
  );
}

/** Some tools answer only that they are done. The row says so, and the text adds nothing to it. */
function completionPlaceholder(item: ItemOf<"tool_call">) {
  const [block] = item.content;
  return item.status === "completed" && (item.kind === "mcp" || item.kind === "fetch")
    && item.content.length === 1 && block?.type === "text" && block.text.trim() === "Action completed.";
}

/** What an opened step holds. A page leaves out long results, which are read here. `after` gets the whole item. */
function ToolCallContent({ item, threadId, running, after }: {
  item: ItemOf<"tool_call">; threadId: string; running: boolean; after: (item: ItemOf<"tool_call">) => ReactNode;
}) {
  const t = useT();
  const deferred = item.content.some((block) => block.type === "terminal" && block.outputDeferred);
  const [attempt, retry] = useState(0);
  const [result, setResult] = useState<{
    item: ItemOf<"tool_call">;
    attempt: number;
    full: ItemOf<"tool_call"> | null;
  }>();
  useEffect(() => {
    if (!deferred) return;
    let cancelled = false;
    const { id, ordinal } = storedItem(item);
    client().request("threads.items", { threadId, before: ordinal + 1, limit: 1 })
      .then(({ items: [full] }) => {
        if (cancelled) return;
        const sameItem = full?.type === "tool_call" && full.id === id && full.ordinal === ordinal;
        setResult({ item, attempt, full: sameItem ? full : null });
      })
      .catch(() => {
        if (!cancelled) setResult({ item, attempt, full: null });
      });
    return () => { cancelled = true; };
  }, [deferred, item, threadId, attempt]);
  const loaded = result?.item === item && result.attempt === attempt ? result : undefined;
  const whole = loaded?.full ?? item;
  const content = completionPlaceholder(whole) ? [] : whole.content;
  return (
    <>
      {content.map((block, index) => {
        switch (block.type) {
          case "terminal":
            return <TerminalBlock key={index} command={block.command && unwrapShell(block.command)} output={block.output} exitCode={block.exitCode} running={running} />;
          case "diff":
            return <DiffBlock key={index} block={block} />;
          case "text":
            return <TextBlock key={index} text={block.text} />;
          case "image":
            return block.data ? <ZoomableImage key={index} src={`data:${block.mimeType};base64,${block.data}`} alt={t("item.image")} className="max-h-64 max-w-full rounded-lg border" /> : null;
        }
      })}
      {deferred && !loaded ? <Spinner className="size-3.5" /> : null}
      {deferred && loaded?.full === null ? (
        <button type="button" onClick={() => retry((count) => count + 1)} className="self-start text-xs text-muted-foreground hover:text-foreground hover:underline">
          {t("common.retry")}
        </button>
      ) : null}
      {after(whole)}
    </>
  );
}

export const ToolCallRow = memo(function ToolCallRow({ item, threadId }: { item: ItemOf<"tool_call">; threadId: string }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [showRaw, setShowRaw] = useState(false);
  const step = use(StepsContext);
  useStepReveal((id) => id === item.id, () => setOpen(true));
  const Icon = toolIcons[item.kind] ?? WrenchIcon;
  const unobservedBefore = useUnobservedBefore();
  const running = item.status === "in_progress" && item.ordinal > unobservedBefore;
  const failed = item.status === "failed";
  const justCompleted = completionPlaceholder(item);
  const exitCode = failed ? exitCodeOf(item) : null;
  const outcome = (
    <>
      {item.status === "pending" ? <span className="shrink-0 text-xs text-warning-foreground">{t("item.pending")}</span> : null}
      {item.status === "cancelled" ? <span className="shrink-0 text-xs text-muted-foreground">{t("item.stop.cancelled")}</span> : null}
      {exitCode !== null ? <span className="shrink-0 text-xs tabular-nums text-error-foreground">{t("item.exitCode", { code: exitCode })}</span> : null}
      {failed ? <XIcon className="size-3 shrink-0 text-error" aria-label={t("item.failed")} /> : null}
      {justCompleted ? <span className="shrink-0 text-xs text-muted-foreground">{t("notify.finished")}</span> : null}
      <Timestamp ts={item.ts} />
    </>
  );
  if (isImageStep(item)) return <ImageStep item={item} running={running} trailing={outcome} />;
  const expandable = (item.content.length > 0 && !justCompleted) || item.input !== null || item.output !== null;
  const title = toolTitle(item, t);
  // An icon says what kind of step it is. Without one the words do.
  const words = running ? nowWords(item, title, t) : step ? title : doneWords(item, title, t) ?? title;
  // The session that a step starts has the step's name, and its own line says how it goes.
  const children = item.childThreadIds.map((childId) => (
    <ChildSessionCapsule key={childId} parentId={threadId} threadId={childId} call={item} callRunning={running} />
  ));
  if (isStart(item)) return <div>{children}</div>;
  return (
    <div>
      <WorkLogRow
        icon={<Icon className={cn(failed ? "text-error" : running && "text-info-foreground")} />}
        expanded={open}
        onToggle={expandable ? () => setOpen(!open) : undefined}
        label={
          <span title={item.title} className={cn(failed && "text-destructive-foreground")}>{words}</span>
        }
        trailing={
          <>
            {toolSummary(item)}
            {outcome}
          </>
        }
      >
        {open ? (
          <WorkLogDetails className="gap-1.5">
            <ToolCallContent item={item} threadId={threadId} running={running} after={(whole) =>
              whole.input === null && whole.output === null ? null : (
                <>
                  <button type="button" aria-expanded={showRaw} onClick={() => setShowRaw(!showRaw)} className="flex min-h-6 items-center gap-1.5 self-start rounded px-1.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground">
                    <CodeIcon className="size-3" aria-hidden="true" />
                    {t("item.raw")}
                  </button>
                  {showRaw && whole.input !== null ? <JsonBlock label={t("item.input")} value={whole.input} /> : null}
                  {showRaw && whole.output !== null ? <JsonBlock label={t("item.output")} value={whole.output} /> : null}
                </>
              )}
            />
          </WorkLogDetails>
        ) : null}
      </WorkLogRow>
      {children}
    </div>
  );
});

function ChildSessionCapsule({ parentId, threadId, call, callRunning }: { parentId: string; threadId: string; call: ItemOf<"tool_call">; callRunning: boolean }) {
  const t = useT();
  const summary = useStore((s) => s.threads[threadId] ?? s.open[threadId]?.summary);
  const agentId = summary?.agentId ?? threadId.split(":")[0]!;
  const agent = useStore((s) => s.agents.find((a) => a.id === agentId));
  const active = useStore((s) => s.rightDrawer?.kind === "child" && s.rightDrawer.threadId === threadId);
  const activity = useStore((s) => childActivity(s.open[parentId]?.items, threadId, call, parentId));
  const settled = call.ordinal <= useUnobservedBefore();
  const result = childResult(summary, call, callRunning, activity, settled);
  const name = agent?.name ?? agentId;
  const title = childTaskTitle(summary, call) || t("drawer.child");
  const description = childTaskDescription(call);
  const label = result === "completed" ? t("notify.finished") : result === "failed" ? t("item.failed")
    : result === "running" ? t("status.running") : result === "waiting" ? t("status.awaiting_input")
    : result ? t(`item.stop.${result}`) : null;
  const why = summary?.lastTurn?.error;
  const duration = childDuration(call);
  const elapsed = result !== "completed" ? null :
    duration > 0 ? formatDuration(duration) :
    summary?.source === "exec" && summary.createdAt && summary.updatedAt > summary.createdAt
      ? `≈${formatDuration(summary.updatedAt - summary.createdAt)}` : null;
  return (
    <div className="flex min-w-0 items-center gap-1 px-0.5">
      <button
        type="button"
        data-child-capsule={threadId}
        aria-label={`${title} · ${name}${label ? ` · ${label}` : ""}${elapsed ? ` · ${elapsed}` : ""} · ${t("drawer.openFull")}`}
        title={[title, name, label, why].filter(Boolean).join(" · ")}
        onClick={() => actions.navigate({ view: "thread", threadId })}
        className={cn(
          "group/capsule flex min-h-7 min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md text-left text-[13px] leading-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
          active && "bg-accent/70",
        )}
      >
        <AgentIcon agentId={agentId} className="size-4 shrink-0" />
        <span className="min-w-0 max-w-[60%] shrink-0 truncate font-medium text-info-foreground group-hover/capsule:underline">{title}</span>
        <ChildResultIcon activity={result} call={call} why={why} still />
        {label && result !== "completed" ? <span className="shrink-0 text-xs text-muted-foreground">{label}</span> : null}
        {elapsed && <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{elapsed}</span>}
        {description && description !== title && <span className="min-w-0 truncate text-xs text-muted-foreground">{description}</span>}
        <ExternalLinkIcon className="size-3.5 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover/capsule:opacity-100 group-focus-visible/capsule:opacity-100" />
      </button>
      {stoppable(summary) ? (
        <button type="button" title={t("item.stopChild")} aria-label={`${t("item.stopChild")} · ${title}`}
          onClick={() => void actions.interrupt(threadId)} className="cursor-pointer rounded-lg p-2 text-muted-foreground hover:bg-destructive/10 hover:text-error">
          <StopMark />
        </button>
      ) : null}
      <button type="button" aria-pressed={active} title={t("item.inspect")} aria-label={`${t("item.inspect")} · ${title}`}
        onClick={() => actions.openChildDrawer(threadId, undefined, parentId)} className="cursor-pointer rounded-lg p-1.5 text-muted-foreground hover:bg-accent hover:text-foreground">
        <EyeIcon className="size-4" />
      </button>
    </div>
  );
}

export const PlanCard = memo(function PlanCard({ item }: { item: ItemOf<"plan"> }) {
  const t = useT();
  const done = item.entries.filter((entry) => entry.status === "completed").length;
  return (
    <div className="rounded-xl border bg-card/60 px-3 py-2.5 dark:bg-white/[0.015]">
      <div className="mb-1.5 flex items-center gap-2 text-sm">
        <ListTodoIcon className="size-4 text-icon-muted" />
        <span className="font-medium">{t("item.plan")}</span>
        <span className="text-xs text-muted-foreground">{t("item.planProgress", { done, total: item.entries.length })}</span>
      </div>
      <ol className="flex flex-col gap-1">
        {item.entries.map((entry, index) => (
          <li key={index} className="flex items-start gap-2 text-sm leading-relaxed">
            {entry.status === "completed" ? (
              <CircleCheckIcon className="mt-1 size-3.5 shrink-0 text-success" />
            ) : entry.status === "in_progress" ? (
              <CircleDotIcon className="mt-1 size-3.5 shrink-0 text-info" />
            ) : (
              <CircleDashedIcon className="mt-1 size-3.5 shrink-0 text-muted-foreground" />
            )}
            <span className={cn(entry.status === "completed" ? "text-muted-foreground line-through decoration-muted-foreground/40" : entry.status === "in_progress" ? "font-medium" : "text-foreground/80")}>
              {entry.content}
            </span>
          </li>
        ))}
      </ol>
    </div>
  );
});

function resolutionLabel(item: ItemOf<"request">, t: Translate) {
  const resolution = item.resolution;
  if (!resolution) return null;
  if (resolution.type === "cancelled") return t("request.cancelled");
  if (resolution.type === "answered") {
    const answers = Object.values(resolution.answers).flat().join(", ");
    return answers ? `${t("request.answered")}: ${answers}` : t("request.answered");
  }
  const option = item.body.type === "permission" ? item.body.options.find((o) => o.id === resolution.optionId) : null;
  return t("request.chosen", { label: option?.label ?? resolution.optionId });
}

export const RequestItem = memo(function RequestItem({ item, threadId, shortcuts }: { item: ItemOf<"request">; threadId: string; shortcuts?: boolean }) {
  const t = useT();
  const [responding, setResponding] = useState<string>();
  const [failure, setFailure] = useState<string>();
  const suggested = item.requestId.startsWith("arco:suggested-reply:") && item.body.type === "questions";
  if (item.resolution) {
    if (suggested) return null;
    const rejected =
      item.resolution.type === "cancelled" ||
      (item.resolution.type === "selected" &&
        item.body.type === "permission" &&
        item.body.options.find((o) => o.id === (item.resolution as { optionId: string }).optionId)?.kind.startsWith("reject"));
    return (
      <WorkLogRow
        icon={<HandIcon className="size-4" />}
        label={
          <span className="flex min-w-0 items-baseline gap-1.5">
            <span className="min-w-0 truncate">{item.title}</span>
            <span className={cn("shrink-0", rejected ? "text-destructive-foreground" : "text-foreground")}>{resolutionLabel(item, t)}</span>
          </span>
        }
        trailing={<Timestamp ts={item.ts} />}
      />
    );
  }
  return (
    <div className={cn("overflow-hidden rounded-xl border shadow-composer", suggested ? "border-border bg-card" : "border-warning/40 bg-warning-surface/60")}>
      <div className="flex items-start gap-2.5 px-3.5 pt-3">
        {suggested ? <MessageSquareTextIcon className="size-4 shrink-0 text-primary" /> : <HandIcon className="mt-0.5 size-4 shrink-0 text-warning-foreground" />}
        <div className="min-w-0 flex-1">
          <div className={cn("text-xs font-medium", suggested ? "text-muted-foreground" : "text-warning-foreground")}>
            {t(suggested ? "request.suggested" : "request.waiting")}
          </div>
          {!suggested && <div className="mt-0.5 text-sm font-medium text-foreground">{item.title}</div>}
          {item.detail ? (
            <pre className="mt-2 max-h-40 overflow-auto whitespace-pre-wrap break-words rounded-lg border bg-background/70 px-2.5 py-1.5 font-mono text-xs text-foreground/90">
              {item.detail}
            </pre>
          ) : null}
        </div>
      </div>
      {item.body.type === "permission" ? (
        <div className="flex flex-wrap gap-2 px-3.5 pt-3 pb-3 ps-10">
          {item.body.options.map((option, index) => (
            <Button
              key={option.id}
              type="button"
              size="sm"
              disabled={responding !== undefined}
              variant={option.kind.startsWith("reject") ? "outline" : index === 0 ? "default" : "outline"}
              onClick={async () => {
                setResponding(option.id);
                setFailure(undefined);
                setFailure(await actions.respond(threadId, item.requestId, { type: "selected", optionId: option.id }));
                setResponding(undefined);
              }}
            >
              {responding === option.id && <Spinner className="size-3.5" />}
              {option.label}
              {shortcuts && index < 9 ? (
                <Kbd className="-me-1 h-4 min-w-4 bg-current/12 px-1 text-[10px] text-current opacity-70 max-sm:hidden">{index + 1}</Kbd>
              ) : null}
            </Button>
          ))}
          {failure && <p role="alert" className="w-full text-xs text-destructive-foreground">{failure}</p>}
        </div>
      ) : (
        <QuestionsForm item={item} questions={item.body.questions} threadId={threadId} suggested={suggested} />
      )}
    </div>
  );
});

function QuestionsForm({ item, questions, threadId, suggested }: { item: ItemOf<"request">; questions: Question[]; threadId: string; suggested: boolean }) {
  const t = useT();
  const [sending, setSending] = useState(false);
  const changing = useStore((s) => suggested && (!!s.changingOptions[threadId] ||
    (s.threads[threadId] ?? s.open[threadId]?.summary)?.status === "running"));
  const stored = useStore((s) => s.questionDrafts[threadId]?.[item.id]);
  const draft = stored?.requestId === item.requestId ? stored : undefined;
  const answers = draft?.answers ?? {};
  const free = draft?.free ?? {};
  const save = (selected: typeof answers, written: typeof free) =>
    actions.updateQuestionDraft(threadId, item.id, { requestId: item.requestId, answers: selected, free: written });
  const writing = (q: Question) =>
    q.allowFreeText && (q.multiSelect || !q.choices.length || (free[q.id] !== undefined && !answers[q.id]?.length));
  const complete = questions.every((q) => q.optional || answers[q.id]?.length || (writing(q) && free[q.id]?.trim()));
  const toggle = (question: Question, label: string) => {
    const current = answers[question.id] ?? [];
    const next = question.multiSelect ? (current.includes(label) ? current.filter((l) => l !== label) : [...current, label])
      : question.optional && current.includes(label) ? [] : [label];
    save({ ...answers, [question.id]: next }, free);
  };
  return (
    <form
      className="flex flex-col gap-4 px-3.5 pt-3 pb-3 ps-10"
      onSubmit={(event) => {
        event.preventDefault();
        if (!complete || sending || changing) return;
        const result: Record<string, string[]> = {};
        for (const question of questions) {
          const raw = writing(question) ? free[question.id] ?? "" : "";
          const trimmed = raw.trim();
          const text = suggested && trimmed ? raw : trimmed;
          const values = [...(answers[question.id] ?? []), ...(text ? [text] : [])];
          if (values.length) result[question.id] = values;
        }
        setSending(true);
        void actions.respond(threadId, item.requestId, { type: "answered", answers: result }).finally(() => setSending(false));
      }}
    >
      {questions.map((question) => (
        <fieldset key={question.id} disabled={sending} className="flex min-w-0 flex-col gap-1.5">
          <legend className="mb-1.5 text-sm">
            {question.header ? <span className="me-1.5 text-xs font-medium uppercase tracking-wide text-muted-foreground">{question.header}</span> : null}
            <span className="text-foreground">{question.text}</span>
            {question.optional && <span className="ms-2 text-xs text-muted-foreground">{t("request.optional")}</span>}
          </legend>
          <div className={cn("flex gap-1.5", suggested ? "flex-col" : "flex-wrap")}>
            {question.choices.map((choice) => {
              const selected = answers[question.id]?.includes(choice.label) ?? false;
              return (
                <button
                  key={choice.label}
                  type="button"
                  aria-pressed={selected}
                  onClick={() => toggle(question, choice.label)}
                  className={cn(
                    "flex min-w-0 flex-col items-start rounded-lg border px-2.5 py-1.5 text-left text-sm transition-colors",
                    selected ? "border-primary/60 bg-primary/8 text-foreground ring-1 ring-primary/30" : "border-input bg-background/70 hover:bg-accent",
                  )}
                >
                  <span className="flex items-center gap-1.5 font-medium [overflow-wrap:anywhere]">
                    {suggested && (selected ? <CircleDotIcon className="size-4 shrink-0 text-primary" /> : <CircleDashedIcon className="size-4 shrink-0 text-muted-foreground" />)}
                    {question.multiSelect ? (
                      <span className={cn("flex size-3.5 items-center justify-center rounded-[3px] border", selected && "border-primary bg-primary text-primary-foreground")}>
                        {selected ? <CheckIcon className="size-2.5" /> : null}
                      </span>
                    ) : null}
                    {choice.label}
                  </span>
                  {choice.description ? <span className="text-xs text-muted-foreground">{choice.description}</span> : null}
                </button>
              );
            })}
            {question.allowFreeText && !question.multiSelect && question.choices.length > 0 && (
              <button
                type="button"
                aria-pressed={writing(question)}
                onClick={() => {
                  save({ ...answers, [question.id]: [] }, { ...free, [question.id]: free[question.id] ?? "" });
                }}
                className="rounded-lg border border-input px-2.5 py-1.5 text-sm aria-pressed:border-primary/60 aria-pressed:bg-primary/8"
              >
                {t("request.otherPlaceholder")}
              </button>
            )}
          </div>
          {writing(question) ? (
            <input
              aria-label={t("request.otherPlaceholder")}
              value={free[question.id] ?? ""}
              onChange={(event) => save(answers, { ...free, [question.id]: event.target.value })}
              placeholder={t("request.otherPlaceholder")}
              className="h-8 w-full max-w-sm rounded-md border border-input bg-background/70 px-2.5 text-sm outline-none placeholder:text-placeholder focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/24"
            />
          ) : null}
        </fieldset>
      ))}
      <div className="flex gap-2">
        <Button size="sm" type="submit" disabled={!complete || sending || changing}>
          {t(suggested ? "request.sendReply" : "request.submit")}
        </Button>
        <Button size="sm" type="button" disabled={sending || changing} variant="ghost-muted" onClick={() => void actions.respond(threadId, item.requestId, { type: "cancelled" })}>
          {t("request.dismiss")}
        </Button>
      </div>
    </form>
  );
}

export const NoticeRow = memo(function NoticeRow({ item }: { item: ItemOf<"notice"> }) {
  const Icon = item.level === "error" ? CircleAlertIcon : item.level === "warning" ? TriangleAlertIcon : InfoIcon;
  return (
    <WorkLogRow
      icon={{ always: <Icon className={cn(item.level === "error" ? "text-error" : item.level === "warning" ? "text-warning" : "text-info")} /> }}
      label={
        <span className={cn(item.level === "error" ? "text-error-foreground" : item.level === "warning" ? "text-warning-foreground" : "text-secondary-label")}>
          {item.text}
        </span>
      }
      trailing={<Timestamp ts={item.ts} />}
    />
  );
});

function CopyAnswerButton({ readAnswer }: { readAnswer: () => string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <Tip label={copied ? t("common.copied") : t("item.copyAnswer")}>
      <Button
        size="icon-xs"
        variant="ghost-muted"
        aria-label={t("item.copyAnswer")}
        onClick={() => {
          void copyText(readAnswer()).then(() => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1200);
          });
        }}
      >
        {copied ? <CheckIcon className="size-3.5 text-success" /> : <CopyIcon className="size-3.5" />}
      </Button>
    </Tip>
  );
}

/** Copy for an answer whose native history recorded no turn end, or whose turn is not over because
 *  `runs` still does. */
export const AnswerFooter = memo(function AnswerFooter({ readAnswer, runs }: { readAnswer: () => string; runs?: string }) {
  const t = useT();
  return (
    <div className="group/turn-footer flex items-center gap-2 px-0.5 pt-0.5 text-[11px] text-muted-foreground/75">
      {runs ? <span className="select-none text-xs">{t("notify.finished")} · {t("now.run", { name: runs })}</span> : null}
      <div className="flex items-center gap-0.5 opacity-60 transition-opacity hover:opacity-100 focus-within:opacity-100 group-hover/turn-footer:opacity-100 pointer-coarse:opacity-100">
        <CopyAnswerButton readAnswer={readAnswer} />
      </div>
    </div>
  );
});

export const TurnEnd = memo(function TurnEnd({
  item,
  readAnswer,
  isLast,
  onFork,
  forkLabel,
}: {
  item: ItemOf<"turn_end">;
  readAnswer?: () => string;
  isLast?: boolean;
  onFork?: () => void;
  forkLabel?: string;
}) {
  const t = useT();
  const forkText = forkLabel ?? t("item.forkFromHere");
  const stopLabel = item.stopReason !== "end_turn" ? t(`item.stop.${item.stopReason}`) : null;
  const duration = item.durationMs != null ? t("item.turnEnd", { duration: formatDuration(item.durationMs) }) : null;
  const tokens =
    item.usage && (item.usage.input != null || item.usage.output != null)
      ? t("item.turnTokens", { input: formatTokens(item.usage.input), output: formatTokens(item.usage.output) })
      : null;
  const hasCopy = !!readAnswer;
  if (!stopLabel && !duration && !tokens && !hasCopy && !onFork) return null;

  const meta = duration ?? tokens;
  // How it went and how long it took, then what can be done with it.
  return (
    <div className="group/turn-footer flex items-center gap-1.5 pt-1 text-muted-foreground text-xs tabular-nums">
      {stopLabel ? (
        <span className={item.stopReason === "error" ? "text-error-foreground" : "text-warning-foreground"}>
          {stopLabel}
        </span>
      ) : null}
      {stopLabel && meta ? <span className="opacity-70">·</span> : null}
      {meta ? (
        duration && tokens ? (
          <Tip label={tokens}>
            <span className="cursor-default select-none">{duration}</span>
          </Tip>
        ) : (
          <span className="select-none">{meta}</span>
        )
      ) : null}
      {hasCopy || onFork ? (
        <div
          className={cn(
            "flex items-center gap-0.5 transition-opacity hover:opacity-100 focus-within:opacity-100 group-hover/turn-footer:opacity-100 pointer-coarse:opacity-100",
            isLast ? "opacity-75" : "opacity-60",
            !stopLabel && !meta && "-ms-1",
          )}
        >
          {readAnswer ? <CopyAnswerButton readAnswer={readAnswer} /> : null}
          {onFork ? (
            <Tip label={forkText}>
              <Button size="icon-xs" variant="ghost-muted" aria-label={forkText} onClick={onFork}>
                <GitForkIcon className="size-3.5" />
              </Button>
            </Tip>
          ) : null}
        </div>
      ) : null}
    </div>
  );
});
