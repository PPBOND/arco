import { useEffect, useState } from "react";
import { client } from "~/api/client";
import type { AgentOptionsResult } from "~/api/bindings/AgentOptionsResult";
import type { ConfigOption } from "~/api/types";
import { type Call, fitting, meant } from "~/lib/agentCalls";
import { harnessOf } from "~/lib/agents";
import { resolveSavedAgentOptions } from "~/state/prefs";

const offers = new Map<string, { at: number; offer: Promise<AgentOptionsResult> }>();

/** What an agent offers for a task, by itself or with one of its models. */
function ask(agentId: string, cwd: string | null, selected: Record<string, string> | null, prepare: boolean) {
  const key = JSON.stringify([agentId, cwd, selected]);
  for (const [entry, value] of offers) if (Date.now() - value.at >= 60_000) offers.delete(entry);
  const known = offers.get(key);
  if (known && !prepare) return known.offer;
  const offer: Promise<AgentOptionsResult> = client()
    .request("agents.options", { agentId, ...(cwd ? { cwd } : {}), ...(selected ? { selected } : {}), ...(prepare ? { prepare } : {}) })
    .catch((error: unknown) => {
      if (offers.get(key)?.offer === offer) offers.delete(key);
      throw error;
    });
  offers.set(key, { at: Date.now(), offer });
  return offer;
}

const byCategory = (options: ConfigOption[] | undefined, category: ConfigOption["category"]) =>
  options?.find((option) => option.category === category);

/** The conversation whose agent gives the work: Codex passes what it runs on to another Codex. */
type Lead = { agentId: string | null; options: ConfigOption[] };

type Answer = { key: string; offer?: AgentOptionsResult; error?: unknown };

/** What the agent that a message calls can run on: its models, the one in use and the efforts of that.
 *  Without a word from the user these are the usual ones. An agent that says it only in a session
 *  starts one on request, with `load`, or for a model that the user `picked`. */
export function useAgentOffer(call: Call | null, cwd: string | null, lead: Lead, picked: string | null) {
  const agentId = call?.agentId ?? null;
  const baseKey = agentId ? JSON.stringify([agentId, cwd]) : "";
  const [base, setBase] = useState<Answer>({ key: "" });
  const [about, setAbout] = useState<Answer>({ key: "" });
  const [loaded, setLoaded] = useState("");

  useEffect(() => {
    if (!agentId) return;
    let current = true;
    ask(agentId, cwd, null, loaded === baseKey).then(
      (offer) => { if (current) setBase({ key: baseKey, offer }); },
      (error: unknown) => { if (current) setBase({ key: baseKey, error }); },
    );
    return () => { current = false; };
  }, [agentId, cwd, baseKey, loaded]);

  const known = base.key === baseKey ? base : undefined;
  const options = known?.offer?.options;
  const modelOption = byCategory(options, "model");
  const models = modelOption?.choices.filter((choice) => choice.value) ?? [];
  const own = agentId && agentId === lead.agentId && harnessOf(agentId) === "codex" ? lead.options : null;
  const usual = (all: ConfigOption[], option: ConfigOption) => {
    const saved = own ? own.find((entry) => entry.id === option.id)?.currentValue : resolveSavedAgentOptions(agentId!, cwd, all, "global")[option.id];
    return saved && option.choices.some((choice) => choice.value === saved) ? saved : option.currentValue;
  };
  const model = options && modelOption
    ? (call?.model ? meant(call.model, models)?.value : usual(options, modelOption)) ?? null
    : null;

  // The agent tells its own model first, and the efforts of any other only when it is asked.
  const elsewhere = !!modelOption && !!model && model !== modelOption.currentValue;
  const aboutKey = elsewhere ? JSON.stringify([agentId, cwd, model]) : "";
  const optionId = modelOption?.id;
  const chosen = elsewhere && picked === model;
  useEffect(() => {
    if (!aboutKey || !agentId || !optionId || !model) return;
    let current = true;
    const selected = { [optionId]: model };
    const read = async () => {
      const offer = await ask(agentId, cwd, selected, loaded === aboutKey);
      return offer.needsSession && chosen ? ask(agentId, cwd, selected, true) : offer;
    };
    read().then(
      (offer) => { if (current) setAbout({ key: aboutKey, offer }); },
      (error: unknown) => { if (current) setAbout({ key: aboutKey, error }); },
    );
    return () => { current = false; };
  }, [aboutKey, agentId, cwd, optionId, model, chosen, loaded]);

  const details = !elsewhere ? known : about.key === aboutKey ? about : undefined;
  const effort = byCategory(details?.offer?.options, "thought_level");
  // While an effort is typed, the first that fits is what Enter takes.
  const typed = call?.typing === "effort" ? call.query : "";
  const said = !effort ? null
    : call?.effort ? (meant(call.effort, effort.choices)?.value ?? "")
    : typed ? (fitting(effort.choices, typed)[0]?.value ?? "") : null;
  return {
    /** Whether the agent has not answered about its models yet, or about the efforts of the one in use. */
    loading: !!call && !known,
    loadingEfforts: elsewhere && !details,
    models,
    model,
    effort: effort?.choices.length ? { ...effort, currentValue: said ?? usual(details!.offer!.options, effort) } : null,
    waits: !!known?.offer?.needsSession && !modelOption,
    waitsForEfforts: elsewhere && !!details?.offer?.needsSession && !effort,
    error: known?.error ?? details?.error,
    load: () => {
      const key = elsewhere ? aboutKey : baseKey;
      (elsewhere ? setAbout : setBase)({ key: "" });
      setLoaded(key);
    },
  };
}

export type AgentOffer = ReturnType<typeof useAgentOffer>;
