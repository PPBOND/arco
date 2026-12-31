import { useLayoutEffect, useMemo, useRef, useState } from "react";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowStepState } from "~/api/bindings/WorkflowStepState";
import { AgentIcon } from "~/components/AgentIcon";
import { MAX_SEND_BACK_LIMIT } from "~/api/protocol";
import { useStore } from "~/state/store";
import { ArrowDownIcon, CheckIcon, GitBranchIcon, HandIcon, MinusIcon, PlayIcon, PlusIcon, XIcon } from "~/components/icons";
import { useT, type MessageKey } from "~/i18n";
import { harnessOf } from "~/lib/agents";
import { cn } from "~/lib/utils";
import { backPath, forwardPath, layoutSteps, TOP } from "./layout";
import "./workflow.css";

const STATUS_TONE: Record<string, string> = {
  running: "bg-info/12 text-info-foreground",
  queued: "bg-info/12 text-info-foreground",
  awaiting_input: "bg-warning/14 text-warning-foreground",
  awaiting_decision: "bg-warning/14 text-warning-foreground",
  awaiting_fix: "bg-warning/14 text-warning-foreground",
  rejected: "bg-destructive/10 text-destructive-foreground",
  needs_attention: "bg-destructive/10 text-destructive-foreground",
  done: "bg-success/12 text-success-foreground",
  stopped: "bg-muted text-muted-foreground",
};

const CARD_TONE: Record<string, string> = {
  running: "border-info/60 ring-4 ring-info/10",
  queued: "border-info/60",
  awaiting_input: "border-warning/70 ring-4 ring-warning/10",
  awaiting_decision: "border-warning/70 ring-4 ring-warning/10",
  awaiting_fix: "border-warning/60",
  rejected: "border-destructive/70",
  needs_attention: "border-destructive/70 ring-4 ring-destructive/10",
  done: "border-foreground/10",
  stopped: "opacity-75",
};

/** The model and effort values a step chose, for its card. */
export function optionLabels(step: WorkflowStep) {
  const entries = Object.entries(step.options);
  const model = step.options.model ?? entries.find(([id]) => /model/i.test(id))?.[1];
  const effort = entries.find(([id]) => /effort|reason|thought|think/i.test(id))?.[1];
  const title = (word: string) => word.charAt(0).toUpperCase() + word.slice(1);
  const label = model || step.agentId || "";
  const pretty = /^(gpt-|claude-)/i.test(label)
    ? label.split("-").map(title).join(" ").replace(/^Gpt /i, "GPT-")
    : /^(opus|sonnet|haiku)$/.test(label) ? "Claude " + title(label) : title(label);
  return { model: pretty, effort: effort && title(effort) };
}

export function WorkflowMark({ agent }: { agent: string | null }) {
  const harness = agent && harnessOf(agent);
  return (
    <span className={cn("flex size-[26px] shrink-0 items-center justify-center rounded-lg border border-foreground/5 bg-card shadow-xs",
      harness === "codex" && "text-[#10a37f]", harness === "claude" && "text-[#d96743]", !agent && "bg-orange-400 text-white")}>
      {agent ? <AgentIcon agentId={agent} className="size-[17px]" /> : <HandIcon className="size-4" />}
    </span>
  );
}

/** Dots for small limits, a ring above five; the count is always written out. */
function UsedMeter({ used, limit }: { used: number; limit: number }) {
  if (limit > 5) {
    const r = 5;
    const c = 2 * Math.PI * r;
    return (
      <svg viewBox="0 0 14 14" className="size-3.5 -rotate-90">
        <circle cx="7" cy="7" r={r} className="fill-none stroke-destructive/25" strokeWidth="2.2" />
        {used > 0 ? (
          <circle cx="7" cy="7" r={r} className="fill-none stroke-destructive" strokeWidth="2.2" strokeLinecap="round"
            strokeDasharray={`${(Math.min(used, limit) / limit) * c} ${c}`} />
        ) : null}
      </svg>
    );
  }
  return (
    <span className="flex items-center gap-0.5">
      {Array.from({ length: limit }, (_, index) => (
        <span key={index} className={cn("size-1.5 rounded-full border border-destructive/60", index < used && "bg-destructive border-destructive")} />
      ))}
    </span>
  );
}

