import { memo, useEffect, useMemo } from "react";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import { useT } from "~/i18n";
import { actions, useStore } from "~/state/store";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { deliverySteps, TEAM } from "../workflow/team";

export function TeamCards({ threadId }: { threadId: string }) {
  const online = useStore(s => s.connection === "open");
  const runs = useWorkflows(s => s.runs);
  useEffect(() => {
    if (online) void workflowActions.loadOrigin(threadId);
  }, [online, threadId]);
  const cards = useMemo(() => {
    const priority = (run: WorkflowRun) => run.status === "needs_attention" ? 0 : run.status === "running" ? 1 : 2;
    return Object.values(runs).filter(r => r.team?.originThreadId === threadId && !r.archived)
      .sort((a,b) => priority(a) - priority(b) || b.updatedAt - a.updatedAt).slice(0,20);
  }, [runs, threadId]);
  if (!cards.length) return null;
  return <div className="mx-auto mb-2 max-h-[min(9rem,22dvh)] w-full max-w-(--chat-content-max-width) space-y-1 overflow-auto">
    {cards.map(run => <TeamCard key={run.id} run={run} />)}
  </div>;
}

const TeamCard = memo(function TeamCard({ run }: { run: WorkflowRun }) {
  const t = useT();
  const deliveries = run.status === "done" ? deliverySteps(run) : [];
  const delivery = deliveries.map(step => step.title).join(" · ");
  const summary = deliveries.length === 1 ? run.steps.find(s => s.stepId === deliveries[0]?.id)?.result?.trim() : null;
  const attention = run.attention[0];
  const latest = run.team?.sendBackNotes.at(-1);
  const dispute = !attention && run.status === "running" && latest?.fromStep === TEAM.synthesis &&
    run.steps.find(s => s.stepId === latest.toStep && (s.status === "running" || s.status === "queued"));
  const sent = run.team?.resultSent;
  return <button className="flex w-full flex-col rounded-xl border p-2 text-start text-xs hover:bg-muted"
    onClick={() => actions.navigate({ view: "workflow", runId: run.id, templateId: null })}>
    <b className="w-full truncate">{run.template.name} · {t(`workflow.status.${run.status}`)} · {run.steps.filter(s => s.status === "done").length}/{run.steps.length}</b>
    <span className="w-full truncate text-muted-foreground">{run.task}</span>
    {delivery && <span className="w-full truncate" title={delivery}>{t("team.delivery")} · {delivery}{summary && " · " + summary.split("\n",1)[0]}</span>}
    {attention && <span className="w-full truncate text-warning-foreground" title={attention.reason}>
      {t(attention.stepId === TEAM.synthesis ? "team.exchange" : "team.needsYou")} · {attention.reason}
    </span>}
    {dispute && <span className="w-full truncate text-warning-foreground">
      {t("team.exchange")} · {run.template.steps.find(s => s.id === dispute.stepId)?.title} · {latest?.comments[0]}
    </span>}
    {run.status === "done" && <span className="text-muted-foreground">{t(sent ? "team.sent" : sent === false ? "team.checkOrigin" : "team.notSent")}</span>}
  </button>;
});
