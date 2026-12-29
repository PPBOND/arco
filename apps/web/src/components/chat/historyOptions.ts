import type { AgentInfo, ConfigOption, ThreadSummary } from "~/api/types";
import type { AgentOptionsParams } from "~/api/bindings/AgentOptionsParams";
import type { AgentOptionsResult } from "~/api/bindings/AgentOptionsResult";
import { isAccessOption } from "./composerOptions.ts";

export function hasModelChoices(options: ConfigOption[]) {
  return options.some((option) => option.category === "model" && option.choices.length > 0);
}

export function hasStepAccess(agent: AgentInfo, options: ConfigOption[]) {
  if (agent.kind !== "codex") return options.some(isAccessOption);
  const access = options.filter(isAccessOption);
  return access.some((o) => o.id === "approvalPolicy") &&
    access.some((o) => o.id === "sandbox" || o.id === "permissions");
}

export async function historyOptions(
  thread: ThreadSummary,
  agent: AgentInfo,
  explicit: boolean,
  request: (params: AgentOptionsParams) => Promise<AgentOptionsResult>,
  accessOnly = false,
): Promise<ConfigOption[]> {
  // Some ACP adapters create a session even on a cache miss.
  if (agent.kind === "acp" && !explicit) return [];
  const result = await request({
    agentId: thread.agentId,
    threadId: thread.id,
    ...(thread.cwd ? { cwd: thread.cwd } : {}),
    ...(thread.model && agent.kind !== "acp" ? { selected: { model: thread.model } } : {}),
    ...(explicit ? { prepare: true } : {}),
  });
  if (accessOnly) return result.options.filter(isAccessOption).map((o) => ({ ...o, currentValue: "" }));
  const model = result.options.find((entry) => entry.category === "model");
  const matches = !!thread.model && model?.currentValue === thread.model &&
    model.choices.some((choice) => choice.value === thread.model);
  // The host answers for this thread. What it does not know of the access policy could still be
  // the default of a new session, which is no confirmed setting of this one.
  return result.options
    .filter((option) => option.choices.length && (matches || option.category === "model" || option.category === "mode"))
    .map((option) => option.category === "model" ? { ...option, currentValue: thread.model ?? "" }
      : option.category === "mode" ? { ...option, currentValue: "" } : option);
}

export function mergeHistoryOptions(confirmed: ConfigOption[], available: ConfigOption[], accessOnly = false) {
  if (accessOnly) {
    confirmed = confirmed.map((option) => {
      const fresh = !option.choices.length && available.find((o) => o.id === option.id);
      return fresh ? { ...fresh, currentValue: option.currentValue } : option;
    });
  }
  const ids = new Set(confirmed.map((option) => option.id));
  const savedModel = confirmed.find((option) => option.category === "model");
  const freshModel = savedModel && !savedModel.choices.length
    ? available.find((option) => option.category === "model" && option.choices.length)
    : undefined;
  // An older snapshot can confirm a value without supplying a usable picker.
  const hasSandbox = confirmed.some((o) =>
    (o.id === "sandbox" || o.id === "permissions") && (!accessOnly || o.choices.length));
  const merged = confirmed.map((option) => option === savedModel && freshModel
    ? { ...freshModel, currentValue: option.currentValue || freshModel.currentValue }
    : option);
  for (const option of available) {
    if (savedModel && option.category === "model") continue;
    if (hasSandbox && (option.id === "sandbox" || option.id === "permissions")) continue;
    if (!ids.has(option.id)) merged.push(option);
  }
  return merged;
}
