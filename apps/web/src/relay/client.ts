import { devicePlatform } from "../api/devicePlatform";
import type { Method as CommonMethod, Params, Result } from "../api/protocol";
import type { RelayActions } from "../api/bindings/RelayActions";
import type { RelayThreadOpenResult } from "../api/bindings/RelayThreadOpenResult";
import type { RelayRespondParams } from "../api/bindings/RelayRespondParams";
import type { RelayInterruptParams } from "../api/bindings/RelayInterruptParams";

type Method = CommonMethod | "threads.relayActions";
type Input<M extends Method> = M extends "threads.respond" ? RelayRespondParams :
  M extends "threads.interrupt" ? RelayInterruptParams : M extends CommonMethod ? Params<M> : { threadId: string };
type Output<M extends Method> = M extends "threads.open" ? RelayThreadOpenResult :
  M extends CommonMethod ? Result<M> : RelayActions;
type Waiting = { resolve: (value: unknown) => void; reject: (error: Error) => void; timer: number };
export type Host = { id: string; origin: string; name?: string; locked?: boolean; temporary?: boolean; pending?: boolean };
export type Attempt = { scope: string; project: string } & ({ method: "threads.start"; params: Params<"threads.start"> } |
  { method: "threads.send"; params: Params<"threads.send"> });

export class Client {
  private worker = new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
  private id = 0;
  private retry?: number;
  private backoff = 500;
  private requests = new Map<number, Waiting>();
  private attempts = new Map<string, Map<string, Attempt>>();
  private selected = "";
  epoch = 0;
  device = "";
  connected = false;
  notify: (type: string, value: unknown) => void = () => {};

  start() {
    this.worker.onmessage = ({ data: { type, value, epoch } }) => {
      if (epoch !== this.epoch) return;
      if (type === "verified") {
        this.selected = value.id;
        this.device = value.device;
        void this.hello(epoch);
      } else if (type === "rpc") {
        const frame = value;
        if (frame.event) return this.notify("event", frame);
        const outstanding = this.requests.get(frame.id);
        if (!outstanding) return;
        this.requests.delete(frame.id);
        clearTimeout(outstanding.timer);
        if (frame.error) outstanding.reject(Error(frame.error.code));
        else outstanding.resolve(frame.result ?? {});
      } else if (type === "failure") {
        const retry = this.connected || this.backoff > 500;
        this.reset();
        this.notify(type, value);
        if (retry && this.selected && ["Disconnected", "Connection timed out"].includes(value)) {
          this.backoff = Math.min(15000, this.backoff * 2);
          this.retry = window.setTimeout(() => this.switch("open", { id: this.selected }), this.backoff * (0.75 + Math.random() / 2));
        }
      } else this.notify(type, value);
    };
    this.worker.onerror = () => { this.reset(); this.notify("failure", "Relay worker unavailable"); };
    this.worker.postMessage({ type: "init", epoch: 0 });
    window.addEventListener("beforeunload", e => {
      if ([...this.attempts.values()].some(a => a.size)) { e.preventDefault(); e.returnValue = true; }
    });
  }

  private async hello(epoch: number) {
    try {
      const info = await this.rpc("app.hello", {
        protocolVersion: 1, clientName: "Arco Web", devicePlatform: devicePlatform(),
        deflate: true, toolSummaries: true, newEvents: true,
      });
      if (!info.remoteClient || info.protocolVersion !== 1 || !info.relayActionsV1) throw Error();
      this.connected = true;
      this.worker.postMessage({type: "name", id: this.selected, name: info.hostname, initial: true, epoch});
      this.backoff = 500;
      await this.rpc("app.presence", { visible: !document.hidden });
      if (epoch === this.epoch) this.notify("online", info.hostname);
    } catch {
      if (epoch !== this.epoch) return;
      this.switch("close");
      this.notify("failure", "Cannot verify host or incompatible version");
    }
  }

  private reset() {
    this.connected = false;
    clearTimeout(this.retry);
    for (const waiting of this.requests.values()) {
      clearTimeout(waiting.timer);
      waiting.reject(Error("Disconnected"));
    }
    this.requests.clear();
  }

  switch(type: string, args: { id?: string; offer?: string; remember?: boolean } = {}) {
    this.reset();
    this.epoch++;
    if (type === "open") this.selected = args.id!;
    else { this.selected = ""; this.backoff = 500; }
    this.worker.postMessage({ type, ...args, epoch: this.epoch });
  }

  rpc<M extends Method>(method: M, params: Input<M>): Promise<Output<M>> {
    if (!this.connected && method !== "app.hello") return Promise.reject(Error("Disconnected"));
    if (this.requests.size >= 32) return Promise.reject(Error("Busy"));
    const id = ++this.id;
    return new Promise((resolve, reject) => {
      const timer = window.setTimeout(() => {
        this.requests.delete(id);
        reject(Error("Response timed out"));
      }, method === "app.hello" ? 6000 : 120000);
      this.requests.set(id, { resolve: resolve as Waiting["resolve"], reject, timer });
      this.worker.postMessage({ type: "rpc", epoch: this.epoch, request: { id, method, params } });
    });
  }

  journal() {
    const key = this.selected + "/" + this.device;
    let journal = this.attempts.get(key);
    if (!journal) this.attempts.set(key, journal = new Map());
    return journal;
  }

  card() { return this.selected; }

  rename(id: string, name: string) {
    this.worker.postMessage({type: "name", id, name, epoch: this.epoch});
  }

  async deliver(attempt: Attempt, recoverOnly = false) {
    const journal = this.journal();
    const id = attempt.params.clientMessageId!;
    if (!recoverOnly) {
      if (journal.size >= 32 || JSON.stringify([...journal.values(), attempt]).length > 4_000_000) throw Error("Check receipts first");
      journal.set(id, attempt);
    }
    if (attempt.method === "threads.start") {
      const { thread } = await this.rpc(attempt.method, { ...attempt.params, recoverOnly });
      journal.delete(id);
      return thread.id;
    }
    await this.rpc(attempt.method, { ...attempt.params, recoverOnly });
    journal.delete(id);
    return attempt.params.threadId;
  }
}
