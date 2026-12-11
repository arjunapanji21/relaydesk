// Reconnecting WebSocket bridge client for RelayClient (M5,
// DESIGN.md §4.3–§4.4, PRD FR-MOBILE-02–04).
//
// Behaviour, by design:
// * Probes the QR payload's endpoints in order with `GET /api/health`
//   and connects to the first one that answers — LAN first when the
//   desktop is in LAN mode, loopback for a test client on the same
//   machine (DESIGN.md §4.1: "selects the lowest-latency reachable host").
// * On connect the bridge sends `sync.snapshot`; the client hydrates
//   its cache from it and re-sends any `pending_upload` messages.
// * `chat.send` waits for the matching `chat.ack` (by `clientMsgId`)
//   with a 30 s timeout — the same bound the server uses (bridge.rs).
// * Reconnects with exponential backoff (1s → 2s → 4s → 8s → 30s cap)
//   on drop, e.g. when the phone locks and the OS suspends the socket
//   (FR-MOBILE-04: delegation is background-resilient because the
//   desktop keeps the task; the client re-syncs on reconnect).
// * Sends made while offline are queued in `localStorage` and replayed
//   on reconnect — they are never silently dropped, and never shown as
//   delivered before the ack arrives.
//
// The WebSocket constructor is injectable (`wsFactory`) so the ack
// matching, snapshot handling, and queue replay are unit-testable
// without a live bridge (see the node smoke test in the M5 notes).

import {
  normaliseEndpoint,
  parseQrPayload,
  type BridgeWireMessage,
  type MessageView,
  type QrPayload,
  type ThreadView,
  type TunnelSummary,
  type WorkerStatusView,
} from "./protocol";

export type ConnectionState =
  | "disconnected"
  | "connecting"
  | "connected"
  | "reconnecting";

export interface BridgeClientEvents {
  onState?: (state: ConnectionState) => void;
  onSnapshot?: (snapshot: {
    threads: ThreadView[];
    messages: MessageView[];
    workers: WorkerStatusView[];
    tunnels: TunnelSummary[];
  }) => void;
  onChatMessage?: (message: BridgeWireMessage & { type: "chat.message" }) => void;
  onWorkerStatus?: (status: BridgeWireMessage & { type: "worker.status" }) => void;
  onAck?: (ack: BridgeWireMessage & { type: "chat.ack" }) => void;
  onError?: (message: string) => void;
}

type WebSocketFactory = (url: string) => WebSocket;

const ACK_TIMEOUT_MS = 30_000;
const BACKOFF_STEPS_MS = [1000, 2000, 4000, 8000, 15000, 30000];
const PENDING_KEY = "relayclient.pending_sends.v1";

export interface PendingSend {
  clientMsgId: string;
  threadId: string;
  rawText: string;
  queuedAtMs: number;
}

export class BridgeClient {
  private ws: WebSocket | null = null;
  private endpoints: string[] = [];
  private token: string | null = null;
  private state: ConnectionState = "disconnected";
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private backoffIndex = 0;
  private shouldReconnect = false;
  private ackWaiters = new Map<
    string,
    { resolve: (ack: BridgeWireMessage & { type: "chat.ack" }) => void; timer: ReturnType<typeof setTimeout> }
  >();
  private pending: PendingSend[] = [];
  private readonly events: BridgeClientEvents;
  private readonly wsFactory: WebSocketFactory;
  private readonly storage: Pick<Storage, "getItem" | "setItem" | "removeItem"> | null;

  constructor(
    events: BridgeClientEvents = {},
    wsFactory: WebSocketFactory = (url) => new WebSocket(url),
    storage: Pick<Storage, "getItem" | "setItem" | "removeItem"> | null =
      typeof localStorage !== "undefined" ? localStorage : null,
  ) {
    this.events = events;
    this.wsFactory = wsFactory;
    this.storage = storage;
    this.pending = this.loadPending();
  }

  get connectionState(): ConnectionState {
    return this.state;
  }

  get pendingSends(): PendingSend[] {
    return [...this.pending];
  }

  private setState(state: ConnectionState) {
    this.state = state;
    this.events.onState?.(state);
  }

