import type { AgentInfo, ConfigOption, ThreadSummary } from "~/api/types";
import type { AgentOptionsParams } from "~/api/bindings/AgentOptionsParams";
import type { AgentOptionsResult } from "~/api/bindings/AgentOptionsResult";

export async function historyOptions(
  thread: ThreadSummary,
  agent: AgentInfo,
  explicit: boolean,
  request: (params: AgentOptionsParams) => Promise<AgentOptionsResult>,
): Promise<ConfigOption[]> {
  // Some ACP adapters create a session even on a cache miss.
  if (agent.kind === "acp" && !explicit) return [];
  const result = await request({
    agentId: thread.agentId,
    ...(thread.cwd ? { cwd: thread.cwd } : {}),
    ...(thread.model && agent.kind !== "acp" ? { selected: { model: thread.model } } : {}),
    ...(explicit ? { prepare: true } : {}),
  });
  const model = result.options.find((entry) => entry.category === "model");
  const mismatch = thread.model && model?.currentValue !== thread.model;
  // The catalogue describes available choices. A new session's defaults, especially
  // its access policy, are not confirmed settings of this historical thread.
  return result.options
    .filter((option) => option.choices.length && (!mismatch || option.category === "model" || option.category === "mode"))
    .map((option) => ({ ...option, currentValue: option.category === "model" ? thread.model ?? "" : "" }));
}

export function mergeHistoryOptions(confirmed: ConfigOption[], available: ConfigOption[]) {
  const ids = new Set(confirmed.map((option) => option.id));
  const hasModel = confirmed.some((option) => option.category === "model");
  const hasSandbox = ids.has("sandbox") || ids.has("permissions");
  return [...confirmed, ...available.filter((option) => {
    if (hasModel && option.category === "model") return false;
    if (hasSandbox && (option.id === "sandbox" || option.id === "permissions")) return false;
    return !ids.has(option.id);
  })];
}
