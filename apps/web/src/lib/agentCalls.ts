import type { ConfigChoice } from "~/api/bindings/ConfigChoice";
import type { AgentInfo, ConfigOption, Settings } from "~/api/types";
import { harnessOf } from "./agents.ts";
import { CHILD_SESSIONS_OPTION } from "./childSessions.ts";

/** Whether the agent of a conversation can give work to others. "off" is the user's choice for this
 *  conversation. "never" is a child, which leaves new tasks to its parent, or an agent that cannot
 *  take the tools for them. */
export type Calls = "allowed" | "off" | "never";

export function callsFrom(options: ConfigOption[], alone: boolean, settings: Pick<Settings, "childSessions"> | null): Calls {
  if (alone) return "never";
  const choice = options.find((option) => option.id === CHILD_SESSIONS_OPTION);
  if (choice) return choice.currentValue === "enabled" ? "allowed" : "off";
  // The agent has not said yet what it offers. The settings hold until then.
  return options.length === 0 && settings?.childSessions !== false ? "allowed" : "never";
}

/** A name as it is typed after @, which ends at the first space. */
const plain = (name: string) => name.toLowerCase().replaceAll(" ", "");

/** An agent that can take a task, and the name that calls it. */
export type Callee = { agent: AgentInfo; name: string };

export function calleesOf(agents: AgentInfo[], settings: Pick<Settings, "agents"> | null): Callee[] {
  const ready = agents.filter((agent) =>
    agent.installed && !agent.error && agent.auth.state !== "required" && settings?.agents[agent.id]?.enabled !== false);
  return ready.map((agent) => {
    // The user can give two agents the same name. Only their IDs tell those apart.
    const one = ready.filter((other) => plain(other.name) === plain(agent.name)).length === 1;
    return { agent, name: one ? agent.name : agent.id };
  });
}

/** Those whose name has what was typed. The ones whose name begins with it come first. The agent of
 *  this conversation is the last of them, since a second session of it is wanted least often. */
export function matchingCallees(callees: Callee[], own: string | null, query: string): Callee[] {
  const names = ({ agent }: Callee) =>
    [agent.name, agent.id, ...(harnessOf(agent.id) === "antigravity" ? ["agy", "gemini"] : [])].map(plain);
  const place = (callee: Callee) => {
    if (plain(callee.agent.name) === query) return 0;
    return (names(callee).some((name) => name.startsWith(query)) ? 1 : 3) + Number(callee.agent.id === own);
  };
  return callees
    .filter((callee) => names(callee).some((name) => name.includes(query)))
    .sort((a, b) => place(a) - place(b));
}

/** Whether an @ after this text names something. Inside a word it belongs to an address. Chinese,
 *  Japanese and Korean go on without a space. */
export function startsName(before: string) {
  return !before || /[\s\u2e80-\u9fff\uac00-\ud7af\uf900-\ufaff\uff00-\uffef]$/.test(before);
}

/** Whether a name ends before this text. It goes on in `@codex-work`, `@pi/notes.md` and `@Codexes`. */
const endsName = (after: string) => !/^(?:[\w\-/\\@:]|\.[A-Za-z0-9])/.test(after);

/** What calls an agent, and its ID. */
export type Named = { agentId: string; name: string };

function namedAt(text: string, at: number, names: Named[]) {
  if (!startsName(text.slice(Math.max(0, at - 1), at))) return undefined;
  return names
    .filter(({ name }) => name && text.slice(at + 1, at + 1 + name.length).toLowerCase() === name.toLowerCase())
    .sort((a, b) => b.name.length - a.name.length);
}

export type FoundCall = { agentId: string; start: number; end: number };

/** Every call in a text, with the brackets behind a name that say a model and an effort. An @ in code
 *  calls nobody. */
export function callsIn(text: string, names: Named[]): FoundCall[] {
  const found: FoundCall[] = [];
  let code = false;
  for (const mark of text.includes("@") ? text.matchAll(/[@`]/g) : []) {
    const start = mark.index;
    if (mark[0] === "`") code = !code;
    if (mark[0] === "`" || code || start < (found.at(-1)?.end ?? 0)) continue;
    const named = namedAt(text, start, names)?.find(({ name }) => endsName(text.slice(start + 1 + name.length)));
    if (!named) continue;
    const end = start + 1 + named.name.length;
    const brackets = /^ \([^(),\n]*(?:,[^(),\n]*)?\)/.exec(text.slice(end))?.[0] ?? "";
    found.push({ agentId: named.agentId, start, end: end + brackets.length });
  }
  return found;
}

/** The name of an agent right before the caret, and what it runs on, as in
 *  `@Codex (GPT-6.3-Astra, High) `. */
export type Call = Named & {
  /** The model and the effort as the message has them. */
  model: string | null;
  effort: string | null;
  /** The one that is being typed, of which `query` is there. */
  typing: "model" | "effort" | null;
  query: string;
  start: number;
  end: number;
};

export function callBefore(text: string, caret: number, callees: Callee[]): Call | null {
  const before = text.slice(0, caret);
  const start = before.lastIndexOf("@");
  if (start < 0) return null;
  const named = namedAt(before, start, callees.map(({ agent, name }) => ({ agentId: agent.id, name })))?.[0];
  const said = named && /^ (?:\(([^(),\n]*)(?:,([^(),\n]*))?(\) )?)?$/.exec(before.slice(start + 1 + named.name.length));
  if (!said) return null;
  const [, model, effort, closed] = said;
  const typing = model === undefined || closed ? null : effort === undefined ? "model" : "effort";
  const has = (part: "model" | "effort", text?: string) => (typing !== part && text?.trim()) || null;
  return {
    ...named,
    model: has("model", model),
    effort: has("effort", effort),
    typing,
    query: (typing === "model" ? model! : typing === "effort" ? effort! : "").trim().toLowerCase(),
    start,
    // What is chosen now replaces all of the brackets that the caret stands in.
    end: caret + (typing ? (/^[^()@\n]*\) ?/.exec(text.slice(caret))?.[0].length ?? 0) : 0),
  };
}

/** How a choice stands in a message. The ID replaces a name that another choice has too, and one that
 *  would end the brackets. */
export function written(choice: ConfigChoice, all: ConfigChoice[]) {
  const one = all.filter((other) => other.name.toLowerCase() === choice.name.toLowerCase()).length === 1;
  return one && choice.name && !/[(),]/.test(choice.name) ? choice.name : choice.value;
}

/** The choice that a message means. */
export function meant(said: string, all: ConfigChoice[]) {
  const same = (name: string) => name.toLowerCase() === said.toLowerCase();
  return all.find((choice) => same(choice.value)) ?? all.find((choice) => same(choice.name));
}

/** The models or efforts that fit what was typed. */
export function fitting(choices: ConfigChoice[], typed: string) {
  return choices.filter((choice) =>
    [choice.name, choice.value, choice.description ?? "", choice.group ?? ""].some((name) => plain(name).includes(plain(typed))));
}
