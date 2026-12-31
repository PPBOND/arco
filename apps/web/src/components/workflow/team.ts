import type { WorkflowAccess } from "~/api/bindings/WorkflowAccess";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowTeam } from "~/api/bindings/WorkflowTeam";
import type { WorkflowTeamMode } from "~/api/bindings/WorkflowTeamMode";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import type { Translate } from "~/i18n";

/** Fixed role IDs, as the host requires them. */
export const TEAM = {
  coordinator: "coordinator",
  synthesis: "synthesis",
  author: "author",
  verifier: "verify",
  reviewer: "review",
  acceptance: "accept",
} as const;
export const MAX_SPECIALISTS = 6;

export function shareTeam(template: WorkflowTemplate) {
  const team = template.team!;
  const roles = [team.coordinator, ...team.specialists, team.synthesis, team.author, team.verifier, team.reviewer, team.acceptance]
    .map(({ id, title, prompt, sendBackLimit: limit }) => ({ id, title, prompt, limit }));
  return JSON.stringify({ format: "arco-team-1", name: template.name, roles }, null, 2);
}

/** Only role briefs and limits are portable. Agent settings come from a fresh local draft. */
export function parseTeam(text: string, t: T, agent: string | null) {
  if (new TextEncoder().encode(text).length > 256 * 1024) return null;
  let data;
  try { data = JSON.parse(text); } catch { return null; }
  if (data?.format !== "arco-team-1" || Object.keys(data).length !== 3 || typeof data.name !== "string" || !data.name.trim()
    || !Array.isArray(data.roles) || data.roles.length < 7 || data.roles.length > 6 + MAX_SPECIALISTS) return null;
  const team = blankTeam(t, agent).team!;
  team.specialists = [];
  const fixed = [team.coordinator, team.synthesis, team.author, team.verifier, team.reviewer, team.acceptance];
  const ids = new Set<string>();
  for (const brief of data.roles) {
    if (!brief || Object.keys(brief).length !== 4 || typeof brief.id !== "string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(brief.id)
      || ids.has(brief.id) || typeof brief.title !== "string" || !brief.title.trim() || typeof brief.prompt !== "string"
      || !Number.isInteger(brief.limit) || brief.limit < 0 || brief.limit > 100) return null;
    ids.add(brief.id);
    const step = fixed.find(s => s.id === brief.id);
    if (step) Object.assign(step, { title: brief.title, prompt: brief.prompt, sendBackLimit: brief.limit });
    else team.specialists.push(role(brief.id, brief.title, brief.prompt, agent, "agent", brief.limit));
  }
  return fixed.every(s => ids.has(s.id)) ? { name: data.name as string, team } : null;
}

/**
 * Routes of templates not saved yet. Template IDs never contain ':', so a saved template called
 * "new" or "new-team" keeps its own route.
 */
export const NEW_FLOW_ROUTE = ":new";
export const NEW_TEAM_ROUTE = ":new-team";

/**
 * Teams saved for the first time by the editor still open on them. That editor stays mounted on
 * the saved ID, so a launch begun before the save goes on in it.
 */
export const adoptedTeams = new Set<string>();

/**
 * What a role menu is read for. Models and access can differ per project and per signed-in
 * account of the same agent, so neither shares a read with another.
 */
export function menuKey(agentId: string, cwd: string | null | undefined, account: string | null | undefined) {
  return JSON.stringify([agentId, cwd ?? "", account ?? ""]);
}

/**
 * What a launch preview is checked for. Another account of any agent checks it again, so a preview,
 * its models and its acknowledgement never carry over to the next account.
 */
export function previewKey(template: Pick<WorkflowTemplate, "id" | "updatedAt">, cwd: string, mode: WorkflowTeamMode,
  models: Record<string, string>, agents: readonly { id: string; auth: { account: string | null } }[]) {
  return JSON.stringify([template.id, template.updatedAt, cwd, mode, models, agents.map((a) => [a.id, a.auth.account])]);
}

