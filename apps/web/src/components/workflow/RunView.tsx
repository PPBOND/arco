import { useEffect, useMemo, useRef, useState } from "react";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import { MAX_SEND_BACK_LIMIT } from "~/api/protocol";
import { ArcoMark } from "~/components/ArcoMark";
import { ArchiveIcon, ArrowLeftIcon, SquareFillIcon } from "~/components/icons";
import { Button } from "~/components/ui/button";
import { type MessageKey, useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { workflowActions } from "~/state/workflows";
import { StepSession } from "./StepSession";
import { deliverySteps, effectiveStep, sendBackUsed, TEAM, usesTeamRoute } from "./team";
import { TeamRoute } from "./TeamRoute";
import { TeamAcceptance, TeamDiscussion, TeamDelivery, TeamHistory, TeamProcess, TeamStatus, UnknownDelivery } from "./TeamRun";
import { WorkflowCanvas } from "./WorkflowCanvas";

const ACTIVE = new Set(["queued", "running", "awaiting_input"]);

export function RunView({ run }: { run: WorkflowRun }) {
  const t = useT();
  const selected = useStore((s) => s.route.view === "workflow" && s.route.runId === run.id ? s.route.stepId ?? null : null);

  const select = (stepId?: string) => {
    if (stepId && run.template.steps.some((s) => s.id === stepId && s.kind === "agent") && document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
    actions.navigate({ view: "workflow", runId: run.id, templateId: null, stepId }, true);
  };
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [targets, setTargets] = useState<Record<string, string>>({});
  const canvasRef = useRef<HTMLDivElement>(null);
  const steps = useMemo(() => run.team?.mode === "custom"
    ? run.template.steps.map((step) => effectiveStep(run, step)) : run.template.steps, [run]);
  const step = steps.find((s) => s.id === selected);
  const state = run.steps.find((s) => s.stepId === selected);
  useEffect(() => {
    if (step?.kind === "human") {
      canvasRef.current?.querySelector(`[data-workflow-step="${CSS.escape(step.id)}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [step?.id, step?.kind]);
  const live = run.status === "running" || run.status === "needs_attention";
  const activeTitles = steps.filter((s) => ACTIVE.has(run.steps.find((x) => x.stepId === s.id)?.status ?? "")).map((s) => s.title);
  const team = run.team;
  const results = useMemo(() => new Map(team && run.status === "done"
    ? deliverySteps(run).map(s => [s.id, s.title] as const) : []), [team, run]);
  const accepting = !!team && run.steps.some((s) => s.stepId === TEAM.acceptance && s.status === "awaiting_decision");
  // A completed run opens at delivery. Only a pending acceptance needs the side panel.
  const landing = accepting ? TEAM.acceptance : null;
  const [detailsId, setDetailsId] = useState<string | null>(null);
  const delivered = !!team && run.status === "done";
  const details = !delivered || detailsId === run.id;
  const [landed, setLanded] = useState<string | null>(null);
  const [mapOpen, setMapOpen] = useState(() => typeof window === "undefined" || window.innerWidth >= 1180);
  const connected = useStore((s) => s.connection === "open");
  const sidePanel = !!step && ((step.kind === "agent" && !!state) || (!!team && step.id === TEAM.acceptance));
  useEffect(() => {
    if (landing && landed !== landing && !selected) {
      setLanded(landing);
      select(landing);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [landing]);

  const extra = (stepId: string) => {
    const attention = run.attention.find((a) => a.stepId === stepId);
    const state = run.steps.find((s) => s.stepId === stepId);
    const deciding = state?.status === "awaiting_decision" || attention?.remedy === "decide";
    if (run.status === "stopped" && attention) {
      // The run is over, but this step's session did not stop. Its own stop ends it; Continue
      // would be refused.
      return (
        <div className="flex flex-col gap-1.5" onClick={(event) => event.stopPropagation()}>
          <div className="max-h-14 overflow-auto rounded-lg bg-destructive/8 px-2 py-1 text-[11px] break-words text-destructive-foreground">{attention.reason}</div>
          {state?.threadId ? <Button size="xs" variant="outline" className="self-start" onClick={() => select(stepId)}>{t("team.stopInSession")}</Button> : null}
        </div>
      );
    }
    if (team && live && !attention && state?.status === "awaiting_input") {
      return (
        <div className="flex flex-col gap-1.5" onClick={(event) => event.stopPropagation()}>
          <p className="text-[11px] text-muted-foreground">{t("team.answerInSession")}</p>
          {state.threadId ? <Button size="xs" className="self-start" onClick={() => select(stepId)}>{t("team.openSession")}</Button> : null}
        </div>
      );
    }
    if (results.has(stepId)) {
      return <Button size="xs" variant="outline" className="self-start" onClick={(e) => { e.stopPropagation(); select(stepId); }}>{t("team.result")} ›</Button>;
    }
    if (live && team && stepId === TEAM.acceptance && deciding) {
      return <Button size="xs" className="self-start" onClick={(e) => { e.stopPropagation(); select(stepId); }}>{t("team.reports")}</Button>;
    }
    if (live && attention && team?.unknownDelivery.includes(stepId)) {
      return (
        <div className="flex flex-col gap-1.5" onClick={(event) => event.stopPropagation()}>
          <div className="max-h-14 overflow-auto rounded-lg bg-destructive/8 px-2 py-1 text-[11px] break-words text-destructive-foreground">{attention.reason}</div>
          <UnknownDelivery run={run} stepId={stepId} onOpen={select} />
        </div>
      );
    }
    if (!live || (!attention && !deciding)) return null;
    if (deciding && stepId === TEAM.author && team?.policy?.writers) return <div className="grid min-w-0 gap-2 text-sm">
      <strong>{t("team.integrateHint")}</strong>
      {run.steps.filter(s => s.cwd).map(s => <details key={s.stepId} className="break-all">
        <summary>{s.stepId} · {s.cwd}</summary><p className="whitespace-pre-wrap">{s.result}</p>
      </details>)}
      <Button size="sm" disabled={!connected} onClick={() => void workflowActions.decide(run, stepId, "integrate")}>{t("team.integrate")}</Button>
    </div>;
    if (deciding && team?.assignments?.length && team.selection == null && stepId === TEAM.coordinator) {
      return <div className="grid min-w-0 gap-2 text-sm">
        <strong>{t("team.proposed")}</strong>
        {team.assignments.map((a,i) => <div className="rounded-lg bg-background p-2 whitespace-pre-wrap break-words" key={i}>
          <div className="mb-1 font-medium">{i+1} · {team.members.find((m) => m.roleId === a.role)?.title}</div>{a.task}
        </div>)}
        <div className="flex gap-2">
          <Button size="sm" disabled={!connected} onClick={() => void workflowActions.decide(run, stepId, "dispatch")}>{t("team.dispatch")}</Button>
          <Button size="sm" variant="outline" disabled={!connected} onClick={() => void workflowActions.stop(run.id)}>{t("workflow.stopRun")}</Button>
        </div>
      </div>;
    }
    const back = steps.find((s) => s.id === stepId)?.sendBack ?? [];
    const allowReturn = back.length > 0;
    // Target and note belong to one round of the decision: another window's decision, or a
    // new round of an unreadable review, starts empty.
    const key = JSON.stringify([run.id, stepId, state?.rounds, state?.sendBackUsed]);
    const target = targets[key];
    // An exhausted discussion pauses the whole batch. Do not default a manual
    // follow-up to every participant when the user only meant to ask one of them.
    const chooseTarget = stepId === TEAM.synthesis && !!run.template.team?.consensus && back.length > 1;
    const used = sendBackUsed(run, stepId);
    const exhausted = attention?.remedy === "raise_limit" && used >= MAX_SEND_BACK_LIMIT;
    const note = notes[key] ?? "";
    const failed = attention && team?.evidence?.failure && stepId === TEAM.verifier && !state?.pendingMessage &&
      (steps.find(s => s.id === TEAM.acceptance)?.sendBackLimit ?? 0) > (run.steps.find(s => s.stepId === TEAM.acceptance)?.sendBackUsed ?? 0);
    // A team needs a reason to send back, and a send-back left; approval stays possible.
    const left = (steps.find((s) => s.id === stepId)?.sendBackLimit ?? 0) > used;
    const sendable = !team || (left && !!note.trim() && (!chooseTarget || target !== undefined));
    return (
      <div className="flex flex-col gap-1.5" onClick={(event) => event.stopPropagation()}>
        {attention ? <div className={cn("overflow-auto rounded-lg bg-destructive/8 px-2 py-1 text-xs whitespace-pre-wrap break-words text-destructive-foreground", chooseTarget ? "max-h-48" : "max-h-14")}>{attention.reason}</div> : null}
        {deciding && back.length > 1 ? (
          <select className="h-7 w-full rounded border bg-background px-2 text-xs" aria-label={t("workflow.sendBackTargets")}
            value={target ? "role-" + target : chooseTarget && target === undefined ? "" : "all"}
            onChange={(e) => setTargets({ ...targets, [key]: e.target.value === "all" ? "" : e.target.value.slice(5) })}>
            {chooseTarget && <option value="" disabled>{t("workflow.sendBackTargets")}</option>}
            {back.map((id) => <option key={id} value={"role-" + id}>{steps.find((s) => s.id === id)?.title ?? id}</option>)}
            <option value="all">{t("workflow.sendBackTargets")} · {t("mcp.all")}</option>
          </select>
        ) : null}
        {(deciding && allowReturn) || failed ? (
          <input className="h-7 w-full rounded border bg-background px-2 text-xs" aria-label={t("review.add")} placeholder={t("review.add")}
            value={note} onChange={(e) => setNotes({ ...notes, [key]: e.target.value })} />
        ) : null}
        <div className="flex flex-wrap gap-1.5">
          {failed && <Button size="xs" variant="outline" disabled={!connected || !note.trim()} onClick={() => void workflowActions.decide(run, stepId, "send_back", note)}>{t("workflow.sendBack")}</Button>}
          {deciding ? (
            <>
              <Button size="xs" disabled={!connected} onClick={() => void workflowActions.decide(run, stepId, "approve")}>{t("workflow.approve")}</Button>
              {allowReturn ? <Button size="xs" variant="outline" disabled={!connected || !sendable} onClick={() => void workflowActions.decide(run, stepId, target ? { send_back_to: { target } } : "send_back", note).then((r) => {
                if (r) setNotes((prev) => ({ ...prev, [key]: "" }));
              })}>{t("workflow.sendBack")}</Button> : null}
            </>
          ) : (
            <Button size="xs" disabled={exhausted || !connected} onClick={() => team && attention?.remedy === "raise_limit" ? void workflowActions.setLimit(run, stepId, used + 1) : void workflowActions.resume(run, stepId)}>
              {attention?.remedy === "raise_limit" ? t("workflow.oneMore") : t("workflow.continue")}
            </Button>
          )}
          <Button size="xs" variant="ghost-muted" disabled={!connected} onClick={() => void workflowActions.stop(run.id)}>{t("workflow.stopRun")}</Button>
        </div>
      </div>
    );
  };
  const acceptance = run.steps.find((s) => s.stepId === TEAM.acceptance);
  const authorRounds = run.steps.find((s) => s.stepId === TEAM.author)?.rounds ?? 0;

  return (
    <div className="wf-board">
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        <div className="wf-toolbar">
          <Button variant="ghost-muted" size="icon-xs" aria-label={t("workflow.templates")} onClick={() => actions.navigate({ view: "workflow", runId: null, templateId: null })}><ArrowLeftIcon /></Button>
          <ArcoMark className="size-6" />
          <span className="truncate text-sm font-semibold">{run.template.name}</span>
          {team?.mode === "custom" && <span className="team-mode-pill">{t("team.custom")}</span>}
          <i />
          <span className="min-w-0 text-xs" title={run.cwd}>
            {run.task && <span className="block truncate">{run.task}</span>}
            <span className="block truncate text-[11px] text-muted-foreground">{team?.contextMessages != null && t(team.contextTruncated ? "team.contextCut" : "team.contextCount",{n:team.contextMessages})+" · "}{run.cwd}</span>
          </span>
          <span className="flex-1" />
          <Button size="xs" variant="ghost-muted" onClick={() => void workflowActions.archive(run.id, !run.archived)}>
            <ArchiveIcon />
            {run.archived ? t("workflow.unarchive") : t("workflow.archive")}
          </Button>
        </div>
        <div ref={canvasRef} className="relative min-h-0 flex-1 overflow-auto">
          {delivered && (
            <div className="mx-auto grid max-w-4xl gap-2 px-3 py-4">
              <TeamDelivery key={run.id} run={run} onOpen={select} />
              <Button className="justify-self-start" size="xs" variant="ghost-muted" aria-expanded={details}
                onClick={() => setDetailsId(details ? null : run.id)}>
                {t(details ? "item.showLess" : "team.runDetails")}
              </Button>
            </div>
          )}
          {details && (team && run.template.team && usesTeamRoute(run) ? (
            // A step's panel takes the side; the route map then folds below the progress.
            <div className={cn("team-run", sidePanel && "team-run-single")}>
              <div className="team-run-main">
                <TeamStatus run={run} onOpen={select} extra={extra} />
                <TeamProcess run={run} onOpen={select} />
                <TeamHistory run={run} onOpen={select} />
              </div>
              {/* The full route is for reference; the status above says what happens now. */}
              <details key={String(sidePanel)} className="team-map" open={mapOpen && !sidePanel} onToggle={(e) => { if (!sidePanel) setMapOpen(e.currentTarget.open); }}>
                <summary>{t("team.routeMap")}</summary>
                <TeamRoute team={run.template.team} mode={team.mode} run={run} selectedId={selected ?? null}
                  onSelect={(id) => { if (run.steps.some((s) => s.stepId === id)) select(id); }} />
              </details>
            </div>
          ) : (
            <>
              {team?.mode === "custom" && <div className="sticky start-0 mx-auto max-w-3xl space-y-2 p-2">
                <TeamDiscussion run={run} onOpen={select} />
              </div>}
              <WorkflowCanvas
                steps={steps}
                run={run}
                selectedId={selected}
                onSelect={select}
                renderExtra={extra}
                onLimit={(id, limit) => workflowActions.setLimit(run, id, limit)}
              />
              {team?.mode === "custom" && <TeamHistory run={run} onOpen={select} />}
            </>
          ))}
        </div>
        <RunBar run={run} live={live} connected={connected} activeTitles={activeTitles} onLocate={(id) => {
          select(id);
          canvasRef.current?.querySelector(`[data-workflow-step="${CSS.escape(id)}"]`)?.scrollIntoView({ block: "center", inline: "center" });
        }} />
      </div>
      {step?.kind === "agent" && state ? (
        <StepSession key={step.id} run={run} step={step} state={state} results={results} onOpen={select} onClose={() => select()} />
      ) : team && step?.id === TEAM.acceptance ? (
        // A new round of the acceptance starts with an empty note, in every window.
        <TeamAcceptance key={`${acceptance?.sendBackUsed}:${authorRounds}`} run={run} onClose={() => select()} />
      ) : null}
    </div>
  );
}

function RunBar({ run, live, connected, activeTitles, onLocate }: { run: WorkflowRun; live: boolean; connected: boolean; activeTitles: string[]; onLocate: (id: string) => void }) {
  const t = useT();
  const attention = run.attention[0];
  const deciding = run.steps.find((s) => s.status === "awaiting_decision" || s.status === "awaiting_input");
  const title = (id: string) => run.template.steps.find((s) => s.id === id)?.title ?? id;
  let tone = "bg-muted-foreground";
  let text: string;
  if (run.status === "stopped" && attention) {
    tone = "bg-destructive";
    text = t("workflow.runStuck", { step: title(attention.stepId), reason: attention.reason });
  } else if (run.status === "stopped") text = t("workflow.runStopped");
  else if (run.status === "done") {
    tone = "bg-success";
    text = t("workflow.runDone", { n: run.steps.reduce((sum, step) => sum + step.sendBackUsed, 0) });
  } else if (attention) {
    tone = "bg-destructive animate-pulse";
    text = t("workflow.runStuck", { step: title(attention.stepId), reason: attention.reason });
  } else if (deciding && run.team && deciding.stepId === TEAM.acceptance && deciding.status === "awaiting_decision") {
    // A normal acceptance is not a run that got stuck.
    tone = "bg-warning";
    text = t("team.awaitingAcceptance");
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
        <Button size="xs" variant="destructive-outline" disabled={!connected} onClick={() => void workflowActions.stop(run.id)}>
          <SquareFillIcon />
          {t("workflow.stopRun")}
        </Button>
      ) : null}
    </div>
  );
}