  private loadPending(): PendingSend[] {
    if (!this.storage) return [];
    try {
      const raw = this.storage.getItem(PENDING_KEY);
      if (!raw) return [];
      const parsed: unknown = JSON.parse(raw);
      if (!Array.isArray(parsed)) return [];
      return parsed.filter(
        (p): p is PendingSend =>
          typeof p === "object" &&
          p !== null &&
          typeof (p as PendingSend).clientMsgId === "string" &&
          typeof (p as PendingSend).threadId === "string" &&
          typeof (p as PendingSend).rawText === "string",
      );
    } catch {
      return [];
    }
  }

  private savePending() {
    if (!this.storage) return;
    try {
      this.storage.setItem(PENDING_KEY, JSON.stringify(this.pending));
    } catch {
      // Storage full or unavailable — the in-memory queue still works
      // for this session; the loss is bounded to a restart.
    }
  }

  /// Probe endpoints in order and return the first that answers
  /// `/api/health` with `{ ok: true }`. Uses `fetch`, injectable for
  /// tests. Returns `null` when no endpoint answers.
  async probeEndpoints(
    endpoints: string[],
    fetchFn: typeof fetch = fetch,
  ): Promise<string | null> {
    for (const endpoint of endpoints) {
      try {
        const res = await fetchFn(`${normaliseEndpoint(endpoint)}/api/health`, {
          method: "GET",
        });
        if (!res.ok) continue;
        const body: unknown = await res.json();
        if (
          typeof body === "object" &&
          body !== null &&
          (body as { ok?: unknown }).ok === true
        ) {
          return normaliseEndpoint(endpoint);
        }
      } catch {
        continue;
      }
    }
    return null;
  }

