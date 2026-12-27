import assert from "node:assert/strict";
import test from "node:test";
import { callBefore, calleesOf, callsFrom, callsIn, fitting, matchingCallees, meant, written } from "../src/lib/agentCalls.ts";
import { excerpt, runsOn } from "../src/lib/agentCards.ts";

const agent = (id, name, more = {}) => ({ id, name, installed: true, error: null, auth: { state: "ok" }, ...more });
const names = (agents, query, own = "codex", settings = null) =>
  matchingCallees(calleesOf(agents, settings), own, query).map(({ name }) => name);
const choice = (value, name, description = null) => ({ value, name, description });
const option = (id, currentValue, category = "other", choices = []) => ({ id, category, currentValue, choices });

test("a message calls the agents that can take a task, and the one it is written to last", () => {
  const agents = [
    agent("codex", "Codex"),
    agent("claude", "Claude Code"),
    agent("antigravity", "Antigravity", { auth: { state: "unknown" } }),
    agent("codex-0123456789abcdef", "Codex · Work"),
    agent("pi", "Pi", { auth: { state: "required" } }),
    agent("goose", "Goose", { installed: false }),
    agent("devin", "Devin", { error: "Unsupported version" }),
    agent("opencode", "OpenCode"),
  ];
  const settings = { agents: { opencode: { enabled: false } } };
  assert.deepEqual(names(agents, "", "codex", settings), ["Claude Code", "Antigravity", "Codex · Work", "Codex"]);
  // Enter takes the first, so that is one whose name begins like this.
  assert.deepEqual(names(agents, "cod", "codex", settings), ["Codex · Work", "Codex", "Claude Code"]);
  assert.deepEqual(names(agents, "codex"), ["Codex", "Codex · Work"]);
  assert.deepEqual(names(agents, "claudec"), ["Claude Code"]);
  for (const name of ["agy", "gemini"]) assert.deepEqual(names(agents, name), ["Antigravity"]);
  assert.deepEqual(names(agents, "src/main"), []);
});

test("agents of one name are called by their ids", () => {
  const agents = [agent("codex", "Codex"), agent("codex-0123456789abcdef", "codex"), agent("claude", "Claude Code")];
  assert.deepEqual(names(agents, "", "claude"), ["codex", "codex-0123456789abcdef", "Claude Code"]);
});

test("only a conversation that may start child sessions calls others", () => {
  const options = (value) => [option("model", "opus"), option("arcoChildSessions", value)];
  assert.equal(callsFrom(options("enabled"), false, null), "allowed");
  assert.equal(callsFrom(options("disabled"), false, { childSessions: true }), "off");
  assert.equal(callsFrom(options("enabled"), true, null), "never");
  // An agent that offers no such choice cannot take the tools.
  assert.equal(callsFrom([option("model", "opus")], false, null), "never");
  // Until an agent says what it offers, the settings hold.
  assert.equal(callsFrom([], false, null), "allowed");
  assert.equal(callsFrom([], false, { childSessions: false }), "never");
});

const callees = calleesOf([agent("codex", "Codex"), agent("work", "Codex · Work"), agent("claude", "Claude Code"), agent("pi", "Pi")], null);

