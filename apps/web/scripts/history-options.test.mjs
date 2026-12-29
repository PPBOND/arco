import assert from "node:assert/strict";
import test from "node:test";
import { hasModelChoices, hasStepAccess, historyOptions, mergeHistoryOptions } from "../src/components/chat/historyOptions.ts";
import { isAccessOption, partitionOptions } from "../src/components/chat/composerOptions.ts";

const thread = { id: "codex-profile:t", agentId: "codex-profile", cwd: "/work", model: "prior" };
const codex = { kind: "codex" };
const option = (id, category, currentValue, choices) => ({
  id, name: id, category, currentValue, choices: choices.map((value) => ({ name: value, value })),
});
const model = option("model", "model", "prior", ["default", "prior"]);
const effort = option("effort", "thought_level", "medium", ["low", "medium", "high"]);
const tier = option("serviceTier", "other", "default", ["default", "priority"]);
const mode = option("mode", "mode", "default", ["default", "plan"]);
const permissions = option("permissions", "mode", "full-access", ["workspace", "full-access"]);
const approval = option("approvalPolicy", "mode", "never", ["on-request", "never"]);
// What the host answers for a thread: its own effort, and a speed that only Codex knows.
const catalogue = { options: [mode, approval, permissions, { ...tier, currentValue: "" }, model, { ...effort, currentValue: "high" }] };
const ids = (options) => options.map((entry) => entry.id);

test("workflow access keeps approval and shared permission modes separate from planning and child tools", () => {
  const collaboration = { ...mode, name: "Collaboration mode" };
  const child = option("arcoChildSessions", "mode", "disabled", ["enabled", "disabled"]);
  assert.deepEqual(ids([model, effort, tier, collaboration, permissions, approval, child].filter(isAccessOption)),
    ["permissions", "approvalPolicy"]);
  assert.ok(isAccessOption(option("mode", "mode", "auto", ["plan", "auto", "full-access"])));
  assert.ok(isAccessOption(option("access", "other", "ask", ["ask", "never"])));
  assert.ok(!isAccessOption({ ...permissions, choices: [] }));
});

test("a dormant step fills missing access independently of its model and keeps explicit sandbox choices", async () => {
  const sandbox = option("sandbox", "mode", "read-only", ["read-only", "workspace-write"]);
  const saved = [model, sandbox, { ...approval, currentValue: "on-request", choices: [] }];
  assert.equal(hasStepAccess(codex, saved), false);
  const available = await historyOptions(thread, codex, true, async () => ({ options: [model, approval, permissions] }), true);
  const options = mergeHistoryOptions(saved, available, true);
  assert.deepEqual(ids(options), ["model", "sandbox", "approvalPolicy"]);
  assert.deepEqual(options.map((o) => o.currentValue), ["prior", "read-only", "on-request"]);
  assert.equal(hasStepAccess(codex, options), true);
  assert.equal(hasStepAccess(codex, [approval]), false);
  assert.equal(hasStepAccess(codex, [permissions]), false);
});

test("an empty sandbox does not block the other spelling or adopt a new session's access", async () => {
  const sandbox = option("sandbox", "mode", "read-only", ["read-only", "danger-full-access"]);
  for (const [old, fresh] of [[sandbox, permissions], [permissions, sandbox]]) {
    const confirmed = { ...old, choices: [] };
    const loaded = await historyOptions(thread, codex, true, async () => ({ options: [fresh] }), true);
    const result = mergeHistoryOptions([confirmed, approval], loaded, true);
    assert.deepEqual(result, [confirmed, approval, { ...fresh, currentValue: "" }]);
    assert.ok(hasStepAccess(codex, result));
    assert.deepEqual(mergeHistoryOptions(result, loaded, true), result);
  }
});

test("a step can explicitly load ACP access without adopting the default or requiring a model", async () => {
  const acp = { kind: "acp" };
  const access = option("access", "other", "never", ["ask", "never"]);
  assert.equal(hasStepAccess(acp, [model]), false);
  assert.deepEqual(await historyOptions(thread, acp, false, assert.fail, true), []);
  const loaded = await historyOptions(thread, acp, true, async (params) => {
    assert.deepEqual(params, { agentId: thread.agentId, threadId: thread.id, cwd: thread.cwd, prepare: true });
    return { options: [access, effort] };
  }, true);
  assert.deepEqual(loaded, [{ ...access, currentValue: "" }]);
  assert.ok(hasStepAccess(acp, loaded));
});

