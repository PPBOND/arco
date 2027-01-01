import assert from "node:assert/strict";
import test from "node:test";
import {
  accountKey, accountLabel, blankTeam, canConsult, currentReview, deliveryFor, deliverySteps, discussionBudgets, discussionState, effectiveStep, launchModes,
  launchSpecialists, matchesPolicy, menuKey, parseTeam, previewKey, reviewUsed, sendBackUsed, shareTeam,
  specialistKey, specialistRoster, specialistSources, teamReports, teamRoute, teamStages, usesTeamRoute, verificationState,
} from "../src/components/workflow/team.ts";

test("portable roles round trip without agent, access or execution settings", () => {
  const t = k => k;
  const draft = blankTeam(t, "secret-agent");
  draft.team.author.options = { permission: "secret-access" };
  const text = shareTeam(draft);
  assert.ok(!text.includes("secret-"));
  const imported = parseTeam(text, t, "local");
  assert.equal(imported.team.author.agentId, "local");
  assert.equal(shareTeam(imported), text);
  assert.equal(parseTeam(text.replace('"code"', '"review"'), t, "local"), null);
  assert.equal(parseTeam(text.replace("{", '{"check":"no",'), t, "local"), null);
});

const template = { id: "team-1", updatedAt: 7 };

test("delivery is scoped to the completed run version and follows the same order as the host", () => {
  const run = {
    id: "run", status: "done", updatedAt: 32, team: { mode: "analysis", resultStep: "synthesis", truncated: ["synthesis"] },
    template: { steps: ["code", "synthesis"].map(id => ({id, kind: "agent", title: id})) },
    steps: ["code", "synthesis"].map(stepId => ({stepId, status: "done", result:"summary"})),
  };
  const reports = teamReports(run).map(({step,delivery}) => ({
    stepId:step.id, title:step.title, terminal:delivery, body:"evidence from the middle", links:["docs/plan.md"], truncated:false,
  }));
  const response = { runId:run.id, runVersion:run.updatedAt, reports };
  assert.deepEqual(deliveryFor(run,response),reports);
  assert.equal(deliveryFor(run,response)[0].body,"evidence from the middle");
  for (const invalid of [null,{...response,runId:"other"},{...response,runVersion:31},
    {...response,reports:reports.toReversed()},{...response,reports:[reports[0],reports[0]]},
    {...response,reports:[{...reports[0],terminal:false},reports[1]]}]) assert.equal(deliveryFor(run,invalid),null);
  assert.equal(deliveryFor({...run,status:"running"},response),null);
  assert.equal(run.steps[1].result,"summary");
});

test("discussion highlights only the current exchange and skips a single report", () => {
  const template = blankTeam(k=>k,"codex");
  template.team.consensus = true;
  template.steps = teamRoute(template.team, "analysis");
  const run = {
    template, team:{ mode:"analysis", selection:["code","tests"], sendBackNotes:[] },
    attention:[], status:"running",
    steps:template.steps.map(step=>({stepId:step.id,rounds:1,sentBack:step.id==="tests"?2:0,sendBackUsed:step.id==="synthesis"?2:0})),
  };
  assert.equal(discussionState(run), null);
  run.attention.push({stepId:"synthesis",remedy:"decide"});
  assert.equal(discussionState(run).deciding,true);
  run.team.sendBackNotes.push({fromStep:"synthesis", toStep:"code", round:1,comments:["old"]},
    {fromStep:"synthesis", toStep:"tests", round:2,comments:["cite the retry log"]});
  const state=discussionState(run);
  assert.equal(state.rows[0].feedback,undefined);
  assert.deepEqual(state.rows[1].feedback.comments,["cite the retry log"]);
  assert.equal(state.rows[1].budget.used,2);
  run.team.selection=["tests"];
  run.status="done";
  assert.deepEqual(discussionState(run),{skipped:true});
  run.team.policy={route:"direct"};
  assert.equal(discussionState(run),null);
});

