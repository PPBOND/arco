import { useLayoutEffect, useMemo, useRef, useState } from "react";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowStepState } from "~/api/bindings/WorkflowStepState";
import { AgentIcon } from "~/components/AgentIcon";
import { GitBranchIcon, HandIcon, MinusIcon, PlayIcon, PlusIcon, Undo2Icon } from "~/components/icons";
import { useT, type MessageKey } from "~/i18n";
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
  return (
    <span className={cn("flex size-[26px] shrink-0 items-center justify-center rounded-lg border border-foreground/5 bg-card shadow-xs",
      agent === "codex" && "text-[#10a37f]", agent === "claude" && "text-[#d96743]", !agent && "bg-orange-400 text-white")}>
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

export function WorkflowCanvas({
  steps,
  run,
  selectedId,
  onSelect,
  onBadge,
  onAddBeside,
  renderExtra,
}: {
  steps: WorkflowStep[];
  run?: WorkflowRun;
  selectedId: string | null;
  onSelect: (stepId: string) => void;
  onBadge?: (stepId: string, anchor: HTMLElement) => void;
  /** Editing: add a step that runs beside this one. */
  onAddBeside?: (stepId: string) => void;
  renderExtra?: (stepId: string) => React.ReactNode;
}) {
  const t = useT();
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
  const layout = useMemo(() => {
    const expanded = new Set(run?.steps.filter((s) => s.status === "needs_attention" || s.status === "awaiting_decision").map((s) => s.stepId));
    return layoutSteps(steps, available, expanded);
  }, [steps, run, available]);
  const zoom = manualZoom ?? Math.max(0.5, Math.min(1, available / layout.width));
  useLayoutEffect(() => {
    const viewport = host.current!.parentElement!;
    viewport.scrollLeft = Math.max(0, (layout.width * zoom - viewport.clientWidth) / 2);
  }, [available, layout.width, zoom]);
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
    <div ref={host} className="relative mx-auto" style={{ width: layout.width, height: layout.height, zoom }}>
      <div className="wf-origin"><PlayIcon className="size-3 fill-current" />{t("workflow.start")}</div>
      <svg className="pointer-events-none absolute inset-0" width={layout.width} height={layout.height}>
        <defs>
          <marker id="wf-tip" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="5" markerHeight="5" orient="auto">
            <path d="M 1 2 L 8 5 L 1 8" className="fill-none stroke-muted-foreground/60" strokeWidth="1.8" strokeLinecap="round" />
          </marker>
          <marker id="wf-tip-back" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="5" markerHeight="5" orient="auto">
            <path d="M 1.5 2.2 L 7.8 5 L 1.5 7.8" className="fill-none stroke-destructive" strokeWidth="1.8" strokeLinecap="round" />
          </marker>
        </defs>
        {Object.values(layout.boxes).filter((box) => box.y === TOP).map((box) => (
          <path key={box.cx} d={`M ${layout.width / 2} 45 C ${layout.width / 2} 70, ${box.cx} 58, ${box.cx} ${TOP - 4}`}
            className="fill-none stroke-muted-foreground/35" markerEnd="url(#wf-tip)" strokeWidth={1.6} />
        ))}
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
          const focused = selectedId === from.id || selectedId === to;
          return (
            <path key={`${from.id}<${to}`} d={path.d} markerEnd="url(#wf-tip-back)" strokeDasharray="5 5"
              className={cn("fill-none stroke-destructive", focused ? "opacity-90" : "opacity-45")} strokeWidth={focused ? 2 : 1.5} />
          );
        })}
      </svg>

      {backs.map(({ from, to, lane }) => {
        const path = backPath(layout.boxes[from.id]!, layout.boxes[to]!, layout, lane);
        const used = run?.sendBacks[`${from.id}>${to}`] ?? 0;
        return (
          <button
            key={`badge-${from.id}<${to}`}
            type="button"
            title={t("workflow.backBadgeTitle", { used, limit: from.sendBackLimit })}
            onClick={(event) => {
              // The canvas closes the stepper on any click that reaches it.
              event.stopPropagation();
              if (onBadge) onBadge(from.id, event.currentTarget);
              else onSelect(from.id);
            }}
            className={cn(
              "absolute z-10 flex h-6 -translate-y-1/2 items-center gap-1 rounded-full border border-foreground/10 bg-popover px-1.5 text-[11px] font-medium shadow-sm hover:border-destructive/60",
              path.left ? "-translate-x-full" : "",
            )}
            style={{ left: path.badgeX, top: path.badgeY }}
          >
            <span className="rounded-full bg-destructive/10 p-0.5"><Undo2Icon className="size-3 text-destructive" /></span>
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
            onClick={() => onSelect(step.id)}
            onKeyDown={(event) => {
              if (event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) {
                event.preventDefault();
                onSelect(step.id);
              }
            }}
            className={cn(
              "wf-node group absolute flex cursor-pointer flex-col gap-2 rounded-[22px] border border-foreground/10 bg-card px-4 py-3.5 text-start transition-shadow outline-none focus-visible:ring-4 focus-visible:ring-primary/25",
              step.kind === "human" && "wf-human",
              state && CARD_TONE[state.status],
              selectedId === step.id && "wf-selected",
            )}
            style={{ left: box.x, top: box.y, width: box.w, height: box.h }}
          >
            <span className="wf-port -top-1" />
            {step.next.length ? <span className="wf-port -bottom-1" /> : null}
            <div className="flex items-center gap-2">
              <span className="min-w-0 flex-1 truncate text-sm font-semibold">{step.title}</span>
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
            <div className="flex h-[41px] shrink-0 items-center gap-2 rounded-xl border border-foreground/7 bg-[var(--wf-well)] px-2">
              <WorkflowMark agent={step.kind === "human" ? null : step.agentId ?? "bot"} />
              <span className="min-w-0 flex-1 truncate text-[13px] font-semibold">
                {step.kind === "human" ? t("workflow.humanStep") : (model || step.agentId || t("workflow.chooseModel"))}
              </span>
              {step.kind === "human" || effort ? <span className="rounded-full border border-foreground/7 bg-popover px-2 py-0.5 text-[11px] font-semibold text-muted-foreground">{step.kind === "human" ? t("common.confirm") : effort}</span> : null}
            </div>
            <p className="line-clamp-2 text-[12.5px] leading-[18px] text-muted-foreground">{step.prompt}</p>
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
                  : step.next.length ? <><span>{t("workflow.next")}</span><span className="ms-auto truncate">{steps.find((s) => s.id === step.next[0])?.title}</span></> : t("workflow.end")}
              </div>
            )}
            {renderExtra?.(step.id)}
            {onAddBeside ? (
              <button
                type="button"
                aria-label={t("workflow.addBeside")}
                title={t("workflow.addBeside")}
                onClick={(event) => {
                  event.stopPropagation();
                  onAddBeside(step.id);
                }}
                className={cn("absolute top-6 -right-8 flex size-6 items-center justify-center rounded-full border bg-popover text-primary shadow-sm transition-opacity group-hover:opacity-100 focus-visible:opacity-100 hover:bg-primary hover:text-primary-foreground", selectedId !== step.id && "opacity-0")}
              >
                <PlusIcon className="size-3.5" />
              </button>
            ) : null}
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
