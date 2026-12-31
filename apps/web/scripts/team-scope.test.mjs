import assert from "node:assert/strict";
import test from "node:test";
import { blankTeam, shareTeam, parseTeam } from "../src/components/workflow/team.ts";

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
import { effectiveStep, launchModes, menuKey, previewKey, currentReview, reviewUsed, sendBackUsed, teamStages, usesTeamRoute } from "../src/components/workflow/team.ts";

const template = { id: "team-1", updatedAt: 7 };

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
