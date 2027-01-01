import type { TeamPolicy } from "~/api/bindings/TeamPolicy";
import type { TeamRoute } from "~/api/bindings/TeamRoute";
import type { WorkflowAccess } from "~/api/bindings/WorkflowAccess";
import type { WorkflowDelivery } from "~/api/bindings/WorkflowDelivery";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowTeam } from "~/api/bindings/WorkflowTeam";
import type { WorkflowTeamMode } from "~/api/bindings/WorkflowTeamMode";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import type { Translate } from "~/i18n";
import { harnessOf } from "../../lib/agents.ts";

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
  const steps = template.steps.map(({id,title,prompt,sendBackLimit:limit,kind,next,sendBack,carryFeedback}) =>
    ({ brief: { id,title,prompt,limit }, kind,next,sendBack,carryFeedback }));
  const scoped = !!Object.keys(team.specialistModes ?? {}).length;
  const aliases = !!Object.keys(team.specialistAliases ?? {}).length;
  const categories = !!Object.keys(team.specialistTypes ?? {}).length;
  const pinned = !!team.requiredSpecialists?.length;
  return JSON.stringify({ format: steps.length || scoped || pinned || aliases || categories || team.consensus ? "arco-team-2" : "arco-team-1", name: template.name, roles,
    ...(team.consensus && {consensus:true}), ...(aliases && {specialistAliases:team.specialistAliases}), ...(pinned && {requiredSpecialists:team.requiredSpecialists}), ...(categories && {specialistTypes:team.specialistTypes}),
    ...(steps.length && {steps, customCoordination: team.customCoordination}), ...(scoped && {specialistModes:team.specialistModes}) }, null, 2);
}