test("a call is read with its model and its effort", () => {
  // The bar is the caret. Also returns what stands behind the call.
  const read = (marked) => {
    const caret = marked.indexOf("|");
    const text = marked.replace("|", "");
    const call = callBefore(text, caret, callees);
    return call && [call.agentId, call.model, call.effort, call.typing, call.query, text.slice(call.end)];
  };
  assert.deepEqual(read("@Codex |"), ["codex", null, null, null, "", ""]);
  assert.deepEqual(read("改接口，再让@codex |"), ["codex", null, null, null, "", ""]);
  assert.deepEqual(read("@Codex · Work |"), ["work", null, null, null, "", ""]);
  assert.deepEqual(read("@Codex (GPT-6) |"), ["codex", "GPT-6", null, null, "", ""]);
  assert.deepEqual(read("@Codex (GPT-6, High) |补"), ["codex", "GPT-6", "High", null, "", "补"]);
  assert.deepEqual(read("@Claude Code (Op|"), ["claude", null, null, "model", "op", ""]);
  assert.deepEqual(read("@Codex (GPT-6, h|"), ["codex", "GPT-6", null, "effort", "h", ""]);
  assert.deepEqual(read("@Codex (GP|T-6, High) 补测试"), ["codex", null, null, "model", "gp", "补测试"]);
  assert.deepEqual(read("@Codex (GP| 补测试"), ["codex", null, null, "model", "gp", " 补测试"]);
  assert.deepEqual(read("@Codex (GP| @Codex (GPT-6) "), ["codex", null, null, "model", "gp", " @Codex (GPT-6) "]);
  for (const text of ["@Codex|", "@Codex 补测试 |", "@Codex (GPT-6)|", "@Codex (GPT-6) 补测试|", "@Codex (GPT-6, High, Fast) |",
    "@Codex · Wo|", "mail@Codex |", "@Codexes |", "@Goose |", "Codex |"]) {
    assert.equal(read(text), null, text);
  }
});

test("every call in a text is found with its brackets", () => {
  const names = callees.map(({ agent, name }) => ({ agentId: agent.id, name }));
  const found = (text) => callsIn(text, names).map(({ agentId, start, end }) => [text.slice(start, end), agentId]);
  assert.deepEqual(found("@claude code 改接口，让@Codex · Work (GPT-6, High) 评审，@pi。"),
    [["@claude code", "claude"], ["@Codex · Work (GPT-6, High)", "work"], ["@pi", "pi"]]);
  for (const text of ["@Codex (看 (这个)) ", "@Codex (a, b, c)", "@Codex补测试"]) assert.deepEqual(found(text), [["@Codex", "codex"]], text);
  for (const text of ["`@Codex` 是写法", "```\n@Codex\n```", "mail@Codex", "@Codexes", "@pi/notes.md", "@pi.toml", "@Codex-mini", "@"]) {
    assert.deepEqual(found(text), [], text);
  }
});

test("a choice stands in the brackets by a name that means only this one", () => {
  const all = [choice("a", "GPT-6.3-Astra"), choice("b", "GPT-6 (1M context)"), choice("c", "Same"), choice("d", "same")];
  assert.deepEqual(all.map((entry) => written(entry, all)), ["GPT-6.3-Astra", "b", "c", "d"]);
  assert.equal(meant("gpt-6.3-astra", all).value, "a");
  assert.equal(meant("D", all).value, "d");
  assert.equal(meant("Opus", all), undefined);
  assert.deepEqual(fitting(all, "1m").map(({ value }) => value), ["b"]);
});

test("a card names the model and shows the words of an answer", () => {
  const call = (input) => ({ input });
  assert.equal(runsOn({ model: "gemini-3.5-pro" }, call({ model: "Gemini 3.5 Pro", effort: "high" })), "Gemini 3.5 Pro · High");
  assert.equal(runsOn({ model: "claude-opus-5-5" }, call({ model: "Fable" })), "claude-opus-5-5");
  assert.equal(runsOn(undefined, call({ server: "arco", arguments: { model: "Opus", effort: "max" } })), "Opus · Max");
  assert.equal(runsOn(undefined, call(null)), "");
  assert.equal(excerpt("### 结论 **三处文案**：已改。\n\n- `a.rs` 见[文档](https://example.com)\n- 第二条 **没写完"),
    "结论 三处文案：已改。a.rs 见文档 第二条 没写完");
  assert.equal(excerpt("| 项 | 结果 |\n|---|---|\n| 甲 | 好 |"), "项 结果 甲 好");
  assert.equal(excerpt("2 * 3 = 6, snake_case_name and a-b"), "2 * 3 = 6, snake_case_name and a-b");
});
