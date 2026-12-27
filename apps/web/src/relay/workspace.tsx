import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { calledInNews } from "~/lib/childSessions";
import { splitHandoff } from "~/lib/handoff";
import { hasUnseenFailure } from "~/lib/sidebarPlaces";
import { atWork, guidedChild, steerableThread, turnRunning } from "~/lib/turnRunning";
import { readThreadPages } from "~/state/projectPages";
import {
  ArrowUp,
  Ban,
  Check,
  ChevronLeft,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CornerDownRight,
  FileCode2,
  Folder,
  FolderOpen,
  GitCompare,
  Laptop,
  LogOut,
  MessageSquare,
  PanelLeft,
  Plus,
  ShieldAlert,
  Square,
  SquarePen,
  Trash2,
  X,
  Terminal,
  Sparkles,
} from "lucide-react";
import type { Attempt, Client } from "./client";
import { Earlier, pastOf, Quoted, Succeeded } from "./earlier";
import { Brand, More, Dialog, t, errorText } from "./ui";
import { ThreadStream } from "./stream";
import { watchFailures } from "./failures";
import type { RelayThreadOpenResult as Snapshot } from "../api/bindings/RelayThreadOpenResult";
import type { RelayPendingAction } from "../api/bindings/RelayPendingAction";
import type { ServerEvent } from "../api/bindings/ServerEvent";
import type { Question } from "../api/bindings/Question";
import type { RequestResolution } from "../api/bindings/RequestResolution";
import type { FilePreviewContent } from "../api/bindings/FilePreviewContent";
import type { Item } from "../api/bindings/Item";
import type { ThreadSummary } from "../api/bindings/ThreadSummary";
import type { Result } from "../api/protocol";