test("detached Codex shows all six controls without assuming new-session settings", async () => {
  const options = await historyOptions(thread, codex, false, async (params) => {
    assert.deepEqual(params, { agentId: thread.agentId, threadId: thread.id, cwd: thread.cwd, selected: { model: "prior" } });
    return catalogue;
  });
  const { primary, extra } = partitionOptions(options);
  assert.deepEqual(ids(primary), ["model", "effort", "serviceTier", "mode", "permissions", "approvalPolicy"]);
  assert.deepEqual(extra, []);
  assert.deepEqual(primary.map((o) => o.currentValue), ["prior", "high", "", "", "", ""]);
  assert.equal(permissions.currentValue, "full-access");
  assert.equal(approval.currentValue, "never");
});

test("confirmed thread controls win, including the legacy sandbox spelling", async () => {
  const sandbox = option("sandbox", "mode", "read-only", ["read-only", "workspace-write"]);
  const saved = [model, { ...effort, currentValue: "low" }, sandbox];
  const available = await historyOptions(thread, codex, false, async () => catalogue);
  const merged = mergeHistoryOptions(saved, available);
  assert.deepEqual(merged.slice(0, saved.length), saved);
  assert.deepEqual(ids(merged.slice(saved.length)), ["mode", "approvalPolicy", "serviceTier"]);
  assert.equal(merged[1].currentValue, "low");
  assert.equal(merged[2].currentValue, "read-only");
});

test("unknown and retired models never select a default or borrow another model's tiers", async () => {
  const retired = await historyOptions({ ...thread, model: "retired" }, codex, false, async () => catalogue);
  assert.deepEqual(ids(retired), ["mode", "approvalPolicy", "permissions", "model"]);
  for (const value of [null, "retired"]) {
    const options = await historyOptions({ ...thread, model: value }, codex, false, async () => catalogue);
    assert.deepEqual(ids(options), ["mode", "approvalPolicy", "permissions", "model"]);
    const picker = options.find((o) => o.category === "model");
    assert(!picker.choices.some((choice) => choice.value === picker.currentValue));
  }
});

test("a provider echoing an unavailable model cannot supply reasoning or speed", async () => {
  const echoed = { ...model, currentValue: "retired" };
  const options = await historyOptions({ ...thread, model: "retired" }, codex, false,
    async () => ({ options: [echoed, effort, tier, mode] }));
  assert.deepEqual(ids(options), ["model", "mode"]);
});

test("partial catalogues keep retry available and hide empty pickers", async () => {
  const empty = { ...model, choices: [] };
  const partial = await historyOptions(thread, codex, false, async () => ({ options: [empty, approval, effort] }));
  assert.deepEqual(ids(partial), ["approvalPolicy"]);
  assert.equal(hasModelChoices(partial), false);
  assert.equal(hasModelChoices([empty, approval]), false);
  assert.deepEqual(partitionOptions([empty, approval]), { primary: [approval], extra: [] });
});

test("retry fills empty model choices once without replacing the confirmed selection", () => {
  const empty = { ...model, currentValue: "prior", choices: [] };
  const fresh = { ...model, currentValue: "default" };
  const merged = mergeHistoryOptions([empty, approval], [fresh, effort]);
  assert.equal(hasModelChoices(merged), true);
  assert.deepEqual(merged, [model, approval, effort]);
  assert.deepEqual(empty.choices, []);
  assert.deepEqual(mergeHistoryOptions(merged, [fresh]), merged);
});

test("Claude speed and Ultracode follow reported support, unrelated options stay in overflow", () => {
  const speed = option("speed", "other", "standard", ["standard", "fast"]);
  const ultra = option("ultracode", "other", "false", ["false", "true"]);
  const extra = option("output", "other", "short", ["short", "long"]);
  assert.deepEqual(ids(partitionOptions([model, effort, mode]).primary), ["model", "effort", "mode"]);
  const result = partitionOptions([ultra, mode, model, speed, effort, extra]);
  assert.deepEqual(ids(result.primary), ["model", "effort", "speed", "ultracode", "mode"]);
  assert.deepEqual(result.extra, [extra]);
});

test("ACP preparation needs an explicit action and preserves native option ids", async () => {
  const agent = { kind: "acp" };
  const acp = { id: "gemini:t", agentId: "gemini", cwd: null, model: "prior" };
  assert.deepEqual(await historyOptions(acp, agent, false, assert.fail), []);
  const options = await historyOptions(acp, agent, true, async (params) => {
    assert.deepEqual(params, { agentId: "gemini", threadId: "gemini:t", prepare: true });
    return { options: [{ ...model, id: "session/model" }, effort] };
  });
  assert.deepEqual(ids(options), ["session/model", "effort"]);
});

test("failed or empty lookups can be retried", async () => {
  await assert.rejects(historyOptions(thread, codex, false, async () => { throw Error("offline"); }), /offline/);
  assert.deepEqual(await historyOptions(thread, codex, false, async () => ({ options: [{ ...model, choices: [] }] })), []);
  const retry = await historyOptions(thread, codex, true, async (params) => {
    assert.equal(params.prepare, true);
    return catalogue;
  });
  assert.equal(retry.length, 6);
});
