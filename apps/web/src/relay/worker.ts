import { type Card, saved, save, forget } from "./storage";

interface Channel {
  connect(): Uint8Array<ArrayBuffer>;
  ready(frame: Uint8Array): Uint8Array<ArrayBuffer>;
  handshake(cipher: Uint8Array): Uint8Array<ArrayBuffer>;
  fingerprint(): string;
  accept(cipher: Uint8Array): string;
  enqueue(request: unknown): boolean;
  at_boundary(): boolean;
  next_fragment(): Uint8Array<ArrayBuffer> | undefined;
  decode(cipher: Uint8Array): unknown;
  assembling(): boolean;
  free(): void;
}
interface Wasm {
  default(): Promise<unknown>;
  relay_transport(): [string, string, number];
  generate_key(): Uint8Array<ArrayBuffer>;
  parse_invitation(offer: string): string;
  RelayChannel: new (target: string, key: Uint8Array, offer?: string) => Channel;
}

// Vite rewrites root-relative dynamic imports as source modules in dev.
// This reviewed static asset must be fetched directly from our own origin.
const path = new URL("/relay/arco_relay_channel.js", location.origin).href;
const cards = new Map<string, Card>();
const locked = new Set<string>();
let wasm: Wasm;
let protocol: string;
let connectPath: string;
let frameLimit: number;
let connection: WebSocket | undefined;
let channel: Channel | undefined;
let pending: string | undefined;
let epoch = 0;
let deadline = 0;
let renewal = 0;
let active = false;
let writing = false;
const send = (type: string, value?: unknown) => postMessage({ type, value, epoch });

function list() {
  send("hosts", [
    ...[...cards.values()].map(c => ({ id: c.id, origin: JSON.parse(c.target).origin,
      name: c.name, pending: !c.device, temporary: !c.remember })),
    ...[...locked].map(id => ({ id, origin: "Locked", locked: true })),
  ]);
}

function close() {
  writing = false;
  clearTimeout(deadline);
  clearTimeout(renewal);
  active = false;
  const old = connection;
  connection = undefined;
  old?.close();
  channel?.free();
  channel = undefined;
}

// One writer owns the Noise counter. Wait only in the writer, so selection,
// cancellation and inbound frames remain responsive on a slow uplink.
async function write(ws: WebSocket, cipher: Channel, generation: number) {
  try {
    writing = true;
    let end = performance.now() + 120000;
    while (ws === connection && epoch === generation) {
      const frame = cipher.next_fragment();
      if (!frame) break;
      if (ws.bufferedAmount > 256 * 1024) {
        let previous = ws.bufferedAmount;
        let progress = performance.now();
        while (ws.bufferedAmount > 64 * 1024) {
          await new Promise(resolve => setTimeout(resolve, 10));
          if (ws !== connection || generation !== epoch) return;
          if (ws.bufferedAmount < previous) progress = performance.now();
          previous = ws.bufferedAmount;
          if (performance.now() - progress > 10000 || performance.now() > end) throw Error();
        }
      }
      if (ws.readyState !== WebSocket.OPEN || performance.now() > end) throw Error();
      ws.send(frame);
      if (cipher.at_boundary()) end = performance.now() + 120000;
    }
    if (ws === connection) writing = false;
  } catch { if (ws === connection) fail("Disconnected"); }
}

function fail(message: string) {
  close();
  send("failure", message);
}

function timeout(ms: number) {
  clearTimeout(deadline);
  deadline = self.setTimeout(() => fail("Connection timed out"), ms);
}

