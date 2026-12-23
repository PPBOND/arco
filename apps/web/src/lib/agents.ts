/** The harness, that is the program, that an agent runs on. An agent the user added has its
 * harness's name, a dash and 16 hex digits that stand for its folder. */
export function harnessOf(agentId: string) {
  return /^(claude|codex|antigravity)-[0-9a-f]{16}$/.exec(agentId)?.[1] ?? agentId;
}

export function isAddedAgent(agentId: string) {
  return harnessOf(agentId) !== agentId;
}

const HARNESS_NAMES: Record<string, string> = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity", pi: "Pi" };

/** What a harness is called, whatever the user calls the agent. */
export function harnessName(agentId: string): string | undefined {
  return HARNESS_NAMES[harnessOf(agentId)];
}

/** Harnesses that can run several agents, each with a sign-in of its own. */
export const ACCOUNT_HARNESSES = ["claude", "codex", "antigravity"];

/** Whether the agent can be connected to model services by an address and a key. */
export function takesServices(agentId: string) {
  return harnessOf(agentId) === "pi";
}

/** What an agent lacks that cannot be used yet. */
export function lacks(agentId: string) {
  return takesServices(agentId) ? "agents.noModels" : "composer.needsSignIn";
}
