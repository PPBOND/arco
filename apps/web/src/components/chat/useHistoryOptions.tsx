import { useEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import type { AgentInfo, ConfigOption, ThreadSummary } from "~/api/types";
import { SlidersHorizontalIcon } from "~/components/icons";
import { Spinner } from "~/components/ui/primitives";
import { useT } from "~/i18n";
import { errorMessage, toast } from "~/state/toast";
import { hasModelChoices, historyOptions, mergeHistoryOptions } from "./historyOptions";
import { composerControlClass } from "./OptionPicker";

interface Catalogue {
  key: string;
  options: ConfigOption[];
  loading?: boolean;
  error?: string;
}

/** Keep provisional choices local to the composer until threads.setOption confirms them. */
export function useHistoryOptions(thread: ThreadSummary, agent: AgentInfo | undefined, confirmed: ConfigOption[]) {
  const t = useT();
  const [catalogue, setCatalogue] = useState<Catalogue>();
  const generation = useRef(0);
  const model = confirmed.find((option) => option.category === "model")?.currentValue || thread.model;
  const key = agent && JSON.stringify([thread.id, thread.cwd, model, agent.id, agent.kind, agent.version, agent.auth.account]);
  const current = catalogue?.key === key ? catalogue : undefined;
  const options = useMemo(() => current?.options.length
    ? mergeHistoryOptions(confirmed, current.options)
    : confirmed, [confirmed, current?.options]);

  const load = (explicit: boolean) => {
    if (!key || !agent) return;
    const seq = ++generation.current;
    setCatalogue({ key, options: [], loading: true });
    void historyOptions({ ...thread, model }, agent, explicit, (params) => client().request("agents.options", params))
      .then((options) => {
        if (generation.current !== seq) return;
        setCatalogue({ key, options });
        if (explicit && !hasModelChoices(options) && !hasModelChoices(confirmed)) toast.error(t("composer.noModels"));
      })
      .catch((error) => {
        if (generation.current !== seq) return;
        setCatalogue({ key, options: [], error: errorMessage(error) });
        if (explicit) toast.error(errorMessage(error));
      });
  };

  useEffect(() => {
    // Skip intermediate selections when quickly browsing several threads.
    const timer = key && agent?.kind !== "acp" ? window.setTimeout(() => load(false), 200) : undefined;
    return () => {
      generation.current++;
      window.clearTimeout(timer);
    };
  }, [key]);

  if (!key) return { options: confirmed, leading: null };
  const loading = current?.loading ?? (!current && agent?.kind !== "acp");
  const hasModel = hasModelChoices(options);
  const leading = loading ? (hasModel ? null : <Spinner className="mx-1.5 size-3.5 text-muted-foreground" />) :
    !hasModel || current?.error ? (
      <button type="button" className={composerControlClass} title={current?.error ?? t("composer.loadOptions")} onClick={() => load(true)}>
        <SlidersHorizontalIcon />
        {t(hasModel ? "composer.loadOptions" : "composer.model")}
      </button>
    ) : null;
  return { options, leading };
}