type Port = { id: string; back: boolean };

type ApplyLimit = (id: string, value: number) => void | Promise<WorkflowRun | null>;

function LimitInput({ step, run, used, apply, close }: {
  step: WorkflowStep; run?: WorkflowRun; used: number; apply: ApplyLimit; close: () => void;
}) {
  const t = useT();
  const [draft, setDraft] = useState(String(step.sendBackLimit));
  const [pending, setPending] = useState(false);
  const online = useStore((s) => s.connection === "open");
  const min = run?.steps.find((s) => s.stepId === step.id)?.sendBackUsed ?? 0;
  const paused = run?.attention.some((a) => a.stepId === step.id && a.remedy === "raise_limit");
  const value = Number(draft);
  const valid = /^\d+$/.test(draft) && value >= min && value <= MAX_SEND_BACK_LIMIT;
  const disabled = pending || !valid || (!!run && !online);
  const hint = run && !online ? t("native.reconnecting") : `${min} – ${MAX_SEND_BACK_LIMIT}`;
  return (
    <form className={cn("flex h-8 items-center gap-1 rounded-full border bg-popover ps-2 pe-1 text-xs tabular-nums shadow-md",
        valid ? "border-primary/50 ring-2 ring-primary/10" : "border-destructive")}
      onBlur={(e) => { if (!pending && !e.currentTarget.contains(e.relatedTarget)) close(); }}
      onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); close(); } }}
      onSubmit={async (e) => {
        e.preventDefault();
        if (disabled) return;
        if (value !== step.sendBackLimit) {
          setPending(true);
          const result = await apply(step.id, value);
          setPending(false);
          if (result === null) return;
        }
        close();
      }}>
      <span className="size-4 rounded-full bg-destructive/10 text-destructive"><PortIcon kind="back" /></span>
      <span className="text-muted-foreground">{used} /</span>
      <input autoFocus inputMode="numeric" autoComplete="off" value={draft} readOnly={pending}
        aria-label={t("workflow.sendBackLimit")} aria-invalid={!valid} title={hint}
        className="w-10 bg-transparent text-center text-sm font-semibold tabular-nums outline-none"
        onFocus={(e) => e.currentTarget.select()} onChange={(e) => setDraft(e.target.value)} />
      <button type="submit" disabled={disabled} aria-label={t("common.confirm")} title={paused ? t("workflow.limitPaused") : t("common.confirm")}
        onMouseDown={(e) => e.preventDefault()}
        className="grid size-6 cursor-pointer place-items-center rounded-full bg-primary text-primary-foreground disabled:cursor-default disabled:opacity-40">
        <CheckIcon className="size-3.5" />
      </button>
      {(!valid || (!!run && !online)) && <span role="alert" className="absolute top-full left-1/2 mt-1 -translate-x-1/2 rounded-md bg-popover px-2 text-[11px] whitespace-nowrap text-destructive-foreground shadow-sm">{hint}</span>}
    </form>
  );
}
function PortIcon({ kind }: { kind: "next" | "back" | "add" }) {
  const path = kind === "next" ? "M12 6.5v11m-4.4-4.4 4.4 4.4 4.4-4.4"
    : kind === "add" ? "M6.5 12h11M12 6.5v11"
    : "M10 6.5 6.5 10 10 13.5M6.5 10h7.25a3.75 3.75 0 0 1 0 7.5H9";
  return <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" width="100%" height="100%"
    stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round"><path d={path} /></svg>;
}
type Drag = { id: string; kind: "move" | "next" | "back"; x: number; y: number; pointer: number };