/** Only role briefs and limits are portable. Agent settings come from a fresh local draft. */
export function parseTeam(text: string, t: T, agent: string | null) {
  if (new TextEncoder().encode(text).length > 256 * 1024) return null;
  let data;
  try { data = JSON.parse(text); } catch { return null; }
  const extended = data?.format === "arco-team-2";
  if ((!extended && (data?.format !== "arco-team-1" || Object.keys(data).length !== 3)) ||
    Object.keys(data).some(k => !["format","name","roles","steps","specialistModes","specialistTypes","specialistAliases","requiredSpecialists","consensus","customCoordination"].includes(k)) || typeof data.name !== "string" || !data.name.trim()
    || !Array.isArray(data.roles) || data.roles.length < 7 || data.roles.length > 6 + MAX_SPECIALISTS) return null;
  const team = blankTeam(t, agent).team!;
  if(data.consensus!==undefined && typeof data.consensus!=="boolean") return null;
  if(data.consensus) team.consensus=true;
  if(data.customCoordination!==undefined){ if(typeof data.customCoordination!=="boolean")return null; team.customCoordination=data.customCoordination; }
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
  if (!fixed.every(s => ids.has(s.id))) return null;
  for (const field of ["specialistTypes","specialistAliases"] as const) if (data[field] !== undefined) {
    if (!data[field] || typeof data[field] !== "object" || Array.isArray(data[field])) return null;
    for (const [id,name] of Object.entries(data[field])) {
      if (!team.specialists.some(s=>s.id===id) || typeof name!=="string" || !name.trim() || [...name].length>64 || /[\p{Cc}]/u.test(name)) return null;
    }
    team[field]=data[field];
  }
  if (data.requiredSpecialists !== undefined) {
    const pins=data.requiredSpecialists;
    if (!Array.isArray(pins) || new Set(pins).size!==pins.length || pins.some(id=>!team.specialists.some(s=>s.id===id))) return null;
    team.requiredSpecialists=pins;
  }
  if (data.specialistModes !== undefined) {
    if (!data.specialistModes || typeof data.specialistModes !== "object" || Array.isArray(data.specialistModes)) return null;
    for (const [id, mode] of Object.entries(data.specialistModes)) {
      if (!team.specialists.some(s=>s.id===id) || (mode!=="analysis" && mode!=="implementation" && mode!=="custom")) return null;
    }
    team.specialistModes=data.specialistModes;
  }
  const steps:WorkflowStep[]=[];
  if (data.steps !== undefined) {
    if (!Array.isArray(data.steps) || !data.steps.length || data.steps.length>50) return null;
    for (const item of data.steps) {
      const b=item?.brief;
      if (!b || Object.keys(item).length!==5 || Object.keys(b).length!==4 ||
          typeof b.id!=="string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(b.id) || ids.has(b.id) ||
          typeof b.title!=="string" || !b.title.trim() || typeof b.prompt!=="string" ||
          !Number.isInteger(b.limit) || b.limit<0 || b.limit>100 ||
          !["agent","human"].includes(item.kind) || typeof item.carryFeedback!=="boolean" ||
          !Array.isArray(item.next) || !Array.isArray(item.sendBack)) return null;
      ids.add(b.id);
      steps.push({...role(b.id,b.title,b.prompt,item.kind==="agent"?agent:null,item.kind,b.limit),
        next:item.next,sendBack:item.sendBack,carryFeedback:item.carryFeedback});
    }
    const nodes=new Map(steps.map(s=>[s.id,s]));
    for(const s of steps) {
      const targets=[...s.next,...s.sendBack];
      if(targets.some(id=>!nodes.has(id)) || new Set(targets).size!==targets.length) return null;
      const earlier=new Set<string>();
      const visit=(id:string)=>{for(const p of steps) if(p.next.includes(id) && !earlier.has(p.id)){earlier.add(p.id);visit(p.id);}};
      visit(s.id);
      if(earlier.has(s.id) || s.sendBack.some(id=>!earlier.has(id))) return null;
    }
    team.custom=true;
  }
  return {name:data.name as string,team,steps,start:[]};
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

type AccountInfo = { id: string; auth: { account: string | null; email?: string; state?: string } };

/** Local invalidation only. Antigravity can report the same plan after a different sign-in. */
export function accountKey(agent: AccountInfo) {
  return harnessOf(agent.id) === "antigravity"
    ? JSON.stringify([agent.auth.account, agent.auth.email, agent.auth.state])
    : agent.auth.account;
}

/** The host uses an opaque Antigravity identity for verification, never as a user-facing label. */
export function accountLabel(account: string | null, agent?: { name: string; auth: { account: string | null } }) {
  if (!account?.startsWith("AGY ·")) return account;
  return [agent?.auth.account, agent?.name].find(value => value?.trim() && !value.includes("@") && !value.includes("AGY ·")) ?? null;
}

/**
 * What a launch preview is checked for. Another account of any agent checks it again, so a preview,
 * its models and its acknowledgement never carry over to the next account.
 */
export function previewKey(template: Pick<WorkflowTemplate, "id" | "updatedAt">, cwd: string, mode: WorkflowTeamMode,
  models: Record<string, string>, agents: readonly AccountInfo[]) {
  return JSON.stringify([template.id, template.updatedAt, cwd, mode, models, agents.map(a => [a.id, accountKey(a)])]);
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
export function teamRoute(team: WorkflowTeam, mode: WorkflowTeamMode, custom: WorkflowStep[] = []): WorkflowStep[] {
  const copy = (s: WorkflowStep, next: string[], sendBack: string[] = []): WorkflowStep => ({ ...s, next, sendBack, x: 0, y: 0 });
  const roster = specialistRoster(team, mode);
  const ids = roster.map((s) => s.id);
  const delivery = mode === "custom" ? custom : mode === "analysis" ? [] : [
    copy(team.author, [TEAM.verifier]),
    copy(team.verifier, [TEAM.reviewer]),
    copy(team.reviewer, [TEAM.acceptance], [TEAM.author]),
    copy(team.acceptance, [], [TEAM.author]),
  ];
  const children = new Set(delivery.flatMap(s => s.next));
  const roots = delivery.filter(s => !children.has(s.id)).map(s => s.id);
  const discuss = team.consensus && ids.length >= 2;
  const synthesize = (mode === "analysis" && ids.length > 0) || discuss;
  const join = synthesize ? [TEAM.synthesis] : roots;
  const steps = [copy(team.coordinator, ids.length ? ids : join), ...roster.map(s => copy(s, join))];
  if (synthesize) {
    const synthesis = copy({ ...team.synthesis, agentId: team.coordinator.agentId, options: team.coordinator.options }, roots, discuss ? ids : []);
    if (discuss) synthesis.sendBackLimit = 100;
    steps.push(synthesis);
  }
  return steps.concat(delivery);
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

function reviewers(run: WorkflowRun) {
  const ids = new Set<string>();
  if (run.team?.mode !== "implementation") return ids;
  if (run.team.members) {
    for (const m of run.team.members) if (m.role === "reviewer") ids.add(m.roleId);
  } else {
    // In a rosterless implementation snapshot only review topics send work back to the author.
    for (const step of run.template.steps) {
      if (step.kind === "agent" && step.sendBack.includes(TEAM.author)) ids.add(step.id);
    }
  }
  return ids;
}

export function reviewUsed(run: WorkflowRun, ids = reviewers(run)) {
  return run.steps.reduce((n, state) => n + (ids.has(state.stepId) ? state.sendBackUsed : 0), 0);
}

/** Only the built-in reviewers share a revision budget. Custom steps and human decisions each have their own. */
export function sendBackUsed(run: WorkflowRun, stepId: string) {
  if (run.team?.mode === "implementation") {
    const ids = reviewers(run);
    if (ids.has(stepId)) return reviewUsed(run, ids);
  }
  return run.steps.find((s) => s.stepId === stepId)?.sendBackUsed ?? 0;
}

/** A delegate can give one specialist several tasks. Those tasks share the recipient's budget. */
export function discussionBudgets(run: WorkflowRun) {
  const team = run.team;
  const budgets = new Map<string, { title: string; used: number; limit: number }>();
  if (!team?.selection || !run.template.team?.consensus) return budgets;
  const steps = new Map(run.template.steps.map(s => [s.id, s]));
  if (!steps.get(TEAM.synthesis)?.sendBack.length) return budgets;
  const states = new Map(run.steps.map(s => [s.stepId, s]));
  team.selection.forEach((id, index) => {
    const step = steps.get(id);
    if (!step) return;
    const role = team.assignments?.[index]?.role ?? id;
    const budget = budgets.get(role) ?? {
      title: team.members?.find(m => m.roleId === role)?.title ?? step.title, used: 0, limit: step.sendBackLimit,
    };
    budget.used += states.get(id)?.sentBack ?? 0;
    budgets.set(role, budget);
  });
  return budgets;
}

/** Only the coordinator's current round can ask for a decision about conflicting reports. */
export function discussionState(run: WorkflowRun) {
  const team = run.team;
  if (!team || !run.template.team?.consensus || team.policy?.route === "direct" ||
    (team.mode === "custom" && !run.template.team.customCoordination) || !team.selection) return null;
  if (team.selection.length < 2) return run.status === "done" ? { skipped: true as const } : null;
  const synthesis = run.steps.find(s => s.stepId === TEAM.synthesis);
  if (!synthesis || !synthesis.rounds) return null;
  const deciding = run.attention.some(a => a.stepId === TEAM.synthesis && a.remedy === "decide");
  const notes = team.sendBackNotes.filter(n => n.fromStep === TEAM.synthesis && n.round === synthesis.sendBackUsed);
  if (!deciding && !notes.length) return null;
  const names = new Map(run.template.steps.map(s => [s.id, s.title]));
  const states = new Map(run.steps.map(s => [s.stepId, s]));
  const byStep = new Map(notes.map(note => [note.toStep, note]));
  const budgets = discussionBudgets(run);
  const rows = team.selection.map((id, index) => ({
    id, title: names.get(id) ?? id, state: states.get(id), feedback: byStep.get(id),
    budget: budgets.get(team.assignments?.[index]?.role ?? id),
  }));
  return { skipped: false as const, deciding, synthesis, rows };
}

/** Never infer host verification from a role's title or a successful review. */
export function verificationState(run: WorkflowRun) {
  const evidence = run.team?.evidence;
  if (evidence?.failure) return "failed";
  if (evidence?.exitCode == null) return "not_run";
  return evidence.exitCode === 0 ? "passed" : "failed";
}

export function usesTeamRoute(run: WorkflowRun) {
  return !!run.team && run.team.mode !== "custom";
}

/** Mirror WorkflowRun::delivery_steps. Follow only forward dependencies through human gates. */
export function deliverySteps(run: WorkflowRun): WorkflowStep[] {
  const { steps } = run.template;
  if (run.team) {
    const id = run.team.resultStep ?? (run.team.mode === "implementation" ? TEAM.author : undefined);
    if (id) return steps.filter(step => step.id === id);
    if (run.team.mode !== "custom") return [];
  }
  const parents = new Map<string, WorkflowStep[]>();
  const stack: WorkflowStep[] = [];
  for (const step of steps) {
    if (!step.next.length) stack.push(step);
    for (const id of step.next) {
      const upstream = parents.get(id);
      if (upstream) upstream.push(step);
      else parents.set(id, [step]);
    }
  }
  const seen = new Set<string>();
  while (stack.length) {
    const step = stack.pop()!;
    if (seen.has(step.id)) continue;
    seen.add(step.id);
    if (step.kind === "human") stack.push(...(parents.get(step.id) ?? []));
  }
  return steps.filter(s => seen.has(s.id) && s.kind === "agent" && (!run.team || s.id !== TEAM.coordinator));
}

/** The host sends completed reports, with the deliverables first and no planning turn. */
export function teamReports(run: WorkflowRun) {
  if (!run.team || run.status !== "done") return [];
  const delivery = new Set(deliverySteps(run).map(step => step.id));
  const states = new Map(run.steps.map(state => [state.stepId, state]));
  const truncatedIds = new Set(run.team.truncated);
  const reports = [];
  const supporting = [];
  for (const step of run.template.steps) {
    const state = states.get(step.id);
    if (step.kind !== "agent" || state?.status !== "done" ||
      (step.id === TEAM.coordinator && run.team.resultStep !== step.id)) continue;
    const truncated = truncatedIds.has(step.id);
    if (!state.result?.trim() && !truncated) continue;
    const report = { step, state, truncated, delivery: delivery.has(step.id) };
    if (report.delivery) reports.push(report);
    else supporting.push(report);
  }
  return reports.concat(supporting);
}

/** Bind a read to one completed run, preserving the report order used for sending. */
export function deliveryFor(run: WorkflowRun, result: WorkflowDelivery | null) {
  if (!run.team || run.status !== "done" || result?.runId !== run.id || result.runVersion !== run.updatedAt ||
    !Array.isArray(result.reports)) return null;
  const expected = teamReports(run);
  if (expected.length !== result.reports.length || !expected.every(({step, delivery}, i) => {
    const report = result.reports[i];
    return report?.stepId === step.id && report.terminal === delivery && typeof report.body === "string" &&
      typeof report.title === "string" && typeof report.truncated === "boolean" &&
      Array.isArray(report.links) && report.links.every(link => typeof link === "string");
  })) return null;
  return result.reports;
}

export function specialistKey(t: WorkflowTemplate, id: string) {
  const links = t.team?.specialistLinks;
  return links && Object.hasOwn(links, id) ? links[id]! : [t.id,id,t.updatedAt].join(":");
}

type SpecialistSource = {
  template: WorkflowTemplate;
  step: WorkflowStep;
  alias?: string;
  category?: string;
  names: string[];
};

/** Only roster roles are callable. The editor can also link a delivery step, which has no directory metadata. */
export function specialistSources(templates: WorkflowTemplate[], editingId?: string) {
  const sources = new Map<string, SpecialistSource>();
  for (const template of templates) {
    const team = template.team;
    if (!team || template.id === editingId) continue;
    for (const step of team.specialists) {
      const key = specialistKey(template, step.id);
      const alias = team.specialistAliases && Object.hasOwn(team.specialistAliases, step.id) ? team.specialistAliases[step.id] : undefined;
      const category = team.specialistTypes && Object.hasOwn(team.specialistTypes, step.id) ? team.specialistTypes[step.id] : undefined;
      const source = sources.get(key);
      if (source) {
        source.names.push(template.name);
        source.alias ??= alias;
        source.category ??= category;
      } else sources.set(key, { template, step, alias, category, names: [template.name] });
    }
  }
  // Collect these second so changing template order never makes a step mask a shared role.
  if (editingId) for (const template of templates) {
    if (!template.team || template.id === editingId) continue;
    for (const step of template.steps) {
      if (step.kind !== "agent" || !step.prompt.trim()) continue;
      const key = specialistKey(template, step.id);
      const source = sources.get(key);
      if (source) source.names.push(template.name);
      else sources.set(key, { template, step, names: [template.name] });
    }
  }
  return sources;
}

export function specialistRoster(t: WorkflowTeam, mode: WorkflowTeamMode) {
  return t.specialists.filter(s => !t.specialistModes || !Object.hasOwn(t.specialistModes, s.id) || t.specialistModes[s.id] === mode);
}

export function canCoordinate(team: WorkflowTeam, mode: WorkflowTeamMode, route: TeamRoute, specialistId?: string) {
  return !specialistId && !team.profileOnly && route !== "direct" && (mode !== "custom" || !!team.customCoordination);
}

export type SpecialistDraft = { requiredSpecialists?: string[]; limits?: Record<string, string> };

/** An absent list inherits the saved pins. An explicit empty list clears them for this launch. */
export function launchSpecialists(team: WorkflowTeam, mode: WorkflowTeamMode, route: TeamRoute, draft: SpecialistDraft, specialistId?: string) {
  const roster = canCoordinate(team, mode, route, specialistId) ? specialistRoster(team, mode) : [];
  const pins = draft.requiredSpecialists ?? team.requiredSpecialists ?? [];
  const required = roster.filter(s => pins.includes(s.id)).map(s => s.id);
  const changed = roster.some(s => required.includes(s.id) !== !!team.requiredSpecialists?.includes(s.id));
  const limits: [string, number][] = [];
  let valid = true;
  for (const step of roster) {
    const value = draft.limits && Object.hasOwn(draft.limits, step.id) ? draft.limits[step.id] : undefined;
    if (!value) continue;
    if (!/^\d+$/.test(value) || Number(value) > 100) valid = false;
    else if (Number(value) !== step.sendBackLimit) limits.push([step.id, Number(value)]);
  }
  const overrides = {
    ...(changed && { requiredSpecialists: required }),
    ...(limits.length > 0 && { specialistLimits: Object.fromEntries(limits) }),
  };
  return { roster, required, overrides, valid };
}

/** Rust serializes maps in key order. Compare their entries, including explicit zero limits. */
export function matchesPolicy(requested?: TeamPolicy, returned?: TeamPolicy) {
  if (!requested || !returned) return requested === returned;
  const limits = requested.specialistLimits;
  const actual = returned.specialistLimits;
  return requested.route === returned.route && requested.consensus === returned.consensus &&
    requested.check === returned.check && requested.maxRevisions === returned.maxRevisions &&
    JSON.stringify(requested.review) === JSON.stringify(returned.review) &&
    JSON.stringify(requested.access) === JSON.stringify(returned.access) &&
    JSON.stringify(requested.writers) === JSON.stringify(returned.writers) &&
    JSON.stringify(requested.requiredSpecialists) === JSON.stringify(returned.requiredSpecialists) &&
    (limits && actual ? Object.keys(limits).length === Object.keys(actual).length &&
      Object.entries(limits).every(([id, limit]) => Object.hasOwn(actual, id) && actual[id] === limit) : limits === actual);
}

export function canConsult(team: WorkflowTeam) {
  return specialistRoster(team, "analysis").length >= 2;
}

export function launchModes(template: WorkflowTemplate): WorkflowTeamMode[] {
  return template.team?.custom && template.steps.length ? ["analysis", "implementation", "custom"] : ["analysis", "implementation"];
}

export function currentReview(run: WorkflowRun) {
  const ids = reviewers(run);
  const active = run.steps.find(s => ids.has(s.stepId) && (isActive(s.status) || isWaiting(s.status)));
  return active && run.template.steps.find(step => step.id === active.stepId);
}

/** A stage that has not happened yet is pending. One the plan left out is skipped. */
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
  else {
    if (status(TEAM.synthesis)) stages.push(stage(TEAM.synthesis, t("team.exchange"), [TEAM.synthesis]));
    for (const id of [TEAM.author, TEAM.verifier, currentReview(run)?.id ?? TEAM.reviewer, TEAM.acceptance]) stages.push(stage(id, title(id), [id]));
  }
  return stages;
}

/** A short label for a saved team in lists: its specialists. */
export function teamSummary(team: WorkflowTeam, t: T) {
  return `${t("team.role.coordinator")} · ${t("team.roles", { n: team.specialists.length })} · ${t("team.delivery")}`;
}