type T = Translate;

function role(id: string, title: string, prompt: string, agentId: string | null, kind: WorkflowStep["kind"] = "agent", limit = 3): WorkflowStep {
  return { id, title, kind, prompt, agentId, options: {}, next: [], sendBack: [], sendBackLimit: limit, carryFeedback: true, x: 0, y: 0 };
}

export function newSpecialist(t: T, agentId: string | null, n: number): WorkflowStep {
  const id = `s-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 5)}`;
  return role(id, `${t("team.role.specialist")} ${n}`, t("team.brief.specialist"), agentId);
}

/** A team starter: a coordinator, two specialists and the fixed delivery roles. */
export function blankTeam(t: T, agentId: string | null): WorkflowTemplate {
  return {
    id: `team-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 5)}`,
    name: t("team.defaultName"),
    start: [],
    steps: [],
    updatedAt: 0,
    team: {
      coordinator: role(TEAM.coordinator, t("team.role.coordinator"), t("team.brief.coordinator"), agentId),
      specialists: [
        role("code", t("team.role.code"), t("team.brief.code"), agentId),
        role("tests", t("team.role.tests"), t("team.brief.tests"), agentId),
      ],
      synthesis: role(TEAM.synthesis, t("team.role.synthesis"), t("team.brief.synthesis"), null),
      author: role(TEAM.author, t("team.role.author"), t("team.brief.author"), agentId),
      verifier: role(TEAM.verifier, t("team.role.verifier"), t("team.brief.verifier"), agentId),
      reviewer: role(TEAM.reviewer, t("team.role.reviewer"), t("team.brief.reviewer"), agentId),
      acceptance: role(TEAM.acceptance, t("team.role.acceptance"), t("team.brief.acceptance"), null, "human", 2),
    },
  };
}

/**
 * The graph a run would take if every specialist were selected, drawn with the ordinary canvas.
 * Specialists run side by side and join once; the review and the acceptance return to the author.
 */
export function teamRoute(team: WorkflowTeam, mode: WorkflowTeamMode): WorkflowStep[] {
  const copy = (s: WorkflowStep, next: string[], sendBack: string[] = []): WorkflowStep => ({ ...s, next, sendBack, x: 0, y: 0 });
  const join = mode === "analysis" ? TEAM.synthesis : TEAM.author;
  const ids = team.specialists.map((s) => s.id);
  const coordinator = copy(team.coordinator, ids.length ? ids : [join]);
  const specialists = team.specialists.map((s) => copy(s, [join]));
  if (mode === "analysis") {
    return [coordinator, ...specialists, copy({ ...team.synthesis, agentId: team.coordinator.agentId, options: team.coordinator.options }, [])];
  }
  return [
    coordinator,
    ...specialists,
    copy(team.author, [TEAM.verifier]),
    copy(team.verifier, [TEAM.reviewer]),
    copy(team.reviewer, [TEAM.acceptance], [TEAM.author]),
    copy(team.acceptance, [], [TEAM.author]),
  ];
}

export const ACCESS_TONE: Record<WorkflowAccess, string> = {
  read: "bg-success/12 text-success-foreground",
  asks: "bg-info/12 text-info-foreground",
  writable: "bg-warning/16 text-warning-foreground",
  unknown: "bg-muted text-muted-foreground",
};

export type StageState = "done" | "active" | "waiting" | "pending" | "skipped";
export interface Stage { key: string; label: string; state: StageState; steps: string[] }

// Only what the user must act on. A review waiting for a fix waits for the author, not the user.
const WAITING = new Set(["needs_attention", "awaiting_decision", "awaiting_input"]);
const ACTIVE = new Set(["running", "queued"]);

export const isWaiting = (status: string | undefined) => !!status && WAITING.has(status);
export const isActive = (status: string | undefined) => !!status && ACTIVE.has(status);

/**
 * The stages of a team run, from what the run records. A stage that has not happened yet is
 * pending; one the plan left out is skipped. Nothing is inferred beyond the step states.
 */