test("only a recorded successful host command can count as a passed host check", () => {
  const run = {status:"done",team:{passedReviews:1}};
  assert.equal(verificationState(run),"not_run");
  run.team.evidence={exitCode:null};
  assert.equal(verificationState(run),"not_run");
  run.team.evidence={exitCode:2};
  assert.equal(verificationState(run),"failed");
  run.team.evidence={exitCode:0,failure:"invalid snapshot"};
  assert.equal(verificationState(run),"failed");
  run.team.evidence={exitCode:0};
  assert.equal(verificationState(run),"passed");
});

test("only saved custom teams offer the graph, and only custom launches use it", () => {
  const fixed = blankTeam((key) => key, "codex");
  assert.deepEqual(launchModes(fixed), ["analysis", "implementation"]);
  fixed.team.custom = true;
  assert.deepEqual(launchModes(fixed), ["analysis", "implementation"]);
  fixed.steps = [{ id: "draft" }];
  assert.deepEqual(launchModes(fixed), ["analysis", "implementation", "custom"]);
  for (const mode of launchModes(fixed)) {
    assert.equal(usesTeamRoute({ template: fixed, team: { mode } }), mode !== "custom");
  }
  assert.equal(usesTeamRoute({ template: { steps: fixed.steps } }), false);
  fixed.team.custom = false;
  assert.deepEqual(launchModes(fixed), ["analysis", "implementation"]);
});

test("custom reviewers and human gates never borrow another step's send-back count", () => {
  const steps = ["first", "second", "gate"].map((id) => ({
    id, kind: id === "gate" ? "human" : "agent", sendBack: ["draft"], sendBackLimit: 1,
  }));
  const run = {
    template: { steps }, team: { mode: "custom", members: steps.map(({id}) => ({roleId: id, role: "custom"})) },
    steps: steps.map(({id}) => ({ stepId: id, sendBackUsed: id === "first" ? 1 : 0 })),
  };
  assert.equal(sendBackUsed(run, "second"), 0);
  assert.equal(sendBackUsed(run, "gate"), 0);
  run.steps[1].sendBackUsed = 1;
  assert.equal(sendBackUsed(run, "second") + 1, 2);
  assert.equal(sendBackUsed(run, "gate"), 0);
});

test("direct runs skip planning and report active topic and aggregate revision count", () => {
  const steps = ["author", "verify", "review-topic-1", "review", "accept"].map((id) => ({
    id, title: id, kind: id === "accept" ? "human" : "agent", sendBack: id === "author" || id === "verify" ? [] : ["author"],
  }));
  const run = { template: {steps}, team: {mode:"implementation", selection:[]}, steps: steps.map(({id}) =>
    ({stepId:id, status:id === "review-topic-1" ? "running" : "pending", sendBackUsed: id.startsWith("review") || id === "accept" ? 1 : 0})) };
  assert.equal(currentReview(run).id, "review-topic-1");
  assert.equal(reviewUsed(run), 2);
  run.team.members = steps.map(({id}) => ({roleId: id, role: id.startsWith("review") ? "reviewer" : id}));
  assert.equal(sendBackUsed(run, "review-topic-1"), 2);
  assert.equal(sendBackUsed(run, "accept"), 1);
  assert.deepEqual(teamStages(run, (key) => key).filter((s) => s.state !== "skipped").map((s) => s.key),
    ["author", "verify", "review-topic-1", "accept"]);
});
test("two discussion rounds and one manual return do not turn one review credit into four", () => {
  const template = blankTeam(k => k, "codex");
  template.team.consensus = true;
  template.team.reviewer.sendBackLimit = 1;
  template.steps = teamRoute(template.team, "implementation");
  const used = { synthesis: 2, review: 1, accept: 1 };
  const run = {
    template, team: { mode: "implementation", selection: ["code", "tests"], assignments: [] },
    steps: template.steps.map(({ id }) => ({
      stepId: id, sendBackUsed: used[id] ?? 0, sentBack: id === "code" ? 2 : 0,
      status: id === "synthesis" ? "running" : "pending",
    })).reverse(),
  };
  // A rosterless snapshot still identifies the revision edges by their target.
  assert.equal(reviewUsed(run), 1);
  assert.equal(sendBackUsed(run, "review") + 1, 2);
  assert.equal(currentReview(run), undefined);
  run.team.members = template.steps.map(({ id }) => ({ roleId: id, role: id === "review" ? "reviewer" : id }));
  run.steps.find(s => s.stepId === "review").status = "needs_attention";
  assert.equal(currentReview(run).id, "review");
  assert.equal(sendBackUsed(run, "review"), 1);
  assert.equal(sendBackUsed(run, "review") + 1, 2);
  assert.equal(sendBackUsed(run, "synthesis"), 2);
  assert.equal(sendBackUsed(run, "accept"), 1);
  assert.equal(discussionBudgets(run).get("code").used, 2);
  assert.deepEqual(teamStages(run, k => k).map(s => s.key),
    ["plan", "specialists", "synthesis", "author", "verify", "review", "accept"]);
  run.team.assignments = [{ role: "one" }, { role: "one" }];
  run.steps.find(s => s.stepId === "tests").sentBack = 1;
  assert.equal(discussionBudgets(run).size, 1);
  assert.equal(discussionBudgets(run).get("one").used, 3);
});