  /// Pair with a scanned/pasted QR payload: probe its endpoints,
  /// exchange the single-use code for a device token
  /// (`POST /api/pair/exchange`), and remember the reachable endpoint.
  /// Returns `{ hostId, endpoint }` — the caller stores the token
  /// securely (OS Keychain / Keystore on device builds).
  async pair(
    qrJson: string,
    deviceName: string,
    platform: "ios" | "android",
    fetchFn: typeof fetch = fetch,
  ): Promise<{ hostId: string; deviceToken: string; endpoint: string }> {
    const payload: QrPayload = parseQrPayload(qrJson);
    const endpoint = await this.probeEndpoints(payload.endpoints, fetchFn);
    if (!endpoint) {
      throw new Error(
        "No RelayDesk endpoint answered — check the phone is on the same Wi-Fi and the desktop bridge is listening.",
      );
    }
    const res = await fetchFn(`${endpoint}/api/pair/exchange`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        pairingCode: payload.pairingCode,
        deviceName,
        platform,
      }),
    });
    if (!res.ok) {
      throw new Error(
        "Pairing failed — the code may be expired or already used. Generate a new code on the desktop.",
      );
    }
    const body: unknown = await res.json();
    if (
      typeof body !== "object" ||
      body === null ||
      typeof (body as { deviceToken?: unknown }).deviceToken !== "string" ||
      typeof (body as { hostId?: unknown }).hostId !== "string"
    ) {
      throw new Error("Pairing response was malformed");
    }
    const { deviceToken, hostId } = body as { deviceToken: string; hostId: string };
    this.endpoints = [endpoint];
    this.token = deviceToken;
    return { hostId, deviceToken, endpoint };
  }

  /// Connect (or reconnect) the WebSocket to a known endpoint + token.
  connect(endpoint: string, deviceToken: string) {
    this.endpoints = [normaliseEndpoint(endpoint)];
    this.token = deviceToken;
    this.shouldReconnect = true;
    this.backoffIndex = 0;
    this.openSocket();
  }

  disconnect() {
    this.shouldReconnect = false;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // Already closed.
      }
      this.ws = null;
    }
    this.setState("disconnected");
  }

  private openSocket() {
    const endpoint = this.endpoints[0];
    const token = this.token;
    if (!endpoint || !token) {
      this.setState("disconnected");
      return;
    }
    this.setState(this.backoffIndex === 0 ? "connecting" : "reconnecting");
    const ws = this.wsFactory(
      `${endpoint.replace(/^http/, "ws")}/ws?token=${encodeURIComponent(token)}`,
    );
    this.ws = ws;
    ws.onopen = () => {
      this.backoffIndex = 0;
      this.setState("connected");
      this.replayPending();
    };
    ws.onmessage = (event) => {
      let msg: BridgeWireMessage;
      try {
        msg = JSON.parse(String(event.data)) as BridgeWireMessage;
      } catch {
        return;
      }
      this.handleMessage(msg);
    };
    ws.onclose = () => {
      this.ws = null;
      if (!this.shouldReconnect) {
        this.setState("disconnected");
        return;
      }
      this.setState("reconnecting");
      const delay = BACKOFF_STEPS_MS[Math.min(this.backoffIndex, BACKOFF_STEPS_MS.length - 1)];
      this.backoffIndex += 1;
      this.reconnectTimer = setTimeout(() => this.openSocket(), delay);
    };
    ws.onerror = () => {
      // The close handler drives the reconnect; report once.
      this.events.onError?.("WebSocket error — reconnecting");
    };
  }

  private handleMessage(msg: BridgeWireMessage) {
    switch (msg.type) {
      case "sync.snapshot":
        this.events.onSnapshot?.({
          threads: msg.threads,
          messages: msg.messages,
          workers: msg.workers,
          tunnels: msg.tunnels,
        });
        break;
      case "chat.ack": {
        const waiter = this.ackWaiters.get(msg.clientMsgId);
        if (waiter) {
          clearTimeout(waiter.timer);
          this.ackWaiters.delete(msg.clientMsgId);
          waiter.resolve(msg);
        }
        // Remove the acked send from the pending queue.
        this.pending = this.pending.filter((p) => p.clientMsgId !== msg.clientMsgId);
        this.savePending();
        this.events.onAck?.(msg);
        break;
      }
      case "chat.message":
        this.events.onChatMessage?.(msg);
        break;
      case "worker.status":
        this.events.onWorkerStatus?.(msg);
        break;
      default:
        break;
    }
  }

  /// Send a `chat.send`. While connected it goes out immediately and
  /// the promise resolves with the server's `chat.ack`; while offline
  /// it is queued (persisted) and the promise resolves with a
  /// `queued` ack once the socket reconnects and the server acks it.
  /// The caller must never treat a queued send as delivered.
  sendChat(
    clientMsgId: string,
    threadId: string,
    rawText: string,
  ): Promise<BridgeWireMessage & { type: "chat.ack" }> {
    const send: PendingSend = {
      clientMsgId,
      threadId,
      rawText,
      queuedAtMs: Date.now(),
    };
    if (!this.pending.some((p) => p.clientMsgId === clientMsgId)) {
      this.pending.push(send);
      this.savePending();
    }
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        this.ackWaiters.delete(clientMsgId);
        resolve({
          type: "chat.ack",
          clientMsgId,
          serverMsgId: null,
          status: "failed: dispatch timeout",
        });
      }, ACK_TIMEOUT_MS);
      this.ackWaiters.set(clientMsgId, { resolve, timer });
      this.trySend(send);
    });
  }

  private trySend(send: PendingSend) {
    if (!this.ws || this.ws.readyState !== 1) return; // offline: stays queued
    const msg: BridgeWireMessage = {
      type: "chat.send",
      clientMsgId: send.clientMsgId,
      threadId: send.threadId,
      rawText: send.rawText,
    };
    try {
      this.ws.send(JSON.stringify(msg));
    } catch {
      // Stays queued; the reconnect replay will retry it.
    }
  }

  private replayPending() {
    for (const send of this.pending) {
      // Re-arm the ack timeout for sends that were queued while
      // offline: the original promise is still waiting (or timed out
      // already, in which case the waiter is gone and the send is
      // re-sent best-effort so the server still gets it).
      if (!this.ackWaiters.has(send.clientMsgId)) {
        const timer = setTimeout(() => {
          this.ackWaiters.delete(send.clientMsgId);
        }, ACK_TIMEOUT_MS);
        this.ackWaiters.set(send.clientMsgId, {
          resolve: () => undefined,
          timer,
        });
      }
      this.trySend(send);
    }
  }
}