/**
 * A step as it runs now: with the settings its session confirmed after an explicit change, else
 * with those confirmed at launch. Every view of a running team reads its model from here.
 */
export function effectiveStep(run: WorkflowRun, step: WorkflowStep): WorkflowStep {
  const team = run.team;
  if (!team) return step;
  const member = team.members.find((m) => m.roleId === step.id);
  const options = Object.hasOwn(team.settings, step.id) ? team.settings[step.id] : member?.options;
  return { ...step, agentId: member?.agentId ?? step.agentId, options: options ?? step.options };
}

export function reviewUsed(run: WorkflowRun) {
  return run.template.steps.reduce((n, step, i) => n + (step.kind === "agent" && step.sendBack.length ? run.steps[i]?.sendBackUsed ?? 0 : 0), 0);
}

/** Only the built-in reviewers share a revision budget. Custom steps and human decisions each have their own. */
export function sendBackUsed(run: WorkflowRun, stepId: string) {
  if (run.team?.mode === "implementation" && run.team.members.some((m) => m.roleId === stepId && m.role === "reviewer")) {
    return reviewUsed(run);
  }
  return run.steps.find((s) => s.stepId === stepId)?.sendBackUsed ?? 0;
}

export function usesTeamRoute(run: WorkflowRun) {
  return !!run.team && run.team.mode !== "custom";
}

export function launchModes(template: WorkflowTemplate): WorkflowTeamMode[] {
  return template.team?.custom && template.steps.length ? ["analysis", "implementation", "custom"] : ["analysis", "implementation"];
}

export function currentReview(run: WorkflowRun) {
  return run.template.steps.find((step, i) => step.kind === "agent" && step.sendBack.length &&
    (isActive(run.steps[i]?.status) || isWaiting(run.steps[i]?.status)));
}

export function teamStages(run: WorkflowRun, t: T): Stage[] {
  const team = run.team!;
  const saved = run.template.team;
  const status = (id: string) => run.steps.find((s) => s.stepId === id)?.status;
  const fixed: Record<string, WorkflowStep | undefined> = {
    [TEAM.synthesis]: saved?.synthesis, [TEAM.author]: saved?.author, [TEAM.verifier]: saved?.verifier,
    [TEAM.reviewer]: saved?.reviewer, [TEAM.acceptance]: saved?.acceptance,
  };
  const title = (id: string) => run.template.steps.find((s) => s.id === id)?.title ?? fixed[id]?.title ?? id;
  const stage = (key: string, label: string, steps: string[], skipped = false): Stage => {
    const states = steps.map(status);
    const state: StageState = skipped ? "skipped"
      : states.some(isWaiting) ? "waiting"
      : states.some(isActive) ? "active"
      : states.length > 0 && states.every((s) => s === "done") ? "done"
      : "pending";
    return { key, label, state, steps };
  };
  const selection = team.selection;
  const none = selection != null && selection.length === 0;
  const stages = [
    stage("plan", t("team.stagePlan"), [TEAM.coordinator], !status(TEAM.coordinator)),
    team.policy?.writers ? stage("writers", t("team.parallelOptions"), run.steps.filter(s => s.cwd).map(s => s.stepId)) :
      stage("specialists", t("team.specialists"), selection ?? [], none),
  ];
  if (team.mode === "analysis") stages.push(stage("synthesis", title(TEAM.synthesis), [TEAM.synthesis], none));
  else for (const id of [TEAM.author, TEAM.verifier, currentReview(run)?.id ?? TEAM.reviewer, TEAM.acceptance]) stages.push(stage(id, title(id), [id]));
  return stages;
}

/** A short label for a saved team in lists: its specialists. */
export function teamSummary(team: WorkflowTeam, t: T) {
  return `${t("team.role.coordinator")} · ${t("team.roles", { n: team.specialists.length })} · ${t("team.delivery")}`;
}