const signedIn = (account) => [{ id: "codex", auth: { account } }, { id: "claude", auth: { account: "c@example.com" } }];

test("role menus are read per agent, project and account", () => {
  const base = menuKey("codex", "/work/a", "a@example.com");
  assert.equal(menuKey("codex", "/work/a", "a@example.com"), base);
  // Another account of the same agent, or another project, never reuses the read.
  assert.notEqual(menuKey("codex", "/work/a", "b@example.com"), base);
  assert.notEqual(menuKey("codex", "/work/b", "a@example.com"), base);
  // Without a project or an account the key says so rather than borrowing one.
  assert.equal(menuKey("codex", null, null), menuKey("codex", "", ""));
  assert.notEqual(menuKey("codex", null, null), base);
});

test("a running team shows the model its session switched to, else the confirmed one", () => {
  const step = { id: "author", agentId: "codex", options: { model: "saved" } };
  const member = { roleId: "author", agentId: "codex", options: { model: "confirmed" } };
  const run = (settings) => ({ team: { members: [member], settings } });
  assert.equal(effectiveStep(run({}), step).options.model, "confirmed");
  assert.equal(effectiveStep(run({ author: { model: "switched" } }), step).options.model, "switched");
  assert.equal(effectiveStep({ team: undefined }, step).options.model, "saved");
});

test("a launch preview is checked again when an agent signs in to another account", () => {
  const before = previewKey(template, "/work/a", "analysis", {}, signedIn("a@example.com"));
  assert.equal(previewKey(template, "/work/a", "analysis", {}, signedIn("a@example.com")), before);
  assert.notEqual(previewKey(template, "/work/a", "analysis", {}, signedIn("b@example.com")), before);
  assert.notEqual(previewKey(template, "/work/b", "analysis", {}, signedIn("a@example.com")), before);
  assert.notEqual(previewKey(template, "/work/a", "analysis", { coordinator: "gpt" }, signedIn("a@example.com")), before);
});

test("Antigravity sign-ins with the same plan invalidate the preview and menu without displaying the verifier", () => {
  const verifier = "AGY · " + "a".repeat(32);
  for (const id of ["antigravity", "antigravity-0123456789abcdef"]) {
    const agent = email => ({ id, name: "Work", auth: { account: "Pro", email, state: "ok" } });
    const first = agent("first@example.test");
    const second = agent("second@example.test");
    const key = a => previewKey(template, "/work", "analysis", {}, [a]);
    assert.notEqual(key(first), key(second));
    assert.notEqual(key(first), key(agent(undefined)));
    assert.notEqual(menuKey(id, "/work", accountKey(first)), menuKey(id, "/work", accountKey(second)));
    assert.equal(accountLabel(verifier, first), "Pro");
    assert.equal(accountLabel(verifier, { ...first, auth: { account: null } }), "Work");
    assert.equal(accountLabel(verifier, { ...first, auth: { account: first.auth.email } }), "Work");
    assert.equal(accountLabel(verifier, { name: verifier, auth: { account: verifier } }), null);
    assert.equal(accountLabel(verifier), null);
    assert.equal(accountLabel("Personal", first), "Personal");
  }
});

