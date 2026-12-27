import { Fragment, useEffect, useState } from "react";
import { CornerDownRight, History } from "lucide-react";
import { harnessName } from "~/lib/agents";
import type { Quote } from "~/lib/handoff";
import { canLoadEarlier, createPast, type Past } from "~/state/pastSegments";
import type { ModelTarget } from "../api/bindings/ModelTarget";
import type { Item } from "../api/bindings/Item";
import type { RelayThreadOpenResult as Snapshot } from "../api/bindings/RelayThreadOpenResult";
import type { Result } from "../api/protocol";
import type { Client } from "./client";
import { errorText, t } from "./ui";

type Agents = Result<"agents.list">["agents"];

/** As many items as a page of the open thread has here. */
export const pastOf = (client: Client) => createPast({
  request: (method, params) => client.rpc(method, params as never) as never,
  explain: errorText,
  pageSize: 40,
});

const agentName = (agents: Agents, id: string) => agents.find((a) => a.id === id)?.name ?? harnessName(id) ?? id;

/** What came before the open thread: its messages, and who took over after them. */
export function Earlier({ past, snapshot, agents, client, load, message }: {
  past: Past; snapshot: Snapshot; agents: Agents; client: Client; load(): void; message(item: Item): React.ReactNode;
}) {
  const { history, loading, error } = past;
  const { thread } = snapshot;
  const [models, setModels] = useState<ModelTarget[]>([]);
  const shown = !!history?.segments.length;
  useEffect(() => {
    if (!shown || !thread.cwd) return;
    let left = false;
    client.rpc("conversations.targets", { cwd: thread.cwd }).then((list) => { if (!left && Array.isArray(list)) setModels(list); }, () => {});
    return () => { left = true; };
  }, [shown, thread.cwd]);
  const option = snapshot.options?.find((o) => o.category === "model");
  const modelName = (agentId: string, model: string | null | undefined) =>
    models.find((m) => m.agentId === agentId && m.model === model)?.label ??
    (agentId === thread.agentId ? option?.choices.find((c) => c.value === model)?.name : undefined) ?? model;
  return (
    <>
      {(canLoadEarlier(history) || (history === undefined && (error || loading))) && (
        <div className="earlier">
          {error && !loading && <span role="alert" title={error}>{error}</span>}
          <button className="ghost" disabled={loading} onClick={load}>
            {loading ? t("正在加载更早的消息…", "Loading earlier messages…") : error ? t("重试", "Try again") : t("更早的消息", "Earlier messages")}
          </button>
        </div>
      )}
      {history?.segments.map((segment, index) => {
        const next = history.segments[index + 1];
        const agentId = next ? next.threadId.split(":")[0]! : thread.agentId;
        const model = modelName(agentId, next ? next.model : option?.currentValue ?? thread.model);
        return (
          <Fragment key={segment.seq}>
            {segment.items.map((item) => <Fragment key={item.id}>{message(item)}</Fragment>)}
            {segment.gone || (!segment.items.length && !segment.hasMore) ? (
              <p className="quiet">{segment.gone ? t("这一段的记录已经不在了", "The record of this part is gone") : t("这一段没有消息", "No messages in this part")}</p>
            ) : null}
            <div className="tookOver" role="separator">
              <span>{t(`${agentName(agents, agentId)} 已接手`, `${agentName(agents, agentId)} took over`)}{model ? ` · ${model}` : ""}</span>
            </div>
          </Fragment>
        );
      })}
    </>
  );
}

/** What Arco told the model that took over. The user did not write it. */
export function Quoted({ quotes, agents }: { quotes: Quote[]; agents: Agents }) {
  return (
    <details className="quoted">
      <summary>{t("已带上之前的对话", "Includes the earlier conversation")}</summary>
      {quotes.map(([source, kind, text], index) => (
        <p key={index}>
          <b>{kind === "User" ? t("你：", "You: ") : agentName(agents, source.split(" / ")[0]!) + t("：", ": ")}</b>
          {text}
        </p>
      ))}
    </details>
  );
}

/** In place of the composer, where the conversation goes on in another thread. */
export function Succeeded({ go }: { go?: () => void }) {
  return (
    <div className="succeeded">
      <History size={18} />
      <span>{t("仅查看历史", "View only")}</span>
      {go && <button onClick={go}>
        <CornerDownRight />
        {t("前往当前会话", "Go to the current conversation")}
      </button>}
    </div>
  );
}
