import { useT } from "~/i18n";
import type { AgentInfo } from "~/api/types";
import { cn } from "~/lib/utils";
import { usePrefs } from "~/state/prefs";
import { limitBarTone, limitTone, rateLimitSource, resetLabel, shortLimitLabel, shownPercent, snapshotAge } from "../chat/RateLimits";
import { useNow } from "../hooks";

/** An agent's usage limits, as the agent reports them. */
export function AgentRateLimits({ agent }: { agent: AgentInfo }) {
  const t = useT();
  const display = usePrefs((s) => s.usageDisplay);
  const now = useNow(30_000);
  const { limits, updatedAt, provider, source } = rateLimitSource(null, agent);
  const labels = limits.map((limit) => limit.label);
  const age = snapshotAge(updatedAt, now, t);
  return (
    <div className="flex flex-col gap-1.5 px-4 py-2.5">
      {limits.map((limit) => {
        const percent = shownPercent(limit, display);
        const reset = resetLabel(limit, now, t);
        return (
          <div key={limit.label} className="flex flex-col gap-0.5">
            <div className="flex items-center gap-3 text-xs tabular-nums">
              <span className="w-16 min-w-0 truncate text-muted-foreground sm:w-24" title={limit.label}>
                {shortLimitLabel(limit.label, labels)}
              </span>
              <div className="h-1 min-w-0 flex-1 overflow-hidden rounded-full bg-muted">
                <div className={cn("h-full rounded-full", limitBarTone(limit))} style={{ width: `${percent}%` }} />
              </div>
              <span className={cn("w-20 shrink-0 text-right", limitTone(limit))}>
                {t(display === "used" ? "usage.used" : "usage.remaining", { n: percent })}
              </span>
              <span className="w-24 min-w-0 truncate text-right text-muted-foreground/80 sm:w-28">{reset ?? ""}</span>
            </div>
            {limit.detail ? <div className="text-[11px] text-muted-foreground/75">{limit.detail}</div> : null}
          </div>
        );
      })}
      {age || source || provider ? (
        <div className="text-[11px] text-muted-foreground/80">
          {[source, age, provider ? t("usage.viaLocal", { provider }) : null].filter(Boolean).join(" · ")}
        </div>
      ) : null}
    </div>
  );
}