test("participation and links are independent of specialist names", () => {
  const template = blankTeam(k => k, "antigravity");
  const team = template.team;
  const [a,b] = team.specialists;
  b.title = a.title;
  team.specialistModes = {[a.id]:"analysis", [b.id]:"implementation"};
  assert.deepEqual(specialistRoster(team,"analysis"),[a]);
  assert.deepEqual(specialistRoster(team,"implementation"),[b]);
  assert.ok(!teamRoute(team,"implementation").some(s=>s.id===a.id));
  assert.notEqual(specialistKey(template,a.id),specialistKey(template,b.id));
  team.specialistLinks = {[a.id]: "private-link"};
  assert.equal(specialistKey(template,a.id),"private-link");
  team.custom=true;
  template.steps=[{...a,id:"first",next:["gate"]},{...b,id:"gate",kind:"human",agentId:null,sendBack:["first"]}];
  const text=shareTeam(template);
  assert.ok(!text.includes("private-link"));
  const draft=parseTeam(text,k=>k,"local");
  assert.deepEqual(draft.team.specialistModes,team.specialistModes);
  assert.equal(draft.steps[0].agentId,"local");
  assert.equal(draft.steps[1].agentId,null);
  assert.equal(shareTeam(draft),text);
  const bad=JSON.parse(text);
  bad.steps[1].next=["first"];
  assert.equal(parseTeam(JSON.stringify(bad),k=>k,"local"),null);
});

test("consultation counts analysis specialists, not the coordinator, synthesis, or distinct providers", () => {
  const { team } = blankTeam(k => k, "codex");
  const [first, second] = team.specialists;
  assert.equal(canConsult(team), true);
  team.specialistModes = { [first.id]: "implementation" };
  assert.equal(canConsult(team), false);
  team.specialistModes[second.id] = "implementation";
  assert.equal(canConsult(team), false);
  team.specialistModes = { [second.id]: "analysis" };
  assert.equal(canConsult(team), true);
});

test("names, categories and mandatory roles survive portable sharing without link keys", () => {
  const t = k => k;
  const draft = blankTeam(t, "codex");
  const id = draft.team.specialists[0].id;
  Object.assign(draft.team, {
    requiredSpecialists: [id], specialistAliases: {[id]:"Scout"},
    specialistTypes: {[id]:"Design"}, specialistLinks: {[id]:"private-key"},
  });
  const text = shareTeam(draft);
  assert.ok(!text.includes("private-key"));
  assert.equal(shareTeam(parseTeam(text,t,"local")),text);
  for (const requiredSpecialists of [[id,id],["unknown"]]) {
    assert.equal(parseTeam(JSON.stringify({...JSON.parse(text),requiredSpecialists}),t,"local"), null);
  }
});

test("custom dispatch, exchange and specialist categories survive sharing", () => {
  const template = blankTeam(k => k, "codex");
  const team = template.team;
  const [a, b] = team.specialists;
  template.steps = [{ ...team.author, id: "deliver", next: [] }];
  team.custom = true;
  team.specialistModes = { [a.id]: "custom", [b.id]: "analysis" };
  team.specialistTypes = { [a.id]: "Storage design" };
  team.consensus = true;
  for (const enabled of [true, false, undefined]) {
    team.customCoordination = enabled;
    const saved = parseTeam(shareTeam(template), k => k, "local");
    assert.equal(saved.team.customCoordination, enabled);
    assert.equal(saved.team.consensus, true);
    assert.deepEqual(saved.team.specialistTypes, team.specialistTypes);
    assert.deepEqual(specialistRoster(saved.team, "custom").map(s => s.id), [a.id]);
  }
});