function open(card: Card, offer?: string) {
  close();
  const cipher = new wasm.RelayChannel(card.target, card.key, offer);
  channel = cipher;
  const origin = JSON.parse(card.target).origin as string;
  const ws = new WebSocket(origin.replace(/^https:/, "wss:") + connectPath, protocol);
  connection = ws;
  ws.binaryType = "arraybuffer";
  let state = "ready";
  let fragmentStart = 0;
  timeout(18000);
  ws.onopen = () => {
    if (ws !== connection) return;
    if (ws.protocol !== protocol || ws.extensions) return fail("Unsupported relay");
    try {
      ws.send(cipher.connect());
    } catch {
      fail("Disconnected");
    }
  };
  ws.onclose = () => { if (ws === connection) fail("Disconnected"); };
  ws.onmessage = async ({ data }) => {
    if (ws !== connection) return;
    try {
      if (!(data instanceof ArrayBuffer) || data.byteLength > frameLimit) throw Error();
      const frame = new Uint8Array(data);
      if (state === "ready") {
        ws.send(cipher.ready(frame));
        state = "handshake";
        timeout(5000);
        return;
      }
      if (state === "handshake") {
        ws.send(cipher.handshake(frame));
        state = "accept";
        if (offer) {
          send("compare", cipher.fingerprint());
          timeout(65000);
        }
      } else if (state === "accept") {
        const id = cipher.accept(frame);
        if (!id || (card.device && card.device !== id)) throw Error();
        state = "saving";
        if (!card.device) {
          card.device = id;
          await save(card);
          if (ws !== connection) return;
          list();
        }
        if (offer) return open(card);
        state = "rpc";
        clearTimeout(deadline);
        renewal = self.setTimeout(() => fail("Disconnected"), 86390000);
        active = true;
        send("verified", { id: card.id, device: id });
      } else if (state === "rpc") {
        const packet = cipher.decode(frame);
        if (cipher.assembling()) {
          if (packet === undefined) {
            fragmentStart ||= Date.now();
            timeout(Math.max(0, Math.min(10000, fragmentStart + 120000 - Date.now())));
          }
        } else {
          fragmentStart = 0;
          clearTimeout(deadline);
        }
        if (packet !== undefined) send("rpc", packet);
      } else throw Error();
    } catch { if (ws === connection) fail("Authentication or protected storage failed"); }
  };
}

self.onmessage = async ({ data }) => {
  try {
    if (data.type === "init") {
      if (location.protocol !== "https:" && location.hostname !== "127.0.0.1" && location.hostname !== "localhost")
        return fail("Use the trusted HTTPS site");
      wasm = await import(/* @vite-ignore */ path);
      await wasm.default();
      if (typeof wasm.relay_transport !== "function") return fail("Relay build unavailable");
      [protocol, connectPath, frameLimit] = wasm.relay_transport();
      if (protocol !== "arco.relay.v3") return fail("Unsupported relay");
      try {
        for (const card of await saved()) {
          if ("locked" in card) locked.add(card.id);
          else cards.set(card.id, card);
        }
      } catch { send("storage"); }
      list();
      send("ready");
      return;
    }
    if (data.epoch < epoch) return;
    if (data.epoch !== epoch) { close(); epoch = data.epoch; }
    switch (data.type) {
      case "name": {
        const card = cards.get(data.id);
        const name = String(data.name).trim().slice(0, 64);
        if (!card || !name || (data.initial && card.name)) return;
        const renamed = { ...card, name };
        try { await save(renamed); }
        catch { send("renameFailed"); return; }
        if (cards.get(card.id) === card) cards.set(card.id, renamed);
        list();
        break;
      }
      case "inspect": {
        pending = undefined;
        const target = JSON.parse(wasm.parse_invitation(data.offer));
        pending = data.offer;
        send("origin", target.origin);
        break;
      }
      case "pair": {
        if (!pending || cards.size + locked.size >= 128) throw Error();
        const offer = pending;
        pending = undefined;
        const target = wasm.parse_invitation(offer);
        const parsed = JSON.parse(target);
        for (const c of cards.values()) {
          const existing = JSON.parse(c.target);
          if (existing.hostKey === parsed.hostKey && existing.origin === parsed.origin)
            return fail("Already saved. Open the existing computer.");
        }
        const card = { id: crypto.randomUUID(), target, remember: data.remember, key: wasm.generate_key() };
        await save(card);
        cards.set(card.id, card);
        list();
        if (epoch === data.epoch) open(card, offer);
        break;
      }
      case "open": open(cards.get(data.id)!); break;
      case "forget": {
        if (cards.get(data.id)?.remember !== false) await forget(data.id);
        cards.get(data.id)?.key.fill(0);
        cards.delete(data.id);
        locked.delete(data.id);
        list();
        break;
      }
      case "close": pending = undefined; close(); list(); break;
      case "rpc": {
        if (!connection || !channel || !active || connection.readyState !== WebSocket.OPEN) throw Error();
        if (channel.enqueue(data.request) && !writing) void write(connection, channel, epoch);
      }
    }
  } catch {
    if (data.epoch === epoch) fail(data.type === "inspect" ? "Invalid or expired invitation" :
      data.type === "init" ? "Relay build unavailable" : "Unavailable. Check storage or use temporary pairing.");
  }
};