const drafts = new Map<string, string>();
export function Workspace({
  host,
  workspaceEvent,
  leave,
  client,
  demo,
  projectUpdate,
  resync,
}: {
  projectUpdate: Result<"projects.list">["projects"] | undefined;
  resync: number;
  client: Client;
  demo: boolean;
  host: string;
  workspaceEvent: React.RefObject<((event: ServerEvent) => void) | null>;
  leave(): void;
}) {
  const [projects, setProjects] = useState<Result<"projects.list">["projects"]>([]);
  const [agents, setAgents] = useState<Result<"agents.list">["agents"]>([]);
  const [project, setProject] = useState("");
  const [agent, setAgent] = useState("");
  const [page, setPage] = useState<Result<"threads.list"> & { pages: number }>();
  const listing = useRef<Set<string> | null>(null);
  const missingRows = useRef(new Set<string>());
  const [thread, setThread] = useState("");
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [pageFailed, setPageFailed] = useState(false);
  const [path, setPath] = useState("");
  const [preview, setPreview] = useState<FilePreviewContent>();
  const [text, setText] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [, refresh] = useState(0);
  const active = useRef(false);
  const stream = useRef<ThreadStream | null>(null);
  const [past] = useState(() => pastOf(client));
  useLayoutEffect(() => {
    const shown = (id: string) => stream.current?.id === id;
    workspaceEvent.current = (event) => {
      past.handlePastEvent(event, shown);
      if (event.event === "thread.event") stream.current?.push(event.data);
      if (event.event === "app.resync") {
        void stream.current?.reopen();
        if (project) void listThreads(project).catch((e) => setError(errorText(e)));
      }
      if (event.event === "threads.upserted" && (missingRows.current.size || listing.current?.size)) {
        let restored = false;
        for (const { id } of event.data.threads) {
          listing.current?.delete(id);
          if (missingRows.current.delete(id)) restored = true;
        }
        if (restored) void listThreads(project).catch((e) => setError(errorText(e)));
      }
      if (event.event === "threads.removed") {
        const removed = new Set(event.data.threadIds);
        for (const id of removed) listing.current?.add(id);
        for (const row of page?.threads ?? []) if (removed.has(row.id)) missingRows.current.add(row.id);
        setPage((list) => {
          if (!list) return list;
          const threads = list.threads.filter((row) => !removed.has(row.id));
          return threads.length === list.threads.length ? list : { ...list, threads };
        });
        if (thread && removed.has(thread)) {
          // Supersede any pending open even on hosts that only removed existing subscriptions.
          void client.rpc("threads.close", { threadId: thread }).catch(() => undefined);
          stream.current?.close();
          stream.current = null;
          setFiles(false);
          setSnapshot(undefined);
          setThread("");
          setError("");
        }
      }
    };
    return () => { workspaceEvent.current = null; };
  }, [workspaceEvent, past, thread, project, page]);
  const before = past.usePast((s) => s[thread]);
  const history = before?.history;
  const epoch = client.epoch;
  const journal = client.journal();
  const scope = JSON.stringify([client.card(), client.device, project, thread]);
  const valid = () => epoch === client.epoch;
  useEffect(() => {
    setText(drafts.get(scope) ?? "");
  }, [scope]);
  async function run(fn: () => Promise<void>) {
    if (active.current || !valid()) return;
    active.current = true;
    setBusy(true);
    setError("");
    try {
      await fn();
    } catch (e) {
      if (valid()) setError(errorText(e));
    } finally {
      active.current = false;
      setBusy(false);
    }
  }
  // Project notifications do not change connection ownership or remount the chat.
  const latestProjects = useRef(0);
  useEffect(() => {
    let disposed = false;
    const generation = ++latestProjects.current;
    void Promise.all([client.rpc("projects.list", {}), client.rpc("agents.list", {})])
      .then(async ([list, available]) => {
        if (disposed || !valid()) return;
        setAgents(available.agents.filter((a) => a.installed));
        if (generation !== latestProjects.current) return;
        const visible = list.projects.filter((p) => p.exists && !p.hidden);
        setProjects(visible);
        if (project && !visible.some((p) => p.path === project)) await select("");
        else if (demo && !project && visible[0]) await select(visible[0].path, "first");
      })
      .catch((e: unknown) => { if (!disposed && valid()) setError(errorText(e)); });
    return () => { disposed = true; };
  }, [resync]);
  useEffect(() => {
    if (!projectUpdate) return;
    latestProjects.current++;
    const visible = projectUpdate.filter((p) => p.exists && !p.hidden);
    setProjects(visible);
    if (project && !visible.some((p) => p.path === project)) {
      void select("").catch((e: unknown) => setError(errorText(e)));
    }
  }, [projectUpdate]);
  useEffect(() => {
    if (!thread) return;
    setPageFailed(false);
    const failures = watchFailures(seeFailure);
    const live = new ThreadStream(
      thread,
      () => {
        // Both can have changed whenever the thread is opened again.
        void past.checkPast(thread, true);
        return client.rpc("threads.open", { threadId: thread, limit: 40, deferTerminalOutput: true, deferImages: true });
      },
      (result) => {
        if (!valid()) return;
        setSnapshot(result);
        failures.show(result?.thread);
      },
      () => setError(t("刷新失败，请重新打开会话。", "Refresh failed. Reopen the conversation.")),
      () => client.rpc("threads.relayActions", { threadId: thread }),
    );
    stream.current = live;
    void live.reopen();
    // What loads above keeps its distance from the end, so the reader stays where they are.
    const unwatch = past.usePast.subscribe((now, was) => {
      const el = scroller.current;
      if (el && now[thread]?.history !== was[thread]?.history) prependOffset.current = el.scrollHeight - el.scrollTop;
    });
    return () => {
      unwatch();
      failures.stop();
      live.close();
      stream.current = null;
    };
  }, [thread]);

  /** Nothing has to remind of a failure any more. */
  function seeFailure(threadId: string, failureId: string) {
    void client.rpc("threads.acknowledgeFailure", { threadId, failureId }).catch(() => undefined);
    setPage((list) => list && { ...list, threads: list.threads.map((s) => (s.id === threadId ? { ...s, unseenFailureId: null } : s)) });
  }

  async function listThreads(projectPath: string, after?: string) {
    if (after && listing.current) return;
    // Only remember removals from this project, plus those that overtake its pending read.
    const removed = listing.current = new Set<string>();
    const current = () => valid() && listing.current === removed;
    try {
      const next = await readThreadPages(
        (cursor) => client.rpc("threads.list", { projectPath, limit: 40, cursor: cursor ?? after }),
        after || projectPath !== project ? 1 : page?.pages ?? 1,
        current,
      );
      if (!next || !current()) return;
      const rows = next.threads.filter((row) => {
        if (!removed.has(row.id)) {
          missingRows.current.delete(row.id);
          return true;
        }
        missingRows.current.add(row.id);
        return false;
      });
      setPage((list) => after && list
        ? { ...next, pages: list.pages + 1, threads: [...list.threads, ...rows] }
        : { ...next, threads: rows });
    } catch (error) {
      if (current()) throw error;
    } finally {
      if (current()) listing.current = null;
    }
  }

  async function select(path: string, id = "") {
    if (thread && thread !== id) await client.rpc("threads.close", { threadId: thread });
    if (!valid()) return;
    atBottom.current = true;
    setCompose(false);
    setFiles(false);
    setSnapshot(undefined);
    setThread(id);
    setProject(path);
    setPreview(undefined);
    setPath("");
    setAgent("");
    if (path !== project) {
      listing.current = null;
      missingRows.current.clear();
      setPage(undefined);
      if (path) await listThreads(path);
    }
  }

  async function deliver(attempt: Attempt, recoverOnly = false) {
    const id = await client.deliver(attempt, recoverOnly).catch((e: unknown) => {
      // The conversation may have gone on in another thread since this one was opened.
      if (thread) void past.checkPast(thread);
      throw e;
    });
    if (!valid()) return;
    const first = attempt.params.content[0];
    const original = first?.type === "text" ? first.text : undefined;
    if (original !== undefined && drafts.get(attempt.scope) === original) {
      drafts.delete(attempt.scope);
      if (scope === attempt.scope) setText((value) => value === original ? "" : value);
    }
    if (attempt.method === "threads.start" && scope === attempt.scope) {
      await select(attempt.project, id);
      if (valid()) await listThreads(attempt.project);
    } else if (thread === id) {
      await stream.current?.refreshActions();
    }
  }

  function submit(steer: boolean) {
    void run(async () => {
      if (!text.trim() || (thread && !takesInput)) return;
      const params = { content: [{ type: "text" as const, text }], clientMessageId: crypto.randomUUID() };
      await deliver(thread
        ? { scope, project, method: "threads.send", params: { ...params, threadId: thread, mode: steer ? "steer" : "queue" } }
        : { scope, project, method: "threads.start", params: { ...params, cwd: project, agentId: agent, options: {} } });
    });
  }

  const [files, setFiles] = useState(false);
  const [compose, setCompose] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const atBottom = useRef(true);
  const prependOffset = useRef<number | undefined>(undefined);
  const projectName = projects.find((p) => p.path === project)?.name || project;
  const title =
    snapshot?.thread.title ||
    page?.threads.find((s) => s.id === thread)?.title ||
    t("新会话", "New conversation");
  const opened = !!thread || compose;
  const activeAgent = agents.find((a) => a.id === snapshot?.thread.agentId);
  const name = activeAgent?.name || snapshot?.thread.agentId;
  const running = turnRunning(snapshot?.thread.status, snapshot?.pendingRequests);
  // Its parent's session passes messages on to such a child while it works.
  const guided = guidedChild(snapshot?.thread);
  const successor = before && before.active !== thread ? before.active : undefined;
  const takesInput = !successor && (guided || !!snapshot?.thread.resumable);
  const canSteer = guided || (running && steerableThread(snapshot?.thread) && !!activeAgent?.capabilities.midTurnInput);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && prependOffset.current !== undefined) {
      el.scrollTop = el.scrollHeight - prependOffset.current;
    } else if (el && atBottom.current) el.scrollTop = el.scrollHeight;
    prependOffset.current = undefined;
  }, [snapshot, history]);
  // The open thread can hold earlier segments as well. Those show in their own place.
  const begins = history?.first ?? 0;
  const items = snapshot?.items.filter((item) => item.ordinal >= begins);
  const lacksOwn = !!snapshot?.hasMore && (snapshot.items[0]?.ordinal ?? Infinity) > begins;
  function navigate(path: string, id = "") {
    if (id && id === thread) return;
    void run(() => select(path, id));
  }
  function newChat() {
    void run(async () => {
      await select(project);
      setCompose(true);
      if (agents.length === 1) setAgent(agents[0]!.id);
    });
  }
  async function revoke() {
    if (!confirm(t("撤销此浏览器对 " + host + " 的访问权限？", "Revoke this browser on " + host + "?")))
      return;
    const id = client.card();
    try {
      await client.rpc("remote.revokeDevice", { deviceId: client.device });
    } catch {
      setError(t("未能确认撤销，请在电脑上移除此浏览器。", "Check revocation on your computer."));
      return;
    }
    if (valid()) {
      leave();
      client.switch("forget", { id });
    }
  }
  const computer = (
    <div className="computerBar">
      <button className="switchHost" title={t("切换电脑", "Switch computer")} onClick={leave}>
        <span className="tile">
          <Laptop />
        </span>
        <span>
          <strong>{host}</strong>
          <small>
            <i className="dot online" />
            {t("已连接", "Connected")}
          </small>
        </span>
        <ChevronDown />
      </button>
      <More>
        <button onClick={leave}>
          <LogOut />
          {t("断开连接", "Disconnect")}
        </button>
        <button className="danger" onClick={() => void run(revoke)}>
          <Trash2 />
          {t("撤销此浏览器的权限", "Revoke this browser")}
        </button>
      </More>
    </div>
  );
  const rows = (
    <>
      {" "}
      {page?.threads.map((s) => (
        <button
          key={s.id}
          className={"session row " + (thread === s.id ? "selected" : "")}
          onClick={() => navigate(project, s.id)}
        >
          <MessageSquare />
          <span>{s.title || t("未命名会话", "Untitled")}</span>
          {(hasUnseenFailure(s) || atWork(s)) && (
            <i
              className={s.status === "running" ? "works" : "dot " + s.status}
              title={
                s.status === "running"
                  ? t("进行中", "Running")
                  : s.status === "error"
                    ? t("出错", "Error")
                    : t("待确认", "Needs review")
              }
            />
          )}
        </button>
      ))}
      {page?.nextCursor && (
        <button
          className="ghost"
          onClick={() => void run(() => listThreads(project, page.nextCursor!))}
        >
          {t("加载更多", "Load more")}
        </button>
      )}
      {page && !page.threads.length && <p className="quiet">{t("还没有会话", "No conversations yet")}</p>}
    </>
  );
  return (
    <main
      className={
        "workspace " +
        (collapsed ? "collapsed " : "") +
        (opened ? "chatView" : project ? "listView" : "projectView")
      }
    >
      <fieldset disabled={busy} className="layout">
        <aside>
          <header className="sideHead">
            <Brand />
            <button
              className="icon desktop"
              title={t("收起侧栏", "Hide sidebar")}
              onClick={() => setCollapsed(true)}
            >
              <PanelLeft />
            </button>
          </header>
          {computer}
          <div className="browse">
            <header>
              <h2>{t("项目", "Projects")}</h2>
              <small>{projects.length}</small>
            </header>
            {!busy && !projects.length && (
              <p className="quiet">{t("电脑上暂无可用项目", "No projects available")}</p>
            )}
            {projects.map((p) => (
              <div key={p.path}>
                <button className="row project" title={p.path} onClick={() => navigate(p.path)}>
                  {project === p.path ? <FolderOpen /> : <Folder />}
                  <span>{p.name}</span>
                  {project === p.path ? (
                    <ChevronDown className="trail" />
                  ) : (
                    <ChevronRight className="trail" />
                  )}
                </button>
                {p.path === project && (
                  <div className="desktop child">
                    <button className="row create" onClick={newChat}>
                      <Plus />
                      {t("新会话", "New conversation")}
                    </button>
                    {rows}
                  </div>
                )}
              </div>
            ))}
          </div>
        </aside>
        <section className="room">
          <header className="roomHead">
            <button
              className="icon mobile"
              aria-label={t("返回", "Back")}
              onClick={() => navigate(opened ? project : "")}
            >
              <ChevronLeft />
            </button>
            {collapsed && (
              <button
                className="icon desktop"
                title={t("展开侧栏", "Show sidebar")}
                onClick={() => setCollapsed(false)}
              >
                <PanelLeft />
              </button>
            )}
            <div className="heading">
              <strong>{opened ? title : projectName || t("工作区", "Workspace")}</strong>
              <small>
                {host}
                {opened && " / " + projectName}
              </small>
            </div>
            {project && (
              <button
                className="icon"
                aria-label={t("文件和差异", "Files and changes")}
                title={t("文件和差异", "Files and changes")}
                onClick={() => setFiles(true)}
              >
                <FileCode2 />
              </button>
            )}
            {project && !opened && (
              <button className="icon mobile" aria-label={t("新会话", "New chat")} onClick={newChat}>
                <SquarePen />
              </button>
            )}
            {opened && (
              <button className="icon mobile" aria-label={t("切换电脑", "Switch computer")} onClick={leave}>
                <Laptop />
              </button>
            )}
          </header>
          {!opened ? (
            <>
              <div className="mobile browse">{rows}</div>
              <div className="blank desktop">
                <span className="tile">{project ? <MessageSquare /> : <Folder />}</span>
                <h2>{project ? projectName : t("选择一个项目", "Choose a project")}</h2>
                <p>
                  {project
                    ? t(
                        "从侧栏打开会话，或开始新的对话。",
                        "Open a conversation from the sidebar, or start a new one.",
                      )
                    : t(
                        "从左侧打开电脑上的项目，继续上次的工作。",
                        "Open a project from the sidebar to continue your work.",
                      )}
                </p>
                {project && (
                  <button className="primary" onClick={newChat}>
                    <SquarePen />
                    {t("新会话", "New conversation")}
                  </button>
                )}
              </div>
            </>
          ) : (
            <>
              <div
                className="scroll"
                ref={scroller}
                onScroll={(e) => {
                  const el = e.currentTarget;
                  atBottom.current = el.scrollHeight - el.clientHeight - el.scrollTop < 72;
                }}
              >
                <div className="measure">
                  {compose && (
                    <div className="blank">
                      <Sparkles />
                      <h2>{t("想做点什么？", "What would you like to do?")}</h2>
                    </div>
                  )}
                  {snapshot && before && (!lacksOwn || !!history?.segments.length) && (
                    <Earlier key={thread} past={before} snapshot={snapshot} agents={agents} client={client} load={() => void past.loadEarlier(thread)}
                      message={(item) => <Message item={item} threads={page?.threads} agents={agents} />} />
                  )}
                  {lacksOwn && (
                    <button
                      className="ghost"
                      onClick={() =>
                        void run(async () => {
                          const before = snapshot.items[0]?.ordinal;
                          if (before == null) return;
                          const live = stream.current;
                          if (!live) return;
                          const snapshotSeq = live.snapshotSeq;
                          setPageFailed(false);
                          try {
                            const added = await live.loadOlder(() => client.rpc("threads.items", {
                              threadId: thread,
                              before,
                              snapshotSeq,
                              limit: 40,
                              deferTerminalOutput: true,
                              deferImages: true,
                            }));
                            const el = scroller.current;
                            if (added && el) {
                              prependOffset.current = el.scrollHeight - el.scrollTop;
                              atBottom.current = false;
                            }
                          } catch (e) {
                            if (stream.current !== live) return;
                            if (!(e instanceof Error && e.message === "history_changed")) {
                              setPageFailed(true);
                              throw e;
                            }
                            await live.reopen();
                          }
                        })
                      }
                    >
                      {pageFailed ? t("重试", "Retry") : t("更早的消息", "Earlier messages")}
                    </button>
                  )}
                  {items?.map((item) => (
                    <Message key={item.id} item={item} threads={page?.threads} agents={agents} />
                  ))}
                  {snapshot?.queue.map((q) => (
                    <p className="queued" key={q.id}>
                      {t("排队中", "Queued")} ·{" "}
                      {q.content.map((c) => (c.type === "text" ? c.text : c.type)).join("")}
                      {running && snapshot.thread.live && snapshot.thread.resumable && activeAgent && (canSteer || !snapshot.pendingActions?.length) && snapshot.turnId && snapshot.incarnation && (
                        <button onClick={() => {
                          if (!canSteer && !confirm(t("停止当前任务并优先发送这条消息？", "Stop the current task and send this message next?"))) return;
                          void run(async () => {
                            await client.rpc("threads.steerQueued", {
                              threadId: thread, queueId: q.id, stopAndSend: !canSteer,
                              turnId: snapshot.turnId!, incarnation: snapshot.incarnation!,
                            });
                            await stream.current?.refreshActions();
                          });
                        }}>
                          {canSteer ? t("引导", "Steer") : t("停止并发送", "Stop and send")}
                        </button>
                      )}
                      {snapshot.thread.resumable && ["idle", "error"].includes(snapshot.thread.status) && (
                        <button onClick={() => void run(async () => {
                          await client.rpc("threads.steerQueued", { threadId: thread, queueId: q.id });
                          await stream.current?.refreshActions();
                        })}>{t("发送", "Send")}</button>
                      )}
                      <button onClick={() => void run(async () => {
                        await client.rpc("threads.cancelQueued", { threadId: thread, queueId: q.id });
                      })}>{t("取消", "Cancel")}</button>
                    </p>
                  ))}
                  {snapshot?.incarnation &&
                    snapshot.pendingActions?.map((a) => (
                      <Decision
                        key={a.actionId}
                        action={a}
                        host={host + " · " + projectName}
                        respond={(resolution) =>
                          void run(async () => {
                            await stream.current?.answer(a.actionId, (incarnation) => client.rpc("threads.respond", {
                              threadId: thread,
                              incarnation,
                              actionId: a.actionId,
                              requestId: a.requestId,
                              resolution,
                            }));
                          })
                        }
                      />
                    ))}
                </div>
              </div>
              <div className="dock">
                <div className="measure">
                  {successor && <Succeeded go={before?.activeMissing ? undefined : () => navigate(project, successor)} />}
                  {successor && !text && !running ? null : <div className="composer">
                    <textarea
                      readOnly={!!thread && !takesInput}
                      rows={2}
                      aria-label={t("消息", "Message")}
                      placeholder={guided ? t("引导这个子会话，它会在下一步之前读到…", "Guide this child. It reads this before its next step…")
                        : t("发消息，或描述一个任务…", "Send a message or describe a task…")}
                      value={text}
                      onChange={(e) => {
                        drafts.set(scope, e.target.value);
                        setText(e.target.value);
                      }}
                      onKeyDown={(e) => {
                        if (
                          !e.nativeEvent.isComposing &&
                          e.key === "Enter" &&
                          !e.shiftKey &&
                          matchMedia("(pointer:fine)").matches &&
                          (thread ? snapshot : agent)
                        ) {
                          e.preventDefault();
                          submit(canSteer);
                        }
                      }}
                    />
                    <div className="tools">
                      <button
                        className="icon"
                        title={t("查看文件", "View files")}
                        onClick={() => setFiles(true)}
                      >
                        <Plus />
                      </button>
                      {!thread ? (
                        <select
                          aria-label={t("选择助手", "Choose an agent")}
                          value={agent}
                          onChange={(e) => setAgent(e.target.value)}
                        >
                          <option value="">{t("选择助手", "Choose agent")}</option>
                          {agents.map((a) => (
                            <option key={a.id} value={a.id}>
                              {a.name}
                            </option>
                          ))}
                        </select>
                      ) : (
                        <small>{name}{running && atWork(snapshot?.thread) && t(" · 处理中", " · Working")}</small>
                      )}
                      <span className="spacer" />
                      {snapshot?.turnId && snapshot.incarnation && (
                        <>
                          {text.trim() && canSteer && !guided && (
                            <button onClick={() => submit(false)}>{t("排队", "Queue")}</button>
                          )}
                          <button
                            className="icon stop"
                            title={t("停止", "Stop")}
                            onClick={() =>
                              void run(async () => {
                                if (
                                  confirm(
                                    t("停止 " + host + " 上的当前任务？", "Stop this turn on " + host + "?"),
                                  )
                                ) {
                                  await client.rpc("threads.interrupt", {
                                    threadId: thread,
                                    turnId: snapshot.turnId!,
                                    incarnation: snapshot.incarnation!,
                                  });
                                  await stream.current?.refreshActions();
                                }
                              })
                            }
                          >
                            <Square fill="currentColor" size={14} />
                          </button>
                        </>
                      )}
                      <button
                        className="icon primary"
                        aria-label={canSteer ? t("引导", "Steer") : running || snapshot?.thread.status === "awaiting_input" ? t("排队", "Queue") : t("发送", "Send")}
                        disabled={!text.trim() || (thread ? !takesInput : !agent)}
                        onClick={() => submit(canSteer)}
                      >
                        <ArrowUp />
                      </button>
                    </div>
                  </div>}
                </div>
              </div>
            </>
          )}
        </section>
        {(error || journal.size > 0) && (
          <div className="alerts">
            {error && (
              <div role="alert">
                {error}
                <button className="icon" onClick={() => setError("")}>
                  <X />
                </button>
              </div>
            )}
            {[...journal].map(([id, a]) => (
              <div key={id}>
                {t("发送结果待确认", "Delivery unconfirmed")}
                <button
                  onClick={() =>
                    void run(async () => {
                      await deliver(a, true);
                    })
                  }
                >
                  {t("查回执", "Check receipt")}
                </button>
                <button
                  onClick={() => {
                    if (confirm(t("丢弃这条恢复记录？", "Discard this recovery record?"))) {
                      journal.delete(id);
                      refresh((n) => n + 1);
                    }
                  }}
                >
                  {t("丢弃", "Discard")}
                </button>
              </div>
            ))}
          </div>
        )}
      </fieldset>
      {files && (
        <Dialog title={t("查看文件", "Inspect files")} close={() => setFiles(false)}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void run(async () =>
                setPreview((await client.rpc("workspace.readFile", { cwd: project, path, edge: 2048 })).content),
              );
            }}
          >
            <input
              autoFocus
              aria-label={t("相对路径", "Relative path")}
              placeholder={t("输入项目内路径", "Path inside this project")}
              value={path}
              onChange={(e) => {
                setPath(e.target.value);
                setPreview(undefined);
              }}
              disabled={busy}
            />
            <button className="primary" disabled={busy || !path}>
              {t("打开", "Open")}
            </button>
            <button
              type="button"
              disabled={busy || !path}
              onClick={() =>
                void run(async () => {
                  const r = await client.rpc("workspace.gitDiff", { cwd: project, path });
                  setPreview({
                    kind: "text",
                    text: r.diff ?? t("无文本差异", "No text diff"),
                    language: null,
                    truncated: r.truncated,
                  });
                })
              }
            >
              <GitCompare />
              {t("差异", "Diff")}
            </button>
          </form>
          {error && <p role="alert">{error}</p>}
          {preview?.kind === "text" && (
            <pre>
              {preview.text}
              {preview.truncated && t("\n[已截断]", "\n[Truncated]")}
            </pre>
          )}
          {preview?.kind === "unsupported" && <p>{preview.reason}</p>}
          {preview?.kind === "image" && /^image\/(png|jpeg|gif|webp)$/.test(preview.mimeType) && (
            <img alt={t("预览", "Preview")} src={"data:" + preview.mimeType + ";base64," + preview.base64} />
          )}
        </Dialog>
      )}
    </main>
  );
}