test("the chat directory can contain only standalone specialists and deduplicates by link, never by name", () => {
  const standalone = blankTeam(k => k, "codex");
  const [role] = standalone.team.specialists;
  standalone.team = { ...standalone.team, profileOnly: true, specialists: [role], specialistAliases: { code: "Scout" }, specialistTypes: { code: "Design" } };
  const linked = blankTeam(k => k, "codex");
  const key = specialistKey(standalone, role.id);
  linked.team.specialistLinks = { code: key };
  linked.team.specialists[1].title = role.title;
  assert.equal(specialistSources([]).size, 0);
  assert.equal(specialistSources([{ id: "ordinary", steps: [] }]).size, 0);
  assert.equal(specialistSources([standalone]).get(key).template, standalone);
  assert.equal(specialistSources([linked]).size, 2);
  for (const templates of [[standalone, linked], [linked, standalone]]) {
    const entries = specialistSources(templates);
    assert.equal(entries.size, 2);
    assert.equal(entries.get(key).alias, "Scout");
    assert.equal(entries.get(key).category, "Design");
  }
});

test("a linked delivery step cannot hide a directory role's alias or category in either template order", () => {
  const source = blankTeam(k => k, "codex");
  const graph = blankTeam(k => k, "claude");
  const key = specialistKey(source, "code");
  source.team.specialistAliases = { code: "Scout" };
  source.team.specialistTypes = { code: "Tests" };
  graph.steps = [{ ...graph.team.author, id: "custom-step" }];
  graph.team.specialistLinks = { "custom-step": key };
  assert.equal(specialistSources([graph]).has(key), false);
  for (const templates of [[graph, source], [source, graph]]) {
    const entry = specialistSources(templates, "editing").get(key);
    assert.equal(entry.step, source.team.specialists[0]);
    assert.equal(entry.alias, "Scout");
    assert.equal(entry.category, "Tests");
    assert.equal(entry.names.length, 2);
    assert.equal(specialistSources(templates, source.id).get(key).step, graph.steps[0]);
  }
});

test("launch pins replace just this mode's roster and limits keep zero without mutating the team", () => {
  const { team } = blankTeam(k => k, "codex");
  team.specialists.push({ ...team.specialists[0], id: "data" });
  team.specialistModes = { tests: "implementation", data: "analysis" };
  team.requiredSpecialists = ["tests", "code"];
  const original = structuredClone(team);
  const draft = { requiredSpecialists: ["data"], limits: { tests: "101", code: "0", data: "100" } };
  for (const route of ["adaptive", "delegate", "consult", "parallel_review"]) {
    const inherited = launchSpecialists(team, "analysis", route, {});
    assert.deepEqual(inherited.required, ["code"]);
    assert.deepEqual(inherited.overrides, {});
    const plan = launchSpecialists(team, "analysis", route, draft);
    assert.equal(plan.valid, true);
    assert.deepEqual(plan.overrides, { requiredSpecialists: ["data"], specialistLimits: { code: 0, data: 100 } });
    assert.deepEqual(launchSpecialists(team, "analysis", route, { requiredSpecialists: [] }).overrides, { requiredSpecialists: [] });
    assert.deepEqual(launchSpecialists(team, "analysis", route, { requiredSpecialists: ["code"], limits: { code: "3" } }).overrides, {});
  }
  assert.deepEqual(launchSpecialists(team, "implementation", "adaptive", {}).required, ["code", "tests"]);
  for (const value of ["-1", "101", "1.5", "1e1", " "]) {
    assert.equal(launchSpecialists(team, "implementation", "delegate", { limits: { tests: value } }).valid, false);
  }
  assert.deepEqual(team, original);
});

