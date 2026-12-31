import { AlertTriangleIcon, ArrowUpIcon, FileIcon, GaugeIcon, PaperclipIcon, PencilIcon, PlusIcon, SlashIcon, SlidersHorizontalIcon, SparklesIcon, XIcon } from "~/components/icons";
import { Fragment, type ReactNode, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import { RpcFailure } from "~/api/protocol";
import type { ConfigChoice } from "~/api/bindings/ConfigChoice";
import type { AgentInfo, ConfigOption, ContentBlock, MentionKind, MentionTarget, QueuedMessage, SlashCommand, ThreadSendMode, ThreadUsage } from "~/api/types";
import { htmlLangTag, useLang, useT } from "~/i18n";
import { type Call, type Callee, callBefore, calleesOf, callsFrom, callsIn, fitting, matchingCallees, meant, startsName, written } from "~/lib/agentCalls";
import { harnessOf } from "~/lib/agents";
import { CHILD_SESSIONS_OPTION } from "~/lib/childSessions";
import { basename, formatTokens } from "~/lib/format";
import { pageVisible } from "~/lib/pageVisible";
import { outputRate, outputSpeedHint } from "~/lib/outputSpeed";
import { quoteBlock } from "~/lib/quote";
import { cn } from "~/lib/utils";
import { usePrefs } from "~/state/prefs";
import { type DraftAttachment, actions, emptyDraft, hasFullAccess, nextAttachmentId, useStore } from "~/state/store";
import { AgentIcon } from "../AgentIcon";
import { Button } from "../ui/button";
import { errorMessage, toast } from "~/state/toast";
import { Menu, MenuItem, MenuItemHint, MenuPopup, MenuTrigger, Popover, PopoverPopup, PopoverTrigger, Tip } from "../ui/overlay";
import { Spinner, StopMark } from "../ui/primitives";
import { OptionPicker, composerControlClass } from "./OptionPicker";
import { WorkflowPicker } from "./WorkflowPicker";
import { localizeOption, partitionOptions } from "./composerOptions";
import { RateLimitBadge, type UsageTone, rateLimitSource, usageChipClass, usageValueClass } from "./RateLimits";
import { VoiceButton } from "./VoiceButton";
import { AgentTags, CallWashes } from "./AgentTags";
import { CallPanel } from "./CallPanel";
import { ComposerReplies } from "./ComposerReplies";
import { ComposerSendButton } from "./ComposerSendButton";
import { useAgentOffer } from "./useAgentOffer";

/** `@` offers other agents, files and what the agent itself lists. Behind the name of an agent come its
 *  models and their efforts. A leading `/` offers commands and skills. */
type Trigger = { query: string; start: number; end: number } & ({ kind: "mention" | "command"; call?: undefined } | { kind: "call"; call: Call });

function findTrigger(text: string, caret: number, callees: Callee[]): Trigger | null {
  const before = text.slice(0, caret);
  const command = /^\/(\S*)$/.exec(before);
  if (command) return { kind: "command", query: command[1]!, start: 0, end: caret };
  const query = /@([^\s@]*)$/.exec(before)?.[1];
  if (query !== undefined) {
    const start = caret - query.length - 1;
    return startsName(before.slice(0, start)) ? { kind: "mention", query, start, end: caret } : null;
  }
  const call = callBefore(text, caret, callees);
  return call && { kind: "call", query: call.query, start: call.start, end: call.end, call };
}

/** Whether a path still matches the query, so results of an earlier query never offer a wrong row. */
function stillMatches(path: string, query: string) {
  const lower = path.toLowerCase().replaceAll("\\", "/");
  let position = 0;
  for (const char of query.toLowerCase().replaceAll("\\", "/")) {
    position = lower.indexOf(char, position);
    if (position < 0) return false;
    position += char.length;
  }
  return true;
}

type Suggestion = {
  key: string;
  kind: "agent" | "command" | "file" | MentionKind;
  label: string;
  detail: string;
  insert: string;
  path?: string;
  agentId?: string;
};

const targetCache = new Map<string, { at: number; targets: Promise<MentionTarget[]> }>();
let nextCodexWarmAt = 0;

function warmCodexDraft(input: HTMLTextAreaElement) {
  if (performance.now() < nextCodexWarmAt || !pageVisible() ||
      typeof window.requestIdleCallback !== "function") return;
  const { app, connection, route } = useStore.getState();
  if (connection !== "open" || !hasFullAccess(app)) return;
  nextCodexWarmAt = Infinity;
  const warm = () => {
    const current = useStore.getState();
    if (!input.isConnected || !input.hasAttribute("data-codex-draft") || !input.value ||
        !pageVisible() || current.route !== route || current.app !== app || current.connection !== "open") {
      nextCodexWarmAt = 0;
      return;
    }
    void client().request("agents.warmCodex", {}).catch(() => undefined).finally(() => {
      nextCodexWarmAt = performance.now() + 30_000;
    });
  };
  window.requestIdleCallback(warm);
}

function mentionTargets(agentId: string, cwd: string): Promise<MentionTarget[]> {
  const key = `${agentId}\n${cwd}`;
  for (const [entry, value] of targetCache) if (Date.now() - value.at >= 30_000) targetCache.delete(entry);
  const cached = targetCache.get(key);
  if (cached) return cached.targets;
  const targets: Promise<MentionTarget[]> = client()
    .request("agents.mentions", { agentId, cwd })
    .then((result) => result.targets)
    .catch((error: unknown) => {
      if (targetCache.get(key)?.targets === targets) targetCache.delete(key);
      throw error;
    });
  targetCache.set(key, { at: Date.now(), targets });
  return targets;
}

function rankTargets(targets: MentionTarget[], query: string, limit: number) {
  return targets
    .map((target) => {
      const name = target.name.toLowerCase();
      const at = name.indexOf(query);
      return { target, rank: at < 0 ? -1 : at === 0 || name.includes(`:${query}`) ? 0 : 1 + at };
    })
    .filter((hit) => hit.rank >= 0)
    .sort((a, b) => a.rank - b.rank || a.target.name.localeCompare(b.target.name))
    .slice(0, limit)
    .map((hit) => hit.target);
}

const IMAGE_NAME = /\.(png|jpe?g|gif|webp)$/i;

function isImageFile(file: File) {
  return file.type.startsWith("image/") || (file.type === "" && IMAGE_NAME.test(file.name));
}

function readImage(file: File): Promise<Omit<DraftAttachment, "id">> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error);
    reader.onload = () => {
      const result = String(reader.result);
      const inferred = /^data:(image\/[\w.+-]+)/.exec(result)?.[1];
      resolve({ mimeType: file.type || inferred || "image/png", data: result.slice(result.indexOf(",") + 1), url: result });
    };
    reader.readAsDataURL(file);
  });
}

