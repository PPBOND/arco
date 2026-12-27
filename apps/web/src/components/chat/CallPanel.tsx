import { type ReactNode, useEffect, useRef } from "react";
import type { ConfigChoice } from "~/api/bindings/ConfigChoice";
import type { AgentInfo } from "~/api/types";
import { ArrowLeftIcon, CheckIcon, SearchIcon, XIcon } from "~/components/icons";
import { useT } from "~/i18n";
import type { Call } from "~/lib/agentCalls";
import { cn } from "~/lib/utils";
import { errorMessage } from "~/state/toast";
import { AgentIcon } from "../AgentIcon";
import { Button } from "../ui/button";
import { Spinner } from "../ui/primitives";
import { prepare } from "./OptionPicker";
import type { AgentOffer } from "./useAgentOffer";

/** An agent with more models than this has a field to search them. */
export const FEW_MODELS = 6;

/** What the agent of a call can run on, like the menu that switches the model: all models with the
 *  efforts of the one in use below them. The keyboard stays with the message. */
export function CallPanel({ call, agent, offer, models, row, search, onSearch, onSearchKey, onModel, onEffort, onBack, onClose }: {
  call: Call;
  agent?: AgentInfo;
  offer: AgentOffer;
  /** Those that fit what was typed. */
  models: ConfigChoice[];
  /** The model that the keys are on. Without one they still belong to the message. */
  row: string | null;
  search: string;
  onSearch: (text: string) => void;
  onSearchKey: (event: React.KeyboardEvent<HTMLInputElement>) => void;
  onModel: (model: ConfigChoice) => void;
  onEffort: (effort: ConfigChoice) => void;
  onBack: () => void;
  onClose: () => void;
}) {
  const t = useT();
  const listRef = useRef<HTMLDivElement>(null);
  const shown = row ?? offer.model;
  useEffect(() => {
    listRef.current?.querySelector(`[data-model="${CSS.escape(shown ?? "")}"]`)?.scrollIntoView({ block: "nearest" });
  }, [shown, models.length]);
  const load = (
    <div className="flex items-center gap-3 px-3 py-2.5 text-xs text-muted-foreground">
      <span className="min-w-0 flex-1">{t("composer.callLoadHint")}</span>
      <Button size="xs" variant="outline" onClick={offer.load}>{t("composer.callLoad")}</Button>
    </div>
  );
  const efforts = offer.effort ? prepare(offer.effort) : [];
  return (
    <div role="group" aria-label={call.name} onMouseDown={(event) => { if (!(event.target instanceof HTMLInputElement)) event.preventDefault(); }}>
      <div className="flex h-11 items-center gap-2 border-b px-2">
        <IconButton label={t("composer.callBack")} onClick={onBack}><ArrowLeftIcon /></IconButton>
        <AgentIcon agentId={call.agentId} className="size-4 shrink-0" />
        <span className="min-w-0 truncate text-sm font-medium">{call.name}</span>
        {agent?.auth.account ? <span className="min-w-0 shrink truncate rounded-full bg-foreground/6 px-2 py-0.5 text-xs text-muted-foreground">{agent.auth.account}</span> : null}
        <span className="flex-1" />
        <IconButton label={t("common.close")} onClick={onClose}><XIcon /></IconButton>
      </div>
      {offer.loading ? <div className="flex h-24 items-center justify-center"><Spinner className="size-4" /></div> : null}
      {offer.waits ? load : null}
      {offer.models.length > FEW_MODELS ? (
        <label className="flex items-center gap-2 border-b px-3">
          <SearchIcon className="size-3.5 shrink-0 text-muted-foreground" />
          <input value={search} placeholder={t("composer.searchModels")} aria-label={t("composer.searchModels")}
            onChange={(event) => onSearch(event.target.value)} onKeyDown={onSearchKey}
            className="h-9 min-w-0 flex-1 bg-transparent text-base outline-none placeholder:text-placeholder sm:text-sm" />
        </label>
      ) : null}
      {offer.models.length > 0 ? (
        <div ref={listRef} role="listbox" aria-label={t("composer.model")} className="max-h-56 overflow-y-auto p-1">
          {models.length === 0 ? <div className="px-2 py-1.5 text-sm text-muted-foreground">{t("find.noResults")}</div> : null}
          {models.map((model) => {
            const about = [model.group, model.description].filter(Boolean).join(" · ");
            const used = model.value === offer.model;
            return (
              <button key={model.value} type="button" role="option" aria-selected={used} data-model={model.value} onClick={() => onModel(model)}
                className={cn("flex w-full min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-foreground/5", (row === null ? used : row === model.value) && "bg-accent")}>
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate font-medium">{model.name || model.value}</span>
                  {about ? <span className="truncate text-xs text-muted-foreground">{about}</span> : null}
                </span>
                {used ? <CheckIcon className="size-4 shrink-0 text-primary" /> : null}
              </button>
            );
          })}
        </div>
      ) : null}
      {efforts.length > 0 || offer.loadingEfforts ? (
        <div className="border-t px-3 pt-2 pb-2.5">
          <div className="mb-1.5 text-xs text-muted-foreground">{t("composer.effort")}</div>
          {offer.loadingEfforts ? <div className="flex h-8 items-center justify-center rounded-lg bg-input/40"><Spinner className="size-3.5" /></div> : (
            <div role="radiogroup" aria-label={t("composer.effort")} className="flex overflow-x-auto rounded-lg bg-input/40 p-0.5">
              {efforts.map((effort) => {
                const used = effort.value === offer.effort!.currentValue;
                return (
                  <button key={effort.value} type="button" role="radio" aria-checked={used} onClick={() => onEffort(effort)}
                    className={cn("h-7 flex-1 rounded-md px-2.5 text-xs font-medium whitespace-nowrap text-muted-foreground hover:text-foreground",
                      used && "bg-background text-foreground shadow-xs dark:bg-input/72")}>
                    {effort.label}
                  </button>
                );
              })}
            </div>
          )}
        </div>
      ) : null}
      {offer.waitsForEfforts ? <div className="border-t">{load}</div> : null}
      {offer.error ? (
        <div className="flex items-center gap-3 border-t px-3 py-2 text-xs text-muted-foreground">
          <span className="min-w-0 flex-1">{errorMessage(offer.error)}</span>
          <Button size="xs" variant="outline" onClick={offer.load}>{t("common.retry")}</Button>
        </div>
      ) : null}
      <div className="flex items-center gap-2 border-t px-3 py-2 text-xs text-muted-foreground">
        <span className="min-w-0 flex-1 truncate">{t("composer.callHint")}</span>
        {models.length > 0 ? (
          <span className="flex shrink-0 gap-1 font-mono pointer-coarse:hidden">
            {(row === null ? ["↓"] : efforts.length ? ["↑↓", "←→", "↵"] : ["↑↓", "↵"]).map((key) => <kbd key={key} className="rounded bg-foreground/6 px-1.5 py-0.5">{key}</kbd>)}
          </span>
        ) : null}
      </div>
    </div>
  );
}

function IconButton({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return <Button size="icon-xs" variant="ghost-muted" aria-label={label} title={label} onClick={onClick}>{children}</Button>;
}