test("launch overrides are unavailable to solo, direct and uncoordinated custom runs", () => {
  const { team } = blankTeam(k => k, "codex");
  const draft = { requiredSpecialists: ["code"], limits: { code: "0" } };
  team.custom = true;
  assert.deepEqual(launchSpecialists(team, "custom", "adaptive", draft).overrides, {});
  assert.deepEqual(launchSpecialists(team, "implementation", "direct", draft).overrides, {});
  team.customCoordination = true;
  const custom = launchSpecialists(team, "custom", "delegate", draft);
  assert.deepEqual(custom.overrides, { requiredSpecialists: ["code"], specialistLimits: { code: 0 } });
  assert.deepEqual(launchSpecialists(team, "custom", "adaptive", draft, "code").overrides, {});
  team.profileOnly = true;
  assert.deepEqual(launchSpecialists(team, "custom", "adaptive", draft).overrides, {});
});

test("a preview must echo even empty pin overrides and zero limits regardless of map order", () => {
  const policy = { route: "adaptive", review: "until_pass", requiredSpecialists: [], specialistLimits: { tests: 1, code: 0 } };
  assert.equal(matchesPolicy(policy, { ...policy, specialistLimits: { code: 0, tests: 1 } }), true);
  for (const change of [
    { requiredSpecialists: undefined }, { requiredSpecialists: ["code"] }, { specialistLimits: undefined },
    { specialistLimits: { tests: 1 } }, { specialistLimits: { tests: 1, code: 1 } }, { route: "delegate" },
  ]) assert.equal(matchesPolicy(policy, { ...policy, ...change }), false);
  assert.equal(matchesPolicy(policy, undefined), false);
});

test("custom delivery follows terminal branches through shared human gates, ignoring back edges and array position", () => {
  const node = (id, next = [], kind = "agent") => ({ id, title: id, next, kind, sendBack: kind === "human" ? ["a"] : [] });
  const steps = [
    node("coordinator", ["a"]), node("a", ["inserted", "second"]), node("b", ["gate", "gate-2"]),
    node("second", ["gate"]), node("gate", ["gate-2"], "human"), node("gate-2", [], "human"),
    node("independent"), node("inserted", ["b"]),
  ];
  const run = {
    template: { steps }, team: { mode: "custom", truncated: ["b"] }, status: "done",
    steps: steps.map(({ id }) => ({ stepId: id, status: "done", result: id })).reverse(),
  };
  assert.deepEqual(deliverySteps(run).map(s => s.id), ["b", "second", "independent"]);
  const reports = teamReports(run);
  assert.deepEqual(reports.map(r => r.state.result), ["b", "second", "independent", "a", "inserted"]);
  assert.equal(reports[0].truncated, true);
  assert.deepEqual(reports.filter(r => r.delivery).map(r => r.step.id), ["b", "second", "independent"]);
  run.steps.find(s => s.stepId === "a").status = "pending";
  run.steps.find(s => s.stepId === "inserted").result = "  ";
  assert.equal(teamReports(run).length, 3);
  run.status = "running";
  assert.deepEqual(teamReports(run), []);
});

test("built-in deliveries use the selected analysis answer or implementation author", () => {
  const template = blankTeam(k => k, "codex");
  const run = { template, team: { mode: "analysis", resultStep: "coordinator" } };
  template.steps = teamRoute(template.team, "analysis");
  assert.deepEqual(deliverySteps(run).map(s => s.id), ["coordinator"]);
  run.team.resultStep = "synthesis";
  assert.deepEqual(deliverySteps(run).map(s => s.id), ["synthesis"]);
  delete run.team.resultStep;
  assert.deepEqual(deliverySteps(run), []);
  run.team.mode = "implementation";
  template.steps = teamRoute(template.team, "implementation");
  assert.deepEqual(deliverySteps(run).map(s => s.id), ["author"]);
  template.team.consensus = true;
  run.team.mode = "custom";
  template.steps = teamRoute(template.team, "custom", [{ ...template.team.author, id: "ship" }]);
  assert.deepEqual(template.steps.find(s => s.id === "synthesis").next, ["ship"]);
  assert.deepEqual(deliverySteps(run).map(s => s.id), ["ship"]);
});