export interface ComposerProps {
  draftKey: string;
  agentName: string;
  cwd: string | null;
  options: ConfigOption[];
  defaultOptions?: Record<string, string>;
  changingOption?: boolean;
  commands: SlashCommand[];
  onOptionChange: (optionId: string, value: string) => void;
  onSubmit: (content: ContentBlock[], mode: ThreadSendMode) => Promise<void>;
  onStop?: () => void;
  queue?: QueuedMessage[];
  onCancelQueued?: (queueId: string) => void;
  onEditQueued?: (entry: QueuedMessage) => Promise<boolean>;
  onSteerQueued?: (queueId: string, stopAndSend: boolean) => Promise<void>;
  running?: boolean;
  /** The agent has answered. The turn still runs, for a hook of the user. */
  answered?: boolean;
  midTurnInput?: boolean;
  imageInput: boolean;
  /** For a child that its parent leads: words go to it at once, and nothing else can. */
  wordsOnly?: boolean;
  /** No other agent gets work from here. A child leaves that to its parent, and needs its folder. */
  alone?: boolean;
  readOnly?: boolean;
  sendBlocked?: string | null;
  placeholder: string;
  leading?: ReactNode;
  below?: ReactNode;
  usage?: ThreadUsage | null;
  /** Supplies the stored rate-limit snapshot and routing provider when the thread has no live data. */
  agent?: AgentInfo | null;
  autoFocus?: boolean;
}