export function WorkflowCanvas({
  steps,
  run,
  selectedId,
  onSelect,
  onLimit,
  edit,
  renderExtra,
  optional,
}: {
  steps: WorkflowStep[];
  run?: WorkflowRun;
  /** Steps that run only when a team's coordinator selects them. */
  optional?: ReadonlySet<string>;
  selectedId: string | null;
  onSelect: (stepId: string) => void;
  onLimit: ApplyLimit;
  edit?: {
    addBeside: (id: string, left: boolean) => void;
    addAfter: (id: string) => void;
    remove: (id: string) => void;
    move: (id: string, x: number, y: number) => void;
    connect: (from: string, to: string, back: boolean) => void;
    open: (id: string, mode: "model" | "prompt") => void;
  };
  renderExtra?: (stepId: string) => React.ReactNode;
}) {
  const t = useT();
  const ended = run?.status === "done" || run?.status === "stopped";
  const [limitFor, setLimitFor] = useState<string | null>(null);
  const host = useRef<HTMLDivElement>(null);
  const [available, setAvailable] = useState(0);
  const [manualZoom, setZoom] = useState<number | null>(null);
  useLayoutEffect(() => {
    const viewport = host.current!.parentElement!;
    const resize = () => setAvailable(viewport.clientWidth);
    const observer = new ResizeObserver(resize);
    observer.observe(viewport);
    resize();
    return () => observer.disconnect();
  }, []);
  const base = useMemo(() => {
    const expanded = run && new Set(run.steps.filter((s) => s.status === "needs_attention" || s.status === "awaiting_decision").map((s) => s.stepId));
    return layoutSteps(steps, available, expanded);
  }, [steps, run, available]);
  const zoom = manualZoom ?? Math.max(0.5, Math.min(1, available / (base.startX * 2)));
  useLayoutEffect(() => {
    const viewport = host.current!.parentElement!;
    viewport.scrollLeft = Math.max(0, base.startX * zoom - viewport.clientWidth / 2);
  }, [available, base.startX, zoom]);
  const [pick, setPick] = useState<Port | null>(null);
  // The editor also selects steps on load, insert and undo. Only explicit activation opens the bar.
  const [actionsFor, setActionsFor] = useState<string | null>(null);
  const activate = (id: string) => {
    if (edit) setActionsFor((current) => current === id && selectedId === id ? null : id);
    onSelect(id);
  };
  const focusedId = edit ? pick?.id ?? (selectedId === actionsFor ? selectedId : null) : selectedId;
  const drag = useRef<Drag | null>(null);
  const [preview, setPreview] = useState<Drag | null>(null);
  const suppressClick = useRef(false);
  const cancel = () => { drag.current = null; setPreview(null); setPick(null); };
  const point = (e: React.PointerEvent) => {
    const r = host.current!.getBoundingClientRect();
    return { x: (e.clientX - r.left) / zoom, y: (e.clientY - r.top) / zoom };
  };
  const begin = (e: React.PointerEvent<HTMLElement>, id: string, kind: Drag["kind"]) => {
    if (!edit || !e.isPrimary || e.button !== 0 || pick) return;
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { id, kind, ...point(e), pointer: e.pointerId };
  };
  const update = (e: React.PointerEvent, end: boolean) => {
    const d = drag.current;
    if (!edit || !d || d.pointer !== e.pointerId) return;
    const pos = point(e);
    const dx = pos.x - d.x, dy = pos.y - d.y;
    const box = base.boxes[d.id];
    if (!box || (!suppressClick.current && Math.hypot(dx, dy) < 4)) {
      if (end) cancel();
      return;
    }
    suppressClick.current = true;
    if (actionsFor) setActionsFor(null);
    const x = Math.max(40, Math.min(12000, box.x + dx));
    const y = Math.max(TOP, Math.min(16000, box.y + dy));
    if (!end) {
      setPreview({ ...d, ...(d.kind === "move" ? { x, y } : pos) });
      return;
    }
    cancel();
    if (d.kind === "move") {
      edit.move(d.id, x, y);
      onSelect(d.id);
    } else {
      const target = steps.find((s) => {
        const b = base.boxes[s.id]!;
        return pos.x >= b.x && pos.x <= b.x + b.w && pos.y >= b.y - 6 && pos.y <= b.y + b.h;
      });
      if (target) edit.connect(d.id, target.id, d.kind === "back");
    }
  };
  let layout = base;
  let line: string | undefined;
  if (preview && base.boxes[preview.id]) {
    const { id, x, y, kind } = preview;
    const b = base.boxes[id]!;
    if (kind === "move") {
      layout = { ...base, boxes: { ...base.boxes, [id]: { ...b, x, y, cx: x + b.w / 2, cy: y + b.h / 2 } } };
    } else {
      const bend = Math.max(b.x + b.w, x) + 48;
      const mid = (b.y + b.h + y) / 2;
      line = kind === "back"
        ? `M ${b.x + b.w} ${b.cy + 12} C ${bend} ${b.cy + 12}, ${bend} ${y}, ${x} ${y}`
        : `M ${b.cx} ${b.y + b.h} C ${b.cx} ${mid}, ${x} ${mid}, ${x} ${y}`;
    }
  }
  const states = useMemo(() => new Map((run?.steps ?? []).map((s) => [s.stepId, s])), [run]);
  const status = (id: string) => states.get(id)?.status;

  const backs: { from: WorkflowStep; to: string; lane: number }[] = [];
  const lanes = { left: 0, right: 0 };
  for (const step of steps) {
    for (const target of step.sendBack) {
      const from = layout.boxes[step.id];
      const to = layout.boxes[target];
      if (!from || !to) continue;
      const side = (from.cx + to.cx) / 2 < layout.width / 2 ? "left" : "right";
      backs.push({ from: step, to: target, lane: lanes[side]++ });
    }
  }

  return (
    <>
    {edit && <div className="sticky start-0 top-0 z-20 mx-auto flex min-h-8 w-fit max-w-full items-center justify-center gap-2 rounded-2xl border border-foreground/5 bg-popover/95 px-4 py-1 text-center text-xs text-muted-foreground shadow-xs" role="status">
      {pick ? <><strong className={pick.back ? "text-destructive-foreground" : "text-primary"}>{t(pick.back ? "workflow.pickBack" : "workflow.pickNext")}</strong>
        <button type="button" className="cursor-pointer underline" onClick={cancel}>{t("common.cancel")}</button></> : t("workflow.graphHint")}
    </div>}
    <div ref={host} className={cn("relative mx-auto", edit && "wf-edit")} style={{ width: layout.width, height: layout.height, zoom }}
      onPointerDownCapture={() => { suppressClick.current = false; }}
      onPointerMove={(e) => { if (drag.current) update(e, false); }}
      onPointerUp={(e) => { if (drag.current) update(e, true); }}
      onPointerCancel={cancel}
      onKeyDown={(e) => { if (e.key === "Escape") { cancel(); setActionsFor(null); } }}
      onClickCapture={(e) => {
        if (suppressClick.current && e.detail) { e.stopPropagation(); e.preventDefault(); return; }
        const element = e.target as HTMLElement;
        if (actionsFor && !element.closest("[data-workflow-step]")) setActionsFor(null);
        if (!edit || !pick) return;
        if ((e.target as HTMLElement).closest(".wf-insert,.wf-remove")) {
          cancel();
          return;
        }
        const target = (e.target as HTMLElement).closest<HTMLElement>("[data-workflow-step]")?.dataset.workflowStep;
        e.stopPropagation();
        cancel();
        if (target && target !== pick.id) edit.connect(pick.id, target, pick.back);
      }}>
      <div className="wf-origin" style={{ left: layout.startX }}><PlayIcon className="size-3 fill-current" />{t("workflow.start")}</div>
      <svg className="pointer-events-none absolute inset-0" width={layout.width} height={layout.height}>
        <defs>
          <marker id="wf-tip" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="5" markerHeight="5" orient="auto">
            <path d="M 1 2 L 8 5 L 1 8" className="fill-none stroke-muted-foreground/60" strokeWidth="1.8" strokeLinecap="round" />
          </marker>
          <marker id="wf-tip-back" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="5" markerHeight="5" orient="auto">
            <path d="M 1.5 2.2 L 7.8 5 L 1.5 7.8" className="fill-none stroke-destructive" strokeWidth="1.8" strokeLinecap="round" />
          </marker>
        </defs>
        {layout.roots.map((id) => {
          const box = layout.boxes[id]!;
          return <path key={id} d={`M ${layout.startX} 45 C ${layout.startX} 70, ${box.cx} 58, ${box.cx} ${box.y - 4}`}
            className="fill-none stroke-muted-foreground/35" markerEnd="url(#wf-tip)" strokeWidth={1.6} />;
        })}
        {line && <path d={line} strokeDasharray="5 4" strokeWidth={2} className={cn("fill-none", preview?.kind === "back" ? "stroke-destructive" : "stroke-primary")} />}
        {steps.flatMap((step) =>
          step.next.map((next) => {
            const from = layout.boxes[step.id];
            const to = layout.boxes[next];
            if (!from || !to) return null;
            const done = status(step.id) === "done";
            return (
              <path key={`${step.id}>${next}`} d={forwardPath(from, to)} markerEnd="url(#wf-tip)"
                className={cn("fill-none", done ? "stroke-success/70" : "stroke-muted-foreground/35")} strokeWidth={done ? 2 : 1.6} />
            );
          }),
        )}
        {backs.map(({ from, to, lane }) => {
          const path = backPath(layout.boxes[from.id]!, layout.boxes[to]!, layout, lane);
          const focused = focusedId === from.id || focusedId === to;
          return (
            <path key={`${from.id}<${to}`} d={path.d} markerEnd="url(#wf-tip-back)" strokeDasharray="5 5"
              className={cn("fill-none stroke-destructive", focused ? "opacity-90" : "opacity-45")} strokeWidth={focused ? 2 : 1.5} />
          );
        })}
      </svg>

      {backs.map(({ from, to, lane }) => {
        const path = backPath(layout.boxes[from.id]!, layout.boxes[to]!, layout, lane);
        const used = run?.team?.mode === "custom"
          ? states.get(from.id)?.sendBackUsed ?? 0
          : run?.sendBacks[`${from.id}>${to}`] ?? 0;
        const key = `badge-${from.id}<${to}`;
        const style = { left: path.badgeX, top: path.badgeY };
        if (!ended && limitFor === key) return (
          <div key={key} style={style} className={cn("absolute z-20 -translate-y-1/2", path.left && "-translate-x-full")}>
            <LimitInput step={from} run={run} used={used} apply={onLimit}
              close={() => setLimitFor((current) => current === key ? null : current)} />
          </div>
        );
        return (
          <button
            key={key}
            type="button"
            disabled={ended}
            title={ended ? undefined : t("workflow.backBadgeTitle", { used, limit: from.sendBackLimit })}
            onClick={(event) => {
              event.stopPropagation();
              setLimitFor(key);
            }}
            className={cn(
              "absolute z-10 flex h-6 -translate-y-1/2 items-center gap-1 rounded-full border border-foreground/10 bg-popover px-1.5 text-[11px] font-medium shadow-sm enabled:cursor-pointer enabled:hover:border-destructive/60",
              path.left ? "-translate-x-full" : "",
            )}
            style={style}
          >
            <span className="grid size-4 shrink-0 place-items-center rounded-full bg-destructive/10 text-destructive"><PortIcon kind="back" /></span>
            {t("workflow.back")}
            <UsedMeter used={used} limit={from.sendBackLimit} />
            <span className={cn("tabular-nums", used ? "font-semibold text-destructive-foreground" : "text-muted-foreground")}>
              {used}/{from.sendBackLimit}
            </span>
          </button>
        );
      })}

      {steps.map((step) => {
        const box = layout.boxes[step.id]!;
        const state: WorkflowStepState | undefined = states.get(step.id);
        const { model, effort } = optionLabels(step);
        return (
          <div
            key={step.id}
            data-workflow-step={step.id}
            role="button"
            tabIndex={0}
            onPointerDown={(e) => { if (!(e.target as HTMLElement).closest("button")) begin(e, step.id, "move"); }}
            onClick={() => activate(step.id)}
            onKeyDown={(event) => {
              if (event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) {
                event.preventDefault();
                if (pick && edit) { edit.connect(pick.id, step.id, pick.back); cancel(); }
                else activate(step.id);
              }
            }}
            className={cn(
              "wf-node group absolute flex cursor-pointer flex-col gap-2 rounded-[22px] border border-foreground/10 bg-card px-4 py-3.5 text-start transition-shadow outline-none focus-visible:ring-4 focus-visible:ring-primary/25",
              step.kind === "human" && "wf-human",
              optional?.has(step.id) && "wf-optional",
              state && CARD_TONE[state.status],
              (focusedId === step.id || preview?.id === step.id) && "wf-selected",
              preview?.id === step.id && "z-10",
            )}
            style={{ left: box.x, top: box.y, width: box.w, height: box.h }}
          >
            <span className="wf-port -top-1" />
            {!edit && step.next.length ? <span className="wf-port -bottom-1" /> : null}
            <div className={cn("flex items-center gap-2", edit && "pe-6")}>
              <span className="min-w-0 flex-1 truncate text-sm font-semibold">{step.title}</span>
              {optional?.has(step.id) ? <span className="shrink-0 rounded-full border border-dashed border-foreground/20 px-2 py-0.5 text-[11px] font-medium text-muted-foreground">{t("team.ifSelected")}</span> : null}
              {state?.cwd ? (
                <span title={state.cwd} className="flex items-center gap-0.5 rounded bg-muted px-1 text-[10px] text-muted-foreground">
                  <GitBranchIcon className="size-3" />
                  worktree
                </span>
              ) : null}
              {state && state.status !== "pending" ? (
                <span className={cn("shrink-0 rounded-full px-2 py-0.5 text-[11px] font-semibold", STATUS_TONE[state.status])}>
                  {t(`workflow.status.${state.status}` as MessageKey)}
                </span>
              ) : null}
            </div>
            <div className="relative flex h-[41px] shrink-0 items-center gap-2 rounded-xl border border-foreground/7 bg-[var(--wf-well)] px-2">
              {edit && <button type="button" className="wf-inline" aria-label={t("workflow.properties")}
                onPointerDown={(e) => begin(e, step.id, "move")}
                onClick={(e) => { e.stopPropagation(); setActionsFor(null); edit.open(step.id, "model"); }} />}
              <WorkflowMark agent={step.kind === "human" ? null : step.agentId ?? "bot"} />
              <span className="min-w-0 flex-1 truncate text-[13px] font-semibold">
                {step.kind === "human" ? t("workflow.humanStep") : (model || step.agentId || t("workflow.chooseModel"))}
              </span>
              {step.kind === "human" || effort ? <span className="rounded-full border border-foreground/7 bg-popover px-2 py-0.5 text-[11px] font-semibold text-muted-foreground">{step.kind === "human" ? t("common.confirm") : effort}</span> : null}
            </div>
            {edit ? <button type="button" className="min-h-6 cursor-text rounded text-start text-[12.5px] leading-[18px] text-muted-foreground hover:text-primary"
              onPointerDown={(e) => begin(e, step.id, "move")}
              onClick={(e) => { e.stopPropagation(); setActionsFor(null); edit.open(step.id, "prompt"); }}>
              <span className="line-clamp-2">{step.prompt || t(step.kind === "human" ? "workflow.question" : "workflow.task")}</span>
            </button> : <p className="line-clamp-2 text-[12.5px] leading-[18px] text-muted-foreground">{step.prompt}</p>}
            {state?.threadId ? (
              <div className="mt-auto flex items-center justify-between gap-2 border-t border-foreground/8 pt-2 text-[11px] text-muted-foreground">
                <span>{t("workflow.round", { n: state.rounds })}</span>
                {step.sendBack.length > 0 && <span className="min-w-0 truncate text-destructive-foreground">{t("workflow.sentBackCount", { used: state.sendBackUsed, limit: step.sendBackLimit })}</span>}
                <span className="shrink-0 font-medium text-primary">{t("drawer.child")} ›</span>
              </div>
            ) : step.sendBack.length ? (
              <div className="mt-auto flex justify-between gap-2 border-t border-foreground/8 pt-2 text-[11px] text-muted-foreground">
                <span className={cn(state?.sendBackUsed && "font-medium text-destructive-foreground")}>
                  {t("workflow.sentBackCount", { used: state?.sendBackUsed ?? 0, limit: step.sendBackLimit })}
                </span>
                <span className="truncate text-destructive-foreground">
                  {t("workflow.sendsBackTo", { n: step.sendBack.length })}
                </span>
              </div>
            ) : (
              <div className="mt-auto flex items-center gap-2 border-t border-foreground/8 pt-2 text-[11px] text-muted-foreground">
                {step.next.length > 1 ? <><GitBranchIcon className="size-3.5" />{t("workflow.parallel")}<span className="ms-auto">× {step.next.length}</span></>
                  : step.next.length ? <>
                    {edit ? <ArrowDownIcon className="size-3 shrink-0" /> : <span>{t("workflow.next")}</span>}
                    <span className={cn("truncate", !edit && "ms-auto")}>{steps.find((s) => s.id === step.next[0])?.title}</span>
                  </> : t("workflow.end")}
              </div>
            )}
            {renderExtra?.(step.id)}
            {edit && <>
              {[false, true].map((back) => {
                const label = t(back ? "workflow.pickBack" : "workflow.pickNext");
                return <button key={String(back)} type="button" title={label} aria-label={label + " · " + step.title}
                  className={cn("wf-handle", back ? "wf-return" : "wf-forward")}
                  aria-pressed={pick?.id === step.id && pick.back === back}
                  onPointerDown={(e) => begin(e, step.id, back ? "back" : "next")}
                  onClick={(e) => { e.stopPropagation(); setActionsFor(null); onSelect(step.id); setPick({ id: step.id, back }); }}>
                  <PortIcon kind={back ? "back" : "next"} />
                </button>;
              })}
              {focusedId === step.id && !pick && <>
                <div className="wf-insert-bar" role="group" aria-label={step.title} onClick={(e) => { e.stopPropagation(); setActionsFor(null); }}>
                  <button type="button" className="wf-insert" aria-label={t("workflow.beside") + " · " + step.title}
                    onClick={() => edit.addBeside(step.id, false)}>
                    <GitBranchIcon /><span>{t("workflow.beside")}</span>
                  </button>
                  <button type="button" className="wf-insert" aria-label={t("workflow.next") + " · " + step.title}
                    onClick={() => edit.addAfter(step.id)}>
                    <PlusIcon /><span>{t("workflow.next")}</span>
                  </button>
                </div>
                {[true, false].map((left) => <button key={String(left)} type="button" aria-label={t("workflow.addBeside")} title={t("workflow.addBeside")}
                  className={cn("wf-handle top-[22px]", left ? "-left-8" : "-right-8")}
                  onClick={(e) => { e.stopPropagation(); edit.addBeside(step.id, left); setActionsFor(null); }}><PortIcon kind="add" /></button>)}
              </>}
              <button type="button" className="wf-remove absolute top-2.5 right-3 grid size-6 cursor-pointer place-items-center rounded-full bg-foreground/5 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                aria-label={t("workflow.deleteStep") + " · " + step.title} title={t("workflow.deleteStep")}
                onClick={(e) => { e.stopPropagation(); edit.remove(step.id); setActionsFor(null); }}><XIcon className="size-3.5" /></button>
            </>}
          </div>
        );
      })}
    </div>

    <div className="wf-zoom" role="group" aria-label={t("native.uiZoom")}>
      <button type="button" aria-label={t("native.zoomOut")} disabled={zoom <= 0.5} onClick={() => setZoom(Math.max(0.5, zoom - 0.1))}><MinusIcon className="size-3.5" /></button>
      <button type="button" aria-label={t("native.fitImage")} title={t("native.fitImage")} onClick={() => setZoom(null)}>{Math.round(zoom * 100)}%</button>
      <button type="button" aria-label={t("native.zoomIn")} disabled={zoom >= 1.5} onClick={() => setZoom(Math.min(1.5, zoom + 0.1))}><PlusIcon className="size-3.5" /></button>
    </div>
    </>
  );
}