const OUTCOMES = {
  ended: <CircleCheck aria-label={t("已完成", "Finished")} />,
  stopped: <Ban aria-label={t("已停止", "Stopped")} />,
  failed: <CircleAlert className="danger" aria-label={t("失败", "Failed")} />,
};

function Message({ item, threads, agents }: { item: Item; threads: ThreadSummary[] | undefined; agents: Result<"agents.list">["agents"] }) {
  switch (item.type) {
    case "agent_message":
      return <article>{item.text}</article>;
    case "user_message": {
      const { from } = item;
      const handoff = splitHandoff(item.content);
      const text = (handoff?.content ?? item.content).map((c) => (c.type === "text" ? c.text : t("[附件]", "[Attachment]"))).join("");
      // As on the main page: how children ended, in place of the words in which the agent reads of it.
      if (from?.type === "arco") return from.children.map((child, i) => (
        <p className="trace" key={i}>
          <CornerDownRight />
          {calledInNews(text, child.threadId) ?? t("子会话", "Child session")}
          {OUTCOMES[child.result]}
          {child.turn && child.turn > 1 ? <small>{t(`第 ${child.turn} 轮`, `Turn ${child.turn}`)}</small> : null}
        </p>
      ));
      return (
        <>
          {from && (
            <p className="trace">
              <MessageSquare />
              {threads?.find((s) => s.id === from.threadId)?.title || t("由此启动", "Started by")}
            </p>
          )}
          {handoff && <Quoted quotes={handoff.quotes} agents={agents} />}
          {text && <article className={from ? "quiet" : "bubble"}>{text}</article>}
        </>
      );
    }
    case "tool_call":
      return (
        <p className="trace">
          <Terminal />
          {item.title}
        </p>
      );
    case "notice":
      return <p className="quiet">{item.text}</p>;
    case "reasoning":
      return (
        <details>
          <summary>{t("思考过程", "Reasoning")}</summary>
          {item.text}
        </details>
      );
    case "plan":
      return (
        <ol>
          {item.entries.map((e, i) => (
            <li key={i}>{e.content}</li>
          ))}
        </ol>
      );
    case "request":
      if (item.requestId.startsWith("arco:suggested-reply:")) return null;
      return item.resolution ? (
        <p className="trace">
          {item.resolution.type === "cancelled" ? <Ban aria-label={t("已取消", "Cancelled")} /> : <Check />}
          {item.title}
        </p>
      ) : null;
    case "turn_end":
      return item.stopReason === "error" ? <p role="alert">{t("本轮出错", "Turn failed")}</p> : null;
  }
}