export function Composer(props: ComposerProps) {
  const t = useT();
  const { text: draft, attachments, mentioned, reviews, replies } = useStore((s) => s.drafts[props.draftKey] ?? emptyDraft);
  const [trigger, setTrigger] = useState<Trigger | null>(null);
  const [highlightKey, setHighlightKey] = useState<string | null>(null);
  const [files, setFiles] = useState<{ cwd: string; paths: string[] }>({ cwd: "", paths: [] });
  const fileRequest = useRef(0);
  const [targets, setTargets] = useState<{ key: string; list: MentionTarget[]; error?: unknown }>({ key: "", list: [] });
  const [sending, setSending] = useState(false);
  const [steeringQueued, setSteeringQueued] = useState<string | null>(null);
  const [editingQueued, setEditingQueued] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const voiceCaretRef = useRef<{ draftKey: string; start: number; end: number } | null>(null);

  const setDraft = (text: string) => actions.updateDraft(props.draftKey, (current) => ({ ...current, text }));
  const appendAttachments = (images: Omit<DraftAttachment, "id">[]) => {
    if (!images.length) return;
    const added = images.map((image) => ({ ...image, id: nextAttachmentId() }));
    actions.updateDraft(props.draftKey, (current) => ({ ...current, attachments: [...current.attachments, ...added] }));
  };

  useEffect(() => {
    voiceCaretRef.current = null;
  }, [props.draftKey]);

  const insertTranscript = (spoken: string) => {
    const area = textareaRef.current;
    const current = useStore.getState().drafts[props.draftKey]?.text ?? "";
    const focused = area && document.activeElement === area;
    const remembered = voiceCaretRef.current?.draftKey === props.draftKey ? voiceCaretRef.current : null;
    const start = focused ? area.selectionStart : Math.min(current.length, remembered?.start ?? current.length);
    const end = focused ? area.selectionEnd : Math.min(current.length, remembered?.end ?? start);
    const before = current.slice(0, start);
    const after = current.slice(end);
    const needLeadSpace = before.length > 0 && /[A-Za-z0-9.,!?;:]$/.test(before) && /^[A-Za-z0-9]/.test(spoken);
    const needTrailSpace = after.length > 0 && /[A-Za-z0-9]$/.test(spoken) && /^[A-Za-z0-9]/.test(after);
    const inserted = `${needLeadSpace ? " " : ""}${spoken}${needTrailSpace ? " " : ""}`;
    const next = before + inserted + after;
    setDraft(next);
    const caret = start + inserted.length;
    voiceCaretRef.current = { draftKey: props.draftKey, start: caret, end: caret };
    requestAnimationFrame(() => {
      if (textareaRef.current && document.activeElement === textareaRef.current) {
        textareaRef.current.setSelectionRange(caret, caret);
      }
    });
  };

  useLayoutEffect(() => {
    const area = textareaRef.current;
    if (!area) return;
    const parent = area.parentElement;
    const prevMin = parent?.style.minHeight ?? "";
    if (parent && parent.offsetHeight > 0) parent.style.minHeight = `${parent.offsetHeight}px`;
    area.style.height = "0px";
    area.style.height = `${area.scrollHeight}px`;
    if (parent) parent.style.minHeight = prevMin;
  }, [draft]);

  useEffect(() => {
    const idle = !document.activeElement || document.activeElement === document.body;
    if (props.autoFocus && idle && matchMedia("(pointer: fine)").matches) textareaRef.current?.focus();
  }, [props.autoFocus, props.draftKey]);

  useEffect(() => {
    if (trigger?.kind !== "mention" || !props.cwd) return;
    const cwd = props.cwd;
    const handle = setTimeout(() => {
      const request = ++fileRequest.current;
      client()
        .request("fs.find", { cwd, query: trigger.query, limit: 30 })
        .then((result) => result.paths)
        .catch((): string[] => [])
        .then((paths) => {
          if (fileRequest.current === request) setFiles({ cwd, paths });
        });
    }, 80);
    return () => clearTimeout(handle);
  }, [trigger?.kind, trigger?.query, props.cwd]);

  const agentId = props.agent?.id ?? null;
  const codexDraft = agentId === "codex" && props.agent?.installed === true;
  const agy = !!agentId && harnessOf(agentId) === "antigravity";
  const canTarget = !!agentId && !!props.agent?.capabilities.mentionTargets && (!!props.cwd || agy) && !props.readOnly && !props.wordsOnly;
  const targetKey = canTarget ? `${agentId}\n${props.cwd ?? ""}` : "";
  const targetsOpen = canTarget && trigger !== null && trigger.kind !== "call" && (!agy || trigger.kind === "command");
  const targetError = targetsOpen && targets.key === targetKey ? targets.error : undefined;
  const agents = useStore((s) => s.agents);
  const settings = useStore((s) => s.settings);
  const calls = props.readOnly || props.wordsOnly ? "never" : callsFrom(props.options, !!props.alone, settings);
  const callees = useMemo(() => (calls === "never" ? [] : calleesOf(agents, settings)), [calls, agents, settings]);
  // An @ in code calls nobody.
  const inCode = trigger?.kind !== "command" && draft.slice(0, trigger?.start).split("`").length % 2 === 0;
  const matching = useMemo(
    () => (trigger?.kind === "mention" && !inCode ? matchingCallees(callees, agentId, trigger.query.toLowerCase()) : []),
    [trigger, inCode, callees, agentId],
  );
  // Only for someone who looks for an agent.
  const callsOff = calls === "off" && !!trigger?.query && matching.length > 0;
  const call = calls === "allowed" && !inCode ? (trigger?.call ?? null) : null;
  const [picked, setPicked] = useState<string | null>(null);
  const offer = useAgentOffer(call, props.cwd, { agentId, options: props.options }, picked);
  const [search, setSearch] = useState("");
  const models = useMemo(() => fitting(offer.models, call?.typing === "model" ? call.query : search), [offer.models, call?.typing, call?.query, search]);
  const callOpen = !!call && (offer.loading || offer.models.length > 0 || offer.waits || !!offer.error);
  const names = useMemo(() => callees.map(({ agent, name }) => ({ agentId: agent.id, name })), [callees]);
  // A longer draft is most likely pasted, and this looks at it with every key.
  const found = useMemo(() => (calls !== "never" && draft.length <= 65536 ? callsIn(draft, names) : []), [calls, draft, names]);
  useEffect(() => {
    if (!targetsOpen || !agentId) return;
    let current = true;
    const key = targetKey;
    void mentionTargets(agentId, props.cwd ?? "").then(
      (list) => { if (current) setTargets({ key, list }); },
      (error: unknown) => { if (current) setTargets({ key, list: [], error }); },
    );
    return () => {
      current = false;
    };
  }, [targetsOpen, agentId, props.cwd, targetKey]);

  const suggestions = useMemo((): Suggestion[] => {
    if (!trigger) return [];
    if (trigger.call) return [];
    const query = trigger.query.toLowerCase();
    const available = targets.key === targetKey && targetsOpen ? targets.list : [];
    const candidates = trigger.kind === "command" ? available.filter((target) => target.kind === "skill") : available;
    const slash = agy && trigger.kind === "command";
    const native = slash ? new Map(props.commands.map((command) => [command.name.replace(/^\//, ""), command])) : null;
    const listed = rankTargets(candidates, query, slash ? candidates.length : query ? 30 : 6).map(
      (target): Suggestion => ({
        key: `${target.kind}:${target.insert}`,
        kind: target.kind,
        label: slash ? target.insert : target.name,
        detail: target.description ?? native?.get(target.name)?.description ?? "",
        insert: `${target.insert} `,
      }),
    );
    if (trigger.kind === "command") {
      if (native) for (const target of candidates) native.delete(target.name);
      const commands = (native ? [...native.values()] : props.commands)
        .filter((command) => command.name.toLowerCase().includes(query))
        .map((command): Suggestion => ({
          key: `command:${command.name}`,
          kind: "command",
          label: `/${command.name.replace(/^\//, "")}`,
          detail: command.description ?? command.inputHint ?? "",
          insert: `/${command.name.replace(/^\//, "")} `,
        }));
      return slash ? [...listed, ...commands] : [...commands, ...listed];
    }
    return [
      ...(calls === "allowed" ? matching : []).map(({ agent, name }): Suggestion => ({
        key: `agent:${agent.id}`,
        kind: "agent",
        label: agent.name,
        detail: agent.auth.account ?? "",
        insert: `@${name} `,
        agentId: agent.id,
      })),
      ...listed,
      ...(files.cwd === props.cwd ? files.paths.filter((path) => stillMatches(path, trigger.query)) : []).map(
        (path): Suggestion => ({ key: `file:${path}`, kind: "file", label: basename(path), detail: path, insert: `@${path} `, path }),
      ),
    ];
  }, [trigger, props.commands, files, props.cwd, targets, targetKey, targetsOpen, agy, calls, matching]);
  const highlight = Math.max(0, suggestions.findIndex((suggestion) => suggestion.key === highlightKey));

  const listRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [highlight, suggestions]);

  // The browser reports the caret again after the key that closed a menu, and nothing has moved.
  const closedAt = useRef("");
  const closeTrigger = () => {
    closedAt.current = `${textareaRef.current?.selectionStart}\n${draft}`;
    setTrigger(null);
  };
  const updateTrigger = (text: string, caret: number) => {
    if (closedAt.current === `${caret}\n${text}`) return;
    closedAt.current = "";
    const next = findTrigger(text, caret, callees);
    setTrigger(next);
    if (next?.kind !== trigger?.kind || next?.query !== trigger?.query) setHighlightKey(null);
    if (next?.call?.start !== trigger?.call?.start || next?.call?.agentId !== trigger?.call?.agentId) {
      setSearch("");
      setPicked(null);
    }
  };

  const accept = (index: number) => {
    const choice = suggestions[index];
    if (!trigger || !choice) return;
    const next = draft.slice(0, trigger.start) + choice.insert + draft.slice(trigger.end);
    const path = choice.path;
    actions.updateDraft(props.draftKey, (current) => ({
      ...current,
      text: next,
      mentioned: path && !current.mentioned.includes(path) ? [...current.mentioned, path] : current.mentioned,
    }));
    const caret = trigger.start + choice.insert.length;
    setTrigger(choice.kind === "agent" ? findTrigger(next, caret, callees) : null);
    setHighlightKey(null);
    requestAnimationFrame(() => {
      textareaRef.current?.focus();
      textareaRef.current?.setSelectionRange(caret, caret);
    });
  };

  const openTrigger = (next: string, caret: number) => {
    closedAt.current = "";
    setDraft(next);
    setTrigger(findTrigger(next, caret, callees));
    setHighlightKey(null);
    requestAnimationFrame(() => {
      textareaRef.current?.focus();
      textareaRef.current?.setSelectionRange(caret, caret);
    });
  };

  // The keys belong to the message until the user steps into the panel, or types in the brackets.
  const row = !call || models.length === 0 ? null
    : models.some((model) => model.value === highlightKey) ? highlightKey
    : call.typing === "model" || search ? models[0]!.value : null;

  const replaceCall = (insert: string) => {
    if (!call) return;
    openTrigger(draft.slice(0, call.start) + insert + draft.slice(call.end), call.start + insert.length);
  };
  const chooseModel = (model: ConfigChoice) => {
    replaceCall(`@${call!.name} (${written(model, offer.models)}) `);
    setPicked(model.value);
    setSearch("");
    if (row !== null) setHighlightKey(model.value);
  };
  const chooseEffort = (effort: ConfigChoice) => {
    const model = offer.models.find((choice) => choice.value === offer.model);
    if (!model || !offer.effort) return;
    const said = written(effort, offer.effort.choices);
    replaceCall(`@${call!.name} (${written(model, offer.models)}, ${said.charAt(0).toUpperCase()}${said.slice(1)}) `);
    if (row !== null) setHighlightKey(model.value);
  };

  /** Returns whether the panel took the key. */
  const panelKey = (event: React.KeyboardEvent, searching: boolean) => {
    const { key } = event;
    if (!call || !callOpen || event.shiftKey || event.ctrlKey || event.metaKey) return false;
    const at = models.findIndex((model) => model.value === row);
    const typed = call.typing === "effort";
    if (row === null && !typed) {
      if (models.length === 0 || (key !== "ArrowDown" && key !== "Tab")) return false;
      setHighlightKey(models.some((model) => model.value === offer.model) ? offer.model : models[0]!.value);
      return true;
    }
    const step = key === "ArrowUp" || key === "ArrowLeft" ? -1 : key === "ArrowDown" || key === "ArrowRight" ? 1 : 0;
    const sideways = key === "ArrowLeft" || key === "ArrowRight";
    if (step && sideways && (searching || call.typing)) return false;
    if (step && !sideways && !typed) {
      setHighlightKey(models[Math.min(models.length - 1, Math.max(0, at + step))]!.value);
      return true;
    }
    if (step) {
      // A step to the efforts of another model chooses that one first.
      if (!typed && row !== offer.model) return chooseModel(models[at]!), true;
      const efforts = offer.effort?.choices ?? [];
      const now = efforts.findIndex((effort) => effort.value === offer.effort?.currentValue);
      const next = efforts[Math.min(efforts.length - 1, Math.max(0, now + step))];
      if (next && next !== efforts[now]) chooseEffort(next);
      return true;
    }
    if (key !== "Enter" && key !== "Tab") return false;
    if (typed) {
      const effort = offer.effort && (meant(call.query, offer.effort.choices) ?? fitting(offer.effort.choices, call.query)[0]);
      if (effort) chooseEffort(effort);
    } else if (call.model !== null && row === offer.model) closeTrigger();
    else chooseModel(models[at]!);
    return true;
  };

  const callAgent = (name: string, end: number | null) => {
    if (end !== null) {
      const next = draft[end] === " " ? draft : `${draft.slice(0, end)} ${draft.slice(end)}`;
      openTrigger(next, end + 1);
      return;
    }
    const area = textareaRef.current;
    const begun = trigger?.kind === "mention" ? trigger : null;
    const start = begun?.start ?? area?.selectionStart ?? draft.length;
    const before = draft.slice(0, start);
    const insert = `${startsName(before) ? "" : " "}@${name}`;
    openTrigger(before + insert + draft.slice(begun?.end ?? area?.selectionEnd ?? draft.length), start + insert.length);
  };

  // Nobody would take the task.
  const allowCalls = (
    <div className="flex items-center gap-3 px-3 py-2 text-xs text-muted-foreground">
      <span className="min-w-0 flex-1">{t("composer.agentsOff")}</span>
      <Button size="xs" variant="outline" disabled={props.changingOption} onMouseDown={(event) => event.preventDefault()}
        onClick={() => props.onOptionChange(CHILD_SESSIONS_OPTION, "enabled")}>{t("option.childSessionsOn")}</Button>
    </div>
  );

  const startMention = () => {
    const area = textareaRef.current;
    const start = area ? area.selectionStart : draft.length;
    const end = area ? area.selectionEnd : draft.length;
    const before = draft.slice(0, start);
    const insert = before.length > 0 && !/\s$/.test(before) ? " @" : "@";
    openTrigger(before + insert + draft.slice(end), start + insert.length);
  };

  const startCommand = () => {
    const existing = /^\/\S*/.exec(draft)?.[0];
    if (existing) openTrigger(draft, existing.length);
    else openTrigger(`/${draft}`, 1);
  };

  const attach = () => fileInputRef.current?.click();

  const addFiles = async (list: FileList | File[]) => {
    const all = [...list];
    const images = all.filter(isImageFile);
    if (images.length < all.length) toast.info(t("composer.filesNeedDesktop"));
    if (images.length === 0) return;
    if (!props.imageInput) {
      toast.info(t("composer.noImages", { agent: props.agentName }));
      return;
    }
    try {
      appendAttachments(await Promise.all(images.map(readImage)));
    } catch {
      toast.error(t("composer.attachFailed"));
    }
  };

  const hasContent = draft.trim().length > 0 || attachments.length > 0 || reviews.length > 0 || replies.length > 0;
  const canSend = hasContent && !props.readOnly && !props.sendBlocked && !sending && editingQueued === null;
  const unconfirmed = useStore((s) => !!s.unconfirmedDrafts[props.draftKey]);
  const runningSendMode = usePrefs((s) => s.runningSendMode);
  const canSteer = !!props.running && !!props.midTurnInput;
  const defaultSendMode = canSteer ? (props.wordsOnly ? "steer" : runningSendMode) : "queue";
  const alternateSendMode = canSteer && !props.wordsOnly ? (defaultSendMode === "queue" ? "steer" : "queue") : null;

  const reviewLabel = (note: (typeof reviews)[number], path = note.path) => {
    const end = note.startLine === note.endLine ? "" : `–${note.endLine}`;
    const side = note.side === "source" ? "" : ` · ${t(note.side === "old" ? "review.old" : "review.new")}`;
    const commit = note.commit ? ` @ ${note.commit.slice(0, 7)}` : "";
    return `${path}:${note.startLine}${end}${side}${commit}`;
  };
  const submit = async (mode: ThreadSendMode = defaultSendMode) => {
    if (!canSend) return;
    const text = draft;
    const content: ContentBlock[] = [];
    const message = [
      ...replies.map((reply) => `${quoteBlock(reply.quote)}\n\n${reply.text}`),
      text,
      ...reviews.map((note) => `${reviewLabel(note, note.agentPath)}\n${note.text}`),
    ].filter((part) => part.trim()).join("\n\n");
    if (message) content.push({ type: "text", text: message });
    for (const image of attachments) content.push({ type: "image", mimeType: image.mimeType, data: image.data, uri: null });
    for (const path of mentioned) if (text.includes(`@${path}`)) content.push({ type: "file", path, name: basename(path) });
    setSending(true);
    try {
      await props.onSubmit(content, mode);
      actions.updateDraft(props.draftKey, (current) => {
        const keptAttachments = current.attachments.filter((attachment) => !attachments.includes(attachment));
        const keptReviews = current.reviews.filter((note) => !reviews.includes(note));
        const keptReplies = current.replies.filter((reply) => !replies.includes(reply));
        if (current.text === text) {
          if (voiceCaretRef.current?.draftKey === props.draftKey) {
            voiceCaretRef.current = { draftKey: props.draftKey, start: 0, end: 0 };
          }
          return { text: "", attachments: keptAttachments, mentioned: [], reviews: keptReviews, replies: keptReplies };
        }
        if (text && current.text.startsWith(text)) {
          const remainder = current.text.slice(text.length).replace(/^\s+/, "");
          const removed = current.text.length - remainder.length;
          if (voiceCaretRef.current?.draftKey === props.draftKey) {
            const start = Math.max(0, voiceCaretRef.current.start - removed);
            const end = Math.max(start, voiceCaretRef.current.end - removed);
            voiceCaretRef.current = { draftKey: props.draftKey, start, end };
          }
          return { text: remainder, attachments: keptAttachments, mentioned: [], reviews: keptReviews, replies: keptReplies };
        }
        return { ...current, attachments: keptAttachments, reviews: keptReviews, replies: keptReplies };
      });
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setSending(false);
    }
  };

  const steerQueued = async (queueId: string) => {
    if (!props.onSteerQueued || steeringQueued || editingQueued) return;
    const stops = !!props.running && !canSteer;
    if (stops && !window.confirm(t("composer.confirmStopAndSend"))) return;
    setSteeringQueued(queueId);
    try {
      await props.onSteerQueued(queueId, stops);
    } finally {
      setSteeringQueued(null);
    }
  };

  const editQueued = async (entry: QueuedMessage) => {
    if (!props.onEditQueued || props.readOnly || steeringQueued || editingQueued || sending) return;
    setEditingQueued(entry.id);
    try {
      if (!await props.onEditQueued(entry)) return;
      setTrigger(null);
      requestAnimationFrame(() => {
        const area = textareaRef.current;
        if (area?.dataset.composer !== props.draftKey) return;
        area.focus();
        area.setSelectionRange(area.value.length, area.value.length);
      });
    } finally {
      setEditingQueued(null);
    }
  };

  const { primary, extra } = useMemo(() => partitionOptions(props.wordsOnly ? [] : props.options), [props.options, props.wordsOnly]);
  const showStop = !!props.running && !!props.onStop;
  const contextUsed = props.usage?.lastTurn?.contextUsed ?? props.usage?.lastTurn?.input ?? null;
  const contextWindow = props.usage?.lastTurn?.contextWindow ?? props.usage?.total?.contextWindow ?? null;
  const showContext = usePrefs((s) => s.composerShowContext);
  const showLimits = usePrefs((s) => s.composerShowLimits);
  const limits = useMemo(() => rateLimitSource(props.usage, props.agent), [props.usage, props.agent]);
  const contextVisible = showContext && !!contextUsed && contextUsed > 0 && !!contextWindow && contextWindow > 0;
  const limitsVisible = showLimits && limits.limits.length > 0;
  const speed = props.usage?.outputSpeed && outputRate(props.usage.outputSpeed) !== null ? props.usage.outputSpeed : undefined;
  const canMention = (Boolean(props.cwd) || calls === "allowed") && !props.readOnly && !props.wordsOnly;
  const canCommand = !props.readOnly && !props.wordsOnly && (props.commands.length > 0 || canTarget);

  // Without a turn the messages wait for the user, as after a stop.
  const deliverQueued = !props.running ? "composer.send" : canSteer ? "composer.steer" : "composer.stopAndSend";
  const queuedPreview = (content: ContentBlock[]) => {
    const text = content
      .map((block) => (block.type === "text" ? block.text : block.type === "image" ? `[${t("item.image")}]` : `@${block.name ?? block.path}`))
      .join(" ")
      .replace(/\s+/g, " ")
      .trim();
    return text || "…";
  };

  return (
    <div className="mx-auto w-full max-w-(--chat-content-max-width)">
      {unconfirmed && hasContent && !props.readOnly ? (
        <div
          role="alert"
          className="mb-1.5 flex flex-wrap items-center gap-2 rounded-lg border border-warning/40 bg-warning-surface/70 px-2.5 py-1.5 text-xs text-foreground"
        >
          <AlertTriangleIcon className="size-3.5 shrink-0 text-warning-foreground" />
          <span className="min-w-0 flex-1">{t("composer.deliveryUnknown")}</span>
          <button
            type="button"
            disabled={sending || !!props.sendBlocked}
            onClick={() => {
              actions.confirmVerbatimResend(props.draftKey);
              void submit();
            }}
            className="shrink-0 cursor-pointer rounded-md border border-border/80 bg-background/80 px-2 py-0.5 font-medium text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
          >
            {t("composer.resendAnyway")}
          </button>
          <button
            type="button"
            aria-label={t("common.close")}
            onClick={() => actions.dismissUnconfirmedDraft(props.draftKey)}
            className="inline-flex size-4 shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
          >
            <XIcon className="size-3" />
          </button>
        </div>
      ) : null}
      {props.queue && props.queue.length > 0 ? (
        <div className="mb-1.5 flex flex-col gap-1 px-1">
          {props.queue.map((entry) => (
            <div
              key={entry.id}
              className="flex items-center gap-2 rounded-lg border border-border/70 bg-card/75 px-2.5 py-1 text-xs text-muted-foreground"
            >
              <span className="shrink-0 font-medium text-foreground/80">{t("composer.queued")}</span>
              <span className="min-w-0 flex-1 truncate">{queuedPreview(entry.content)}</span>
              {props.onSteerQueued ? (
                <Tip label={t(deliverQueued)}>
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={t(deliverQueued)}
                    disabled={steeringQueued !== null || editingQueued !== null}
                    onClick={() => void steerQueued(entry.id)}
                  >
                    {steeringQueued === entry.id ? <Spinner className="size-3.5" /> : <ArrowUpIcon />}
                  </Button>
                </Tip>
              ) : null}
              {props.onEditQueued ? (
                <Tip label={t("composer.editQueued")}>
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={t("composer.editQueued")}
                    disabled={props.readOnly || sending || steeringQueued !== null || editingQueued !== null}
                    onClick={() => void editQueued(entry)}
                  >
                    {editingQueued === entry.id ? <Spinner className="size-3.5" /> : <PencilIcon />}
                  </Button>
                </Tip>
              ) : null}
              {props.onCancelQueued ? (
                <Tip label={t("composer.cancelQueued")}>
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={t("composer.cancelQueued")}
                    disabled={steeringQueued === entry.id || editingQueued === entry.id}
                    onClick={() => props.onCancelQueued?.(entry.id)}
                  >
                    <XIcon />
                  </Button>
                </Tip>
              ) : null}
            </div>
          ))}
        </div>
      ) : null}
      <div
        className={cn(
          "composer-card @container relative isolate w-full",
          dragging && "ring-2 ring-primary/40",
        )}
        onDragOver={(event) => {
          if ([...event.dataTransfer.items].some((item) => item.kind === "file")) {
            event.preventDefault();
            setDragging(true);
          }
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(event) => {
          event.preventDefault();
          setDragging(false);
          void addFiles(event.dataTransfer.files);
        }}
      >
        {trigger && (trigger.call ? callOpen : suggestions.length > 0 || trigger.kind === "mention" || targetError) ? (
          <div className={cn("dropdown-glass absolute inset-x-0 bottom-full z-20 mb-2 overflow-hidden rounded-xl shadow-[0_16px_40px_-18px_rgb(0_0_0/55%)]", trigger.call && "max-w-[420px]")}>
            {targetError ? <p role="status" className="px-3 py-2 text-xs text-warning-foreground">
              {targetError instanceof RpcFailure && targetError.code === "not_resumable"
                ? t("composer.skillsUnsupported")
                : t("composer.skillsLoadFailed", { detail: errorMessage(targetError) })}
            </p> : null}
            {callsOff ? <div className="border-b">{allowCalls}</div> : null}
            {call && callOpen ? (
              <div ref={panelRef}>
                <CallPanel call={call} agent={agents.find((agent) => agent.id === call.agentId)} offer={offer} models={models} row={row}
                  search={search} onSearch={(text) => { setSearch(text); setHighlightKey(null); }}
                  onSearchKey={(event) => {
                    if (event.key === "Escape") {
                      event.preventDefault();
                      setSearch("");
                      textareaRef.current?.focus();
                    } else if (!event.nativeEvent.isComposing && panelKey(event, true)) event.preventDefault();
                  }}
                  onModel={chooseModel} onEffort={chooseEffort} onBack={() => replaceCall("@")}
                  onClose={() => { closeTrigger(); textareaRef.current?.focus(); }} />
              </div>
            ) : null}
            <div ref={listRef} className={cn("max-h-64 overflow-y-auto p-1", call && "hidden")} role="listbox">
              {suggestions.length === 0 ? (
                trigger.kind === "mention" ? <>
                  <div className="px-2 pt-1 pb-1 text-xs font-medium text-muted-foreground">{t("composer.files")}</div>
                  <div className="px-2 py-1.5 text-sm text-muted-foreground">{t("composer.noFiles")}</div>
                </> : null
              ) : (
                suggestions.map((suggestion, index) => (
                  <Fragment key={suggestion.key}>
                    {index === 0 || suggestions[index - 1]!.kind !== suggestion.kind ? (
                      <div role="presentation" className={cn("flex gap-2 px-2 pb-1 text-xs font-medium text-muted-foreground", index === 0 ? "pt-1" : "pt-2")}>
                        <span className="shrink-0">
                          {t(suggestion.kind === "agent" ? "settings.agents" : suggestion.kind === "command" ? "composer.commands" : suggestion.kind === "skill" ? "composer.skills" : "composer.files")}
                        </span>
                        {suggestion.kind === "agent" ? <span className="min-w-0 truncate font-normal">{t("composer.agentsHint")}</span> : null}
                      </div>
                    ) : null}
                    <button
                      type="button"
                      role="option"
                      aria-selected={index === highlight}
                      onMouseDown={(event) => event.preventDefault()}
                      onMouseEnter={() => setHighlightKey(suggestion.key)}
                      onClick={() => accept(index)}
                      className={cn("flex w-full min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm", index === highlight && "bg-accent")}
                    >
                      {suggestion.agentId ? (
                        <AgentIcon agentId={suggestion.agentId} className="size-3.5 shrink-0" />
                      ) : suggestion.kind === "command" ? (
                        <SlashIcon className="size-3.5 shrink-0 text-muted-foreground" />
                      ) : suggestion.kind === "skill" ? (
                        <SparklesIcon className="size-3.5 shrink-0 text-muted-foreground" />
                      ) : (
                        <FileIcon className="size-3.5 shrink-0 text-muted-foreground" />
                      )}
                      <span className={cn("shrink-0 font-medium", suggestion.kind === "command" && "font-mono text-[13px]")}>{suggestion.label}</span>
                      <span className="min-w-0 truncate text-xs text-muted-foreground">{suggestion.detail}</span>
                    </button>
                  </Fragment>
                ))
              )}
            </div>
          </div>
        ) : null}
        {attachments.length > 0 ? (
          <div className="flex flex-wrap gap-2 px-3 pt-3">
            {attachments.map((attachment) => (
              <div key={attachment.id} className="group/attachment relative">
                <img src={attachment.url} alt="" className="size-14 rounded-lg border object-cover" />
                <button
                  type="button"
                  aria-label={t("composer.removeAttachment")}
                  onClick={() => actions.updateDraft(props.draftKey, (current) => ({
                    ...current,
                    attachments: current.attachments.filter((item) => item.id !== attachment.id),
                  }))}
                  className="absolute -top-1.5 -right-1.5 flex size-5 items-center justify-center rounded-full border bg-popover text-muted-foreground shadow-sm hover:text-foreground"
                >
                  <XIcon className="size-3" />
                </button>
              </div>
            ))}
          </div>
        ) : null}
        <ComposerReplies draftKey={props.draftKey} replies={replies} />
        {reviews.length ? (
          <ul data-composer-reviews className="mx-3 mt-2 max-h-32 space-y-1 overflow-auto">
            {reviews.map((note) => (
              <li key={note.id} className="flex items-start gap-2 rounded-md border bg-muted/40 px-2 py-1.5 text-xs">
                <div className="min-w-0 flex-1">
                  <div className="truncate font-mono text-info-foreground" title={reviewLabel(note)}>{reviewLabel(note)}</div>
                  <div className="whitespace-pre-wrap break-words">{note.text}</div>
                </div>
                <Button type="button" size="icon-xs" variant="ghost" aria-label={t("composer.removeAttachment")}
                  onClick={() => actions.updateDraft(props.draftKey, (current) => ({
                    ...current, reviews: current.reviews.filter((entry) => entry.id !== note.id),
                  }))}><XIcon /></Button>
              </li>
            ))}
          </ul>
        ) : null}
        <div className="relative">
        <CallWashes text={draft} calls={calls === "allowed" ? found : []} area={textareaRef} />
        <textarea
          ref={textareaRef}
          data-composer={props.draftKey}
          data-codex-draft={codexDraft ? "" : undefined}
          value={draft}
          rows={1}
          disabled={props.readOnly}
          placeholder={props.placeholder}
          onChange={(event) => {
            const { value, selectionStart, selectionEnd } = event.currentTarget;
            voiceCaretRef.current = {
              draftKey: props.draftKey,
              start: selectionStart,
              end: selectionEnd,
            };
            setDraft(value);
            updateTrigger(value, selectionStart);
            if (codexDraft && value.length) warmCodexDraft(event.currentTarget);
          }}
          onSelect={(event) => {
            if (document.activeElement === event.currentTarget) {
              voiceCaretRef.current = {
                draftKey: props.draftKey,
                start: event.currentTarget.selectionStart,
                end: event.currentTarget.selectionEnd,
              };
            }
            updateTrigger(event.currentTarget.value, event.currentTarget.selectionStart);
          }}
          onBlur={(event) => {
            voiceCaretRef.current = {
              draftKey: props.draftKey,
              start: event.currentTarget.selectionStart,
              end: event.currentTarget.selectionEnd,
            };
            // The field that searches the models is a part of the message.
            if (panelRef.current?.contains(event.relatedTarget)) return;
            setTimeout(() => setTrigger(null), 120);
          }}
          onPaste={(event) => {
            const data = event.clipboardData;
            const fromFiles = [...data.files];
            const files =
              fromFiles.length > 0
                ? fromFiles
                : [...data.items]
                    .map((item) => (item.kind === "file" ? item.getAsFile() : null))
                    .filter((file): file is File => file !== null);
            if (files.length > 0) {
              event.preventDefault();
              void addFiles(files);
            }
          }}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || event.keyCode === 229) return;
            if (event.key === "Enter" && window.matchMedia("(pointer: coarse)").matches) return;
            if (panelKey(event, false)) {
              event.preventDefault();
              return;
            }
            if (trigger && suggestions.length > 0) {
              if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                event.preventDefault();
                const delta = event.key === "ArrowDown" ? 1 : -1;
                setHighlightKey(suggestions[(highlight + delta + suggestions.length) % suggestions.length]!.key);
                return;
              }
              if (event.key === "Enter" || event.key === "Tab") {
                event.preventDefault();
                accept(highlight);
                return;
              }
            }
            if (event.key === "Escape" && trigger) {
              event.preventDefault();
              closeTrigger();
              return;
            }
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              const alternate = (event.ctrlKey || event.metaKey) ? alternateSendMode : null;
              void submit(alternate ?? defaultSendMode);
            }
          }}
          className="relative block max-h-[calc(var(--arco-viewport-height,100dvh)*0.4)] min-h-[3.25rem] w-full resize-none bg-transparent px-4 pt-3.5 pb-1 text-base leading-relaxed text-foreground outline-none placeholder:text-placeholder disabled:cursor-not-allowed sm:text-sm"
        />
        </div>
        {calls === "allowed" ? <AgentTags callees={callees} own={agentId} calls={found} onCall={callAgent} />
          : calls === "off" && found.length > 0 ? <div className="px-1">{allowCalls}</div> : null}
        <div className="flex items-end gap-1.5 px-2 pt-1 pb-2">
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-0.5 gap-y-1">
            {props.wordsOnly ? null : <Menu>
              <Tip label={t("composer.add")}>
                <MenuTrigger disabled={props.readOnly} className={cn(composerControlClass, "size-8 justify-center rounded-full bg-foreground/[0.045] p-0")} aria-label={t("composer.add")}>
                  <PlusIcon />
                </MenuTrigger>
              </Tip>
              <MenuPopup side="top" align="start" className="w-56" finalFocus={textareaRef}>
                <MenuItem disabled={props.readOnly} onClick={attach}>
                  <PaperclipIcon />
                  <span className="flex min-w-0 flex-col">
                    <span className="truncate">{t("composer.attach")}</span>
                    {!props.imageInput ? <MenuItemHint>{t("composer.noImages", { agent: props.agentName })}</MenuItemHint> : null}
                  </span>
                </MenuItem>
                {canMention ? (
                  <MenuItem onClick={startMention}>
                    <FileIcon />
                    <span className="min-w-0 flex-1 truncate">{t(calls === "allowed" ? "composer.mention" : "composer.mentionFile")}</span>
                    <kbd className="font-mono text-xs text-muted-foreground">@</kbd>
                  </MenuItem>
                ) : null}
                {canCommand ? (
                  <MenuItem onClick={startCommand}>
                    <SlashIcon />
                    <span className="min-w-0 flex-1 truncate">{t("composer.slashCommand")}</span>
                    <kbd className="font-mono text-xs text-muted-foreground">/</kbd>
                  </MenuItem>
                ) : null}
              </MenuPopup>
            </Menu>}
            {props.leading}
            {!props.alone && !props.wordsOnly && !props.readOnly && props.cwd &&
              <WorkflowPicker key={props.draftKey + "\n" + props.cwd} cwd={props.cwd} draftKey={props.draftKey} />}
            {primary.map((option) => (
              <OptionPicker
                key={option.id}
                option={option}
                defaultValue={props.defaultOptions?.[option.id]}
                compact={option.category !== "model"}
                disabled={props.readOnly || props.changingOption}
                onChange={(value) => props.onOptionChange(option.id, value)}
              />
            ))}
            {extra.length > 0 ? (
              <Popover>
                <Tip label={t("composer.moreOptions")}>
                  <PopoverTrigger disabled={props.readOnly} className={cn(composerControlClass, "px-1.5")} aria-label={t("composer.moreOptions")}>
                    <SlidersHorizontalIcon />
                  </PopoverTrigger>
                </Tip>
                <PopoverPopup side="top" align="start" className="w-80 p-1.5">
                  {extra.map((option) => localizeOption(option, t)).map((option) => (
                    <div key={option.id} className="flex min-w-0 items-center justify-between gap-3 rounded-md ps-2">
                      <span className="min-w-0 truncate text-sm text-muted-foreground" title={option.description ?? option.name}>
                        {option.name}
                      </span>
                      <OptionPicker
                        option={option}
                        defaultValue={props.defaultOptions?.[option.id]}
                        disabled={props.readOnly || props.changingOption}
                        onChange={(value) => props.onOptionChange(option.id, value)}
                      />
                    </div>
                  ))}
                </PopoverPopup>
              </Popover>
            ) : null}
          </div>
          <input
            ref={fileInputRef}
            type="file"
            multiple
            hidden
            onChange={(event) => {
              if (event.target.files) void addFiles(event.target.files);
              event.target.value = "";
            }}
          />
          <div className="flex shrink-0 items-center gap-1.5">
            {!props.readOnly && window.isSecureContext ? <VoiceButton disabled={sending} onTranscript={insertTranscript} /> : null}
            {showStop ? (
              <Tip label={t("composer.stop")}>
                <button
                  type="button"
                  aria-label={t("composer.stop")}
                  onClick={props.onStop}
                  className="flex size-9 shrink-0 cursor-pointer items-center justify-center rounded-full bg-destructive/90 text-white shadow-xs shadow-destructive/24 inset-shadow-[0_1px_rgb(255_255_255/16%)] transition-colors hover:bg-destructive sm:size-8"
                >
                  <StopMark />
                </button>
              </Tip>
            ) : null}
            {!showStop || hasContent || props.answered ? (
              <ComposerSendButton running={props.running} defaultMode={defaultSendMode} alternateMode={alternateSendMode} disabled={!canSend}
                sending={sending} blocked={props.sendBlocked} textarea={textareaRef} onSend={(mode) => void submit(mode)} />
            ) : null}
          </div>
        </div>
      </div>
      {props.below || contextVisible || limitsVisible || speed ? (
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 px-1 pt-1.5 text-muted-foreground">
          <div className="flex min-w-0 items-center gap-1">{props.below}</div>
          {contextVisible || limitsVisible || speed ? (
            <div className="ms-auto flex min-w-0 items-center gap-0.5">
              {contextVisible ? <ContextMeter used={contextUsed!} window={contextWindow!} /> : null}
              {speed ? <OutputSpeedMeter speed={speed} /> : null}
              {limitsVisible ? <RateLimitBadge source={limits} /> : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function OutputSpeedMeter({ speed }: { speed: NonNullable<ThreadUsage["outputSpeed"]> }) {
  const hintId = useId();
  const t = useT();
  const lang = useLang();
  const numeric = outputRate(speed);
  if (numeric === null) return null;
  const rate = numeric.toLocaleString(htmlLangTag(lang), { maximumFractionDigits: 1 });
  const rateLabel = `${speed.approximate ? "≈" : ""}${rate} tok/s`;
  const label = speed.basis === "turnAverage" ? t("composer.speedAverage", { value: rateLabel }) : rateLabel;
  const hint = t(outputSpeedHint(speed));
  return (
    <>
      <Tip label={hint}>
        <span role="img" tabIndex={0} aria-label={label} aria-describedby={hintId} className={usageChipClass}>
          <GaugeIcon className="size-3.5 shrink-0" aria-hidden />
          <span className="whitespace-nowrap tabular-nums">{label}</span>
        </span>
      </Tip>
      <span id={hintId} className="sr-only">{hint}</span>
    </>
  );
}

function ContextMeter({ used, window }: { used: number; window: number }) {
  const t = useT();
  const ratio = Math.min(1, used / window);
  const percent = Math.round(ratio * 100);
  const tone: UsageTone = percent >= 90 ? "error" : percent >= 80 ? "warning" : null;
  const radius = 6;
  const circumference = 2 * Math.PI * radius;
  const summary = t("composer.contextUsed", { n: percent });
  const details = (
    <div className="flex flex-col gap-0.5">
      <span className="text-foreground">{summary}</span>
      <span className="text-muted-foreground tabular-nums">
        {t("composer.contextTokens", { used: formatTokens(used), window: formatTokens(window) })}
      </span>
    </div>
  );
  return (
    <Tip label={details}>
      <span role="img" tabIndex={0} aria-label={summary} className={usageChipClass}>
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden className="shrink-0 -rotate-90">
          <circle cx="8" cy="8" r={radius} fill="none" strokeWidth="2.25" className="stroke-muted-foreground/30 dark:stroke-muted-foreground/20" />
          {ratio > 0 ? (
            <circle
              cx="8"
              cy="8"
              r={radius}
              fill="none"
              strokeWidth="2.25"
              strokeLinecap="round"
              strokeDasharray={circumference}
              strokeDashoffset={circumference * (1 - ratio)}
              className={tone === "error" ? "stroke-error" : tone === "warning" ? "stroke-warning" : "stroke-muted-foreground"}
            />
          ) : null}
        </svg>
        <span className="text-muted-foreground">{t("composer.contextShort")}</span>
        <span className={usageValueClass(tone)}>{percent}%</span>
      </span>
    </Tip>
  );
}
