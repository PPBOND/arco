import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowStepStatus } from "~/api/bindings/WorkflowStepStatus";
import type { WorkflowTeam } from "~/api/bindings/WorkflowTeam";
import type { WorkflowTeamMode } from "~/api/bindings/WorkflowTeamMode";
import { CheckIcon, GitBranchIcon } from "~/components/icons";
import { type MessageKey, useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { currentReview, deliverySteps, reviewUsed, sendBackUsed, specialistRoster, TEAM } from "./team";
import { optionLabels, WorkflowMark } from "./WorkflowCanvas";

/** Height of a node and of the arrow between two nodes; the return loops are drawn from them. */
const NODE = 52;
const GAP = 30;

type Node = { step: WorkflowStep; status?: WorkflowStepStatus; rounds?: number; skipped?: boolean; optional?: boolean; result?: boolean;
  /** Why a node of a run cannot be opened, when it cannot. */
  inert?: string };

/**
 * A team's route in one screen: the coordinator, its specialists side by side, the join and the
 * delivery. Nodes stay readable at any width: specialists wrap instead of shrinking the text.
 */
export function TeamRoute({ team, mode, run, selectedId, onSelect }: {
  team: WorkflowTeam;
  mode: WorkflowTeamMode;
  run?: WorkflowRun;
  selectedId: string | null;
  onSelect: (id: string) => void;
}) {
  const t = useT();
  const selection = run?.team?.selection;
  const results = run?.status === "done" ? deliverySteps(run) : [];
  const member = (id: string) => run?.team?.members.find((m) => m.roleId === id);
  const node = (step: WorkflowStep, extra: Partial<Node> = {}): Node => {
    const state = run?.steps.find((s) => s.stepId === step.id);
    // A run shows the agent it was confirmed with, the settings its session runs with now and
    // the limits as they are after changes during the run.
    const own = member(step.id);
    const live = run?.template.steps.find((s) => s.id === step.id);
    const options = run?.team?.settings[step.id] ?? own?.options;
    const shown = own ? { ...step, agentId: own.agentId, options: options ?? step.options, sendBackLimit: live?.sendBackLimit ?? step.sendBackLimit } : step;
    const node: Node = { step: shown, status: state?.status, rounds: state?.rounds, result: results.some(s => s.id === step.id), ...extra };
    if (run && !state) node.inert = node.skipped ? t("team.skippedNode") : t("team.notExpanded");
    return node;
  };
  const synthesis = { ...team.synthesis, agentId: team.coordinator.agentId, options: team.coordinator.options };
  const writers = run?.team?.policy?.writers;
  const required = new Set(run?.team?.policy?.requiredSpecialists ?? team.requiredSpecialists);
  const delegated = run?.team?.policy?.route === "delegate";
  const specialists = writers && run ? run.template.steps.filter((s,i) => run.steps[i]?.cwd || required.has(s.id)).map(s => node(s)) :
    specialistRoster(team, mode).filter(s => !selection || !delegated || selection.includes(s.id)).map(s => {
      const index = selection?.indexOf(s.id) ?? -1;
      const role = delegated ? run?.team?.assignments[index]?.role ?? s.id : s.id;
      const pinned = required.has(role);
      return node(pinned ? { ...s, title: s.title + " · " + t("team.mustJoin") } : s, {
        optional: selection == null && !pinned,
        skipped: selection != null && index < 0,
      });
    });
  const noneChosen = selection != null && selection.length === 0;
  const delivery = mode === "analysis"
    ? [node(synthesis, { skipped: noneChosen })]
    : [node(team.author), node(team.verifier), node((run && currentReview(run)) || team.reviewer), node(team.acceptance)];
  const draw = (n: Node) => <RouteNode key={n.step.id} node={n} selected={selectedId === n.step.id} onSelect={onSelect} />;
  const limit = (step: WorkflowStep) => run?.template.steps.find((s) => s.id === step.id)?.sendBackLimit ?? step.sendBackLimit;
  // Without a specialist the coordinator answers itself, and the synthesis never runs.
  const direct = !specialists.some(n => required.has(n.step.id)) && mode === "analysis" && (selection == null || noneChosen);
  const discussion = mode !== "analysis" && (run ? run.template.steps.some(s => s.id === TEAM.synthesis) : team.consensus && specialists.length >= 2);
  return (
    <div className="tr" role="group" aria-label={t("team.route")}>
      {(!run || member(TEAM.coordinator)) && <>
      {draw(node(team.coordinator))}
      {direct ? <p className={cn("tr-direct", noneChosen && "tr-direct-taken")}>{t("team.directAnswer")}</p> : null}
      <Arrow />
      </>}
      {(writers || !!selection?.length || run?.team?.policy?.route !== "direct") && <>
      <div className="tr-group">
        <div className="tr-group-label">
          <GitBranchIcon className="size-3.5" />
          <span>{t(writers ? "team.parallelOptions" : "team.role.specialist")}</span>
          <span className="tr-dot" />
          <span>{selection == null ? t("team.stagePlan") : noneChosen && !writers ? t("team.noneSelected") : t("team.selected")}</span>
        </div>
        <div className="tr-row">{specialists.map(draw)}</div>
      </div>
      <Arrow label={mode === "analysis" ? t("team.joinIfAny") : t("team.join")} />
      </>}
      {discussion && <>{draw(node({ ...synthesis, title: t("team.exchange") }))}<Arrow /></>}
      {mode === "custom" ? <span className="team-tag">{t("team.custom")} · {t("team.delivery")}</span> :
        mode === "analysis" ? draw(delivery[0]!) : (
        <div className="tr-chain">
          {delivery.map((n, i) => (
            <div key={n.step.id} className="contents">
              {i > 0 ? <Arrow /> : null}
              {draw(n)}
            </div>
          ))}
          <Loops review={limit(team.reviewer)} accept={limit(team.acceptance)}
            used={[run ? reviewUsed(run) : 0, run ? sendBackUsed(run, TEAM.acceptance) : 0]} />
        </div>
      )}
    </div>
  );
}

function RouteNode({ node, selected, onSelect }: { node: Node; selected: boolean; onSelect: (id: string) => void }) {
  const t = useT();
  const { step, status, skipped, optional, result } = node;
  const human = step.kind === "human";
  const model = human ? t("team.you") : optionLabels(step).model || step.agentId || "";
  // A role that ran again says so; its session holds every round.
  const label = (node.rounds ?? 0) > 1 ? `${model} · ${t("workflow.round", { n: node.rounds! })}` : model;
  const shown = skipped ? t("team.skipped") : status && status !== "pending" ? t(`workflow.status.${status}` as MessageKey) : null;
  const className = cn("tr-node", status && `tr-s-${status}`, skipped && "tr-skipped", optional && "tr-optional", selected && "tr-selected", human && "tr-human", node.inert && "tr-inert");
  const body = (
    <>
      <WorkflowMark agent={human ? null : step.agentId ?? "bot"} />
      <span className="min-w-0 flex-1 text-start">
        <span className="block truncate text-[13px] font-semibold">{step.title}</span>
        {/* A skipped role says so in its badge; one not reached yet says when it starts. */}
        <span className="block truncate text-xs text-muted-foreground">{node.inert && !skipped ? node.inert : label}</span>
      </span>
      {result ? <span className="tr-badge tr-result">{t("team.result")}</span>
        : status === "done" ? <span className="tr-check" aria-label={shown ?? undefined}><CheckIcon className="size-3.5" /></span>
        : shown ? <span className="tr-badge">{shown}</span> : null}
    </>
  );
  // A role the run skipped or has not reached has no session to open: it is no button.
  if (node.inert) return <div className={className} style={{ height: NODE }} title={`${step.title} · ${node.inert}`}>{body}</div>;
  return (
    <button type="button" className={className}
      style={{ height: NODE }} title={`${step.title} · ${label}`} aria-pressed={selected} onClick={() => onSelect(step.id)}>
      {body}
    </button>
  );
}

function Arrow({ label }: { label?: string }) {
  return (
    <div className="tr-arrow" style={{ height: GAP }} aria-hidden>
      <svg width="12" height={GAP} viewBox={`0 0 12 ${GAP}`}>
        <path d={`M6 1V${GAP - 3}M2 ${GAP - 7}l4 4 4-4`} fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
      {label ? <span>{label}</span> : null}
    </div>
  );
}

/** The review and the acceptance send work back to the author, each within its own limit. */
function Loops({ review, accept, used }: { review: number; accept: number; used: [number, number] }) {
  const t = useT();
  const y = (index: number) => index * (NODE + GAP) + NODE / 2;
  const loop = (from: number, x: number) => `M0 ${y(from)}H${x - 8}q8 0 8 -8V${y(0) + 8}q0 -8 -8 -8H7`;
  const height = y(3) + NODE / 2;
  return (
    <div className="tr-loops" style={{ height }} aria-hidden>
      <svg width="64" height={height}>
        <defs>
          <marker id="tr-back" viewBox="0 0 10 10" refX="7.5" refY="5" markerWidth="7" markerHeight="7" orient="auto">
            <path d="M2 1.5 7.5 5 2 8.5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
          </marker>
        </defs>
        <path className="tr-loop" d={loop(2, 24)} markerEnd="url(#tr-back)" />
        <path className="tr-loop" d={loop(3, 48)} markerEnd="url(#tr-back)" />
      </svg>
      <span className="tr-limit" style={{ top: (y(0) + y(2)) / 2, left: 24 }}>{t("workflow.back")} {used[0]}/{review}</span>
      <span className="tr-limit" style={{ top: (y(2) + y(3)) / 2 + 14, left: 48 }}>{t("team.manual")} {used[1]}/{accept}</span>
    </div>
  );
}
