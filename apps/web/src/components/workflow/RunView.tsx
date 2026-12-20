import { useEffect, useRef, useState } from "react";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import { ArcoMark } from "~/components/ArcoMark";
import { ArchiveIcon, ArrowLeftIcon, MinusIcon, PlusIcon, SquareFillIcon } from "~/components/icons";
import { Button } from "~/components/ui/button";
import { type MessageKey, useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { workflowActions } from "~/state/workflows";
import { StepSession } from "./StepSession";
import { WorkflowCanvas } from "./WorkflowCanvas";

const ACTIVE = new Set(["queued", "running", "awaiting_input"]);

export function RunView({ run }: { run: WorkflowRun }) {
  const t = useT();
  const selected = useStore((s) => s.route.view === "workflow" && s.route.runId === run.id ? s.route.stepId ?? null : null);
  const [limitFor, setLimitFor] = useState<{ stepId: string; x: number; y: number } | null>(null);
  const select = (stepId?: string) => {
    setLimitFor(null);
    if (stepId && run.template.steps.some((s) => s.id === stepId && s.kind === "agent") && document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
    actions.navigate({ view: "workflow", runId: run.id, templateId: null, stepId }, true);
  };
  const [notes, setNotes] = useState<Record<string, string>>({});
  const canvasRef = useRef<HTMLDivElement>(null);
  const steps = run.template.steps;
  const step = steps.find((s) => s.id === selected);
  const state = run.steps.find((s) => s.stepId === selected);
  useEffect(() => {
    if (step?.kind === "human") {
      canvasRef.current?.querySelector(`[data-workflow-step="${CSS.escape(step.id)}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [step?.id, step?.kind]);
  const live = run.status === "running" || run.status === "needs_attention";
  const activeTitles = steps.filter((s) => ACTIVE.has(run.steps.find((x) => x.stepId === s.id)?.status ?? "")).map((s) => s.title);

  const extra = (stepId: string) => {
    const attention = run.attention.find((a) => a.stepId === stepId);
    const state = run.steps.find((s) => s.stepId === stepId);
    const deciding = state?.status === "awaiting_decision" || attention?.remedy === "decide";
    if (!live || (!attention && !deciding)) return null;
    const allowReturn = !!steps.find((s) => s.id === stepId)?.sendBack.length;
    const exhausted = attention?.remedy === "raise_limit" && (state?.sendBackUsed ?? 0) >= 20;
    return (
      <div className="flex flex-col gap-1.5" onClick={(event) => event.stopPropagation()}>
        {attention ? <div className="max-h-14 overflow-auto rounded-lg bg-destructive/8 px-2 py-1 text-[11px] break-words text-destructive-foreground">{attention.reason}</div> : null}
        {deciding && allowReturn ? (
          <input className="h-7 w-full rounded border bg-background px-2 text-xs" aria-label={t("review.add")} placeholder={t("review.add")}
            value={notes[stepId] ?? ""} onChange={(e) => setNotes({ ...notes, [stepId]: e.target.value })} />
        ) : null}
        <div className="flex gap-1.5">
          {deciding ? (
            <>
              <Button size="xs" onClick={() => void workflowActions.decide(run.id, stepId, "approve")}>{t("workflow.approve")}</Button>
              {allowReturn ? <Button size="xs" variant="outline" onClick={() => void workflowActions.decide(run.id, stepId, "send_back", notes[stepId]).then((r) => {
                if (r) setNotes((prev) => ({ ...prev, [stepId]: "" }));
              })}>{t("workflow.sendBack")}</Button> : null}
            </>
          ) : (
            <Button size="xs" disabled={exhausted} onClick={() => void workflowActions.resume(run.id, stepId)}>
              {attention?.remedy === "raise_limit" ? t("workflow.oneMore") : t("workflow.continue")}
            </Button>
          )}
          <Button size="xs" variant="ghost-muted" onClick={() => void workflowActions.stop(run.id)}>{t("workflow.stopRun")}</Button>
        </div>
      </div>
    );
  };

  return (
    <div className="wf-board">
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        <div className="wf-toolbar">
          <Button variant="ghost-muted" size="icon-xs" aria-label={t("workflow.templates")} onClick={() => actions.navigate({ view: "workflow", runId: null, templateId: null })}><ArrowLeftIcon /></Button>
          <ArcoMark className="size-6" />
          <span className="truncate text-sm font-semibold">{run.template.name}</span>
          <i />
          <span className="min-w-0 text-xs" title={run.cwd}>
            {run.task && <span className="block truncate">{run.task}</span>}
            <span className="block truncate text-[11px] text-muted-foreground">{run.cwd}</span>
          </span>
          <span className="flex-1" />
          <Button size="xs" variant="ghost-muted" onClick={() => void workflowActions.archive(run.id, !run.archived)}>
            <ArchiveIcon />
            {run.archived ? t("workflow.unarchive") : t("workflow.archive")}
          </Button>
        </div>
        <div ref={canvasRef} className="relative min-h-0 flex-1 overflow-auto" onClick={() => setLimitFor(null)}>
          <WorkflowCanvas
            steps={steps}
            run={run}
            selectedId={selected}
            onSelect={select}
            renderExtra={extra}
            onBadge={(stepId, anchor) => {
              if (!live) return;
              const box = anchor.getBoundingClientRect();
              const host = canvasRef.current!.getBoundingClientRect();
              const x = Math.max(0, Math.min(box.left - host.left, host.width - 232));
              setLimitFor({ stepId, x: x + canvasRef.current!.scrollLeft, y: box.bottom - host.top + canvasRef.current!.scrollTop + 6 });
            }}
          />
          {limitFor ? <LimitStepper run={run} {...limitFor} /> : null}
        </div>
        <RunBar run={run} live={live} activeTitles={activeTitles} onLocate={(id) => {
          select(id);
          canvasRef.current?.querySelector(`[data-workflow-step="${CSS.escape(id)}"]`)?.scrollIntoView({ block: "center", inline: "center" });
        }} />
      </div>
      {step?.kind === "agent" && state ? (
        <StepSession key={step.id} run={run} step={step} state={state} onClose={() => select()} />
      ) : null}
    </div>
  );
}

function RunBar({ run, live, activeTitles, onLocate }: { run: WorkflowRun; live: boolean; activeTitles: string[]; onLocate: (id: string) => void }) {
  const t = useT();
  const attention = run.attention[0];
  const deciding = run.steps.find((s) => s.status === "awaiting_decision" || s.status === "awaiting_input");
  const title = (id: string) => run.template.steps.find((s) => s.id === id)?.title ?? id;
  let tone = "bg-muted-foreground";
  let text: string;
  if (run.status === "stopped") text = t("workflow.runStopped");
  else if (run.status === "done") {
    tone = "bg-success";
    text = t("workflow.runDone", { n: run.steps.reduce((sum, step) => sum + step.sendBackUsed, 0) });
  } else if (attention) {
    tone = "bg-destructive animate-pulse";
    text = t("workflow.runStuck", { step: title(attention.stepId), reason: attention.reason });
  } else if (deciding) {
    tone = "bg-warning animate-pulse";
    text = t("workflow.runStuck", { step: title(deciding.stepId), reason: t(`workflow.status.${deciding.status}` as MessageKey) });
  } else {
    tone = "bg-info animate-pulse";
    text = t("workflow.runRunning", { steps: activeTitles.join("、") || "…" });
  }
  return (
    <div className="wf-bar">
      <span className={cn("size-2 shrink-0 rounded-full", tone)} />
      <span className="min-w-0 flex-1 truncate text-muted-foreground">{text}</span>
      {attention || deciding ? (
        <Button size="xs" variant="outline" onClick={() => onLocate((attention?.stepId ?? deciding?.stepId)!)}>{t("workflow.locate")}</Button>
      ) : null}
      {live ? (
        <Button size="xs" variant="destructive-outline" onClick={() => void workflowActions.stop(run.id)}>
          <SquareFillIcon />
          {t("workflow.stopRun")}
        </Button>
      ) : null}
    </div>
  );
}

function LimitStepper({ run, stepId, x, y }: { run: WorkflowRun; stepId: string; x: number; y: number }) {
  const t = useT();
  const step = run.template.steps.find((s) => s.id === stepId);
  if (!step) return null;
  const used = run.steps.find((s) => s.stepId === stepId)?.sendBackUsed ?? 0;
  const limit = step.sendBackLimit;
  const paused = run.attention.some((a) => a.stepId === stepId && a.remedy === "raise_limit");
  const set = (value: number) => void workflowActions.setLimit(run.id, stepId, value);
  return (
    <div className="absolute z-20 w-56 rounded-xl border bg-popover p-3 shadow-lg" style={{ left: x, top: y }} onClick={(event) => event.stopPropagation()}>
      <div className="text-xs text-muted-foreground">{t("workflow.limitTitle", { step: step.title })}</div>
      <div className="my-2 flex items-center gap-2">
        <Button size="icon-xs" variant="outline" disabled={limit <= Math.max(1, used)} onClick={() => set(limit - 1)} aria-label="-">
          <MinusIcon />
        </Button>
        <span className="w-8 text-center font-semibold tabular-nums">{limit}</span>
        <Button size="icon-xs" variant="outline" disabled={limit >= 20} onClick={() => set(limit + 1)} aria-label="+">
          <PlusIcon />
        </Button>
      </div>
      <div className={cn("text-[11px]", paused ? "text-info-foreground" : "text-muted-foreground")}>
        {paused ? t("workflow.limitPaused") : t("workflow.limitUsed", { used })}
      </div>
    </div>
  );
}