function QuestionField({ question, name }: { question: Question; name: string }) {
  const [custom, setCustom] = useState(false);
  const exclusive = question.allowFreeText && !question.multiSelect && question.choices.length > 0;
  return (
    <div>
      <p>{question.text}{question.optional && <small> · {t("可选", "Optional")}</small>}</p>
      {question.choices.map((choice) => (
        <label key={choice.label}>
          <input type={question.multiSelect ? "checkbox" : "radio"} name={name} value={choice.label}
            onChange={() => setCustom(false)} />
          {choice.label} {choice.description}
        </label>
      ))}
      {question.optional && !question.multiSelect && question.choices.length > 0 && (
        <label>
          <input type="radio" name={name} value="" onChange={() => setCustom(false)} />
          {t("跳过", "Skip")}
        </label>
      )}
      {exclusive && (
        <label>
          <input type="radio" name={name} value="" checked={custom} onChange={() => setCustom(true)} />
          {t("自己填写", "Write my own answer")}
        </label>
      )}
      {question.allowFreeText && <input name={name} aria-label={question.text} hidden={exclusive && !custom} disabled={exclusive && !custom} />}
    </div>
  );
}

function Decision({
  action,
  host,
  respond,
}: {
  action: RelayPendingAction;
  host: string;
  respond(r: RequestResolution): void;
}) {
  const { title, detail, body } = action.request;
  const suggested = action.requestId.startsWith("arco:suggested-reply:") && body.type === "questions";
  return (
    <section className="decision">
      <div className="caption">
        {suggested ? <MessageSquare /> : <ShieldAlert />}
        {suggested ? t("从正文识别 · 可选回复", "Suggested replies") : t("等待确认", "Needs review")}
        <small>{host}</small>
      </div>
      {!suggested && <h3>{title}</h3>}
      {detail && <pre>{detail}</pre>}
      {action.uncertain ? (
        <p>{t("结果待确认，请在电脑上查看。", "Check the result on your computer.")}</p>
      ) : body.type === "permission" ? (
        <div className="choices">
          {body.options.map((p) => {
            const kind = {
              allow_once: t("允许一次", "Allow once"),
              allow_always: t("始终允许", "Always allow"),
              reject_once: t("拒绝", "Deny"),
              reject_always: t("始终拒绝", "Always deny"),
            }[p.kind];
            return (
              <button
                className={p.kind}
                key={p.id}
                title={p.label}
                onClick={() => {
                  if (confirm(host + " · " + p.label + " · " + kind + "?"))
                    respond({ type: "selected", optionId: p.id });
                }}
              >
                {p.kind.startsWith("allow") ? <Check /> : <X />}
                {p.label === kind || /^(Allow once|Always allow|Deny|Reject|Always deny)$/i.test(p.label)
                  ? kind
                  : p.label + " · " + kind}
              </button>
            );
          })}
        </div>
      ) : body.type === "questions" ? (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            const data = new FormData(e.currentTarget);
            const answers = Object.fromEntries(
              body.questions.map((q, i) => [q.id, data.getAll(String(i)).map(String).filter((v) => v.trim())] as const)
                .filter(([, values]) => values.length),
            );
            if (body.questions.some((q) => {
              const values = answers[q.id] ?? [];
              return (!q.optional && !values.length) || (!q.multiSelect && values.length > 1);
            })) {
              window.alert(t("请回答每个必填问题。单选题只能选择一项或填写一个答案。", "Answer all required questions. For single choice, select one option or enter one answer."));
              return;
            }
            if (confirm(t("向 " + host + " 提交回答？", "Submit answers to " + host + "?")))
              respond({ type: "answered", answers });
          }}
        >
          {body.questions.map((q, i) => (
            <QuestionField key={q.id} question={q} name={String(i)} />
          ))}
          <button className="primary">{suggested ? t("发送回复", "Send reply") : t("提交回答", "Submit answers")}</button>
          {suggested && <button type="button" onClick={() => respond({ type: "cancelled" })}>{t("忽略", "Dismiss")}</button>}
        </form>
      ) : (
        t("请在电脑上处理", "Review on your computer")
      )}
    </section>
  );
}
