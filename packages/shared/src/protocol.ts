// Shared TypeScript protocol contracts for RelayDesk ↔ RelayClient
// (M5, DESIGN.md §4.1–§4.3). Used by the RelayClient app; the wire
// shapes mirror relay-core `bridge.rs` exactly, so a client written
// against this file speaks the same protocol as the desktop bridge.
//
// Wire shapes (DESIGN.md §4.3):
// * sync.snapshot { threads, messages, workers, tunnels }
// * chat.send { clientMsgId, threadId, rawText }
// * chat.ack { clientMsgId, serverMsgId, status }
// * chat.message { messageId, threadId, senderAlias, text,
//   extractedUrls, createdAt }
// * worker.status { alias, status, queueLength }

export interface QrPayload {
  v: number;
  hostName: string;
  endpoints: string[];
  pairingCode: string;
}

export interface ThreadView {
  id: string;
  title: string;
  is_pinned: boolean;
  created_at: number;
  updated_at: number;
}

export interface ExtractedUrl {
  url: string;
  domain: string;
}

export interface MessageView {
  id: string;
  thread_id: string;
  direction: string;
  sender_alias: string;
  target_directive: string | null;
  content_text: string;
  extracted_urls: ExtractedUrl[];
  images?: string[];
  status: string;
  error_reason: string | null;
  created_at: number;
  completed_at: number | null;
}

export interface WorkerStatusView {
  alias: string;
  status: string;
  queueLength: number;
}

export interface TunnelSummary {
  id: string;
  name: string;
  status: string;
}

export type BridgeWireMessage =
  | {
      type: "sync.snapshot";
      threads: ThreadView[];
      messages: MessageView[];
      workers: WorkerStatusView[];
      tunnels: TunnelSummary[];
    }
  | {
      type: "chat.send";
      clientMsgId: string;
      threadId: string;
      rawText: string;
    }
  | {
      type: "chat.ack";
      clientMsgId: string;
      serverMsgId: string | null;
      status: string;
    }
  | {
      type: "chat.message";
      messageId: string;
      threadId: string;
      senderAlias: string;
      text: string;
      extractedUrls: ExtractedUrl[];
      images?: string[];
      createdAt: number;
    }
  | {
      type: "worker.status";
      alias: string;
      status: string;
      queueLength: number;
    };

/// Parse and validate a scanned or pasted QR payload (DESIGN.md §4.1).
/// Mirrors relay-core `lan::parse_qr_payload` — the same rules on both
/// sides, so a payload the desktop produces always parses here.
export function parseQrPayload(json: string): QrPayload {
  let parsed: unknown;
  try {
    parsed = JSON.parse(json);
  } catch {
    throw new Error("QR payload is not valid JSON");
  }
  if (typeof parsed !== "object" || parsed === null) {
    throw new Error("QR payload must be a JSON object");
  }
  const p = parsed as Record<string, unknown>;
  if (p.v !== 1) throw new Error(`Unsupported QR payload version: ${String(p.v)}`);
  if (typeof p.hostName !== "string" || p.hostName.trim() === "") {
    throw new Error("QR payload has no host name");
  }
  if (
    !Array.isArray(p.endpoints) ||
    p.endpoints.length === 0 ||
    !p.endpoints.every(
      (e) =>
        typeof e === "string" && (e.startsWith("http://") || e.startsWith("https://")),
    )
  ) {
    throw new Error("QR payload has no valid endpoints");
  }
  if (
    typeof p.pairingCode !== "string" ||
    p.pairingCode.length !== 32 ||
    !/^[A-Za-z0-9]{32}$/.test(p.pairingCode)
  ) {
    throw new Error("QR pairing code must be 32 alphanumeric characters");
  }
  return p as unknown as QrPayload;
}

/// A fresh client message id (idempotency key for `chat.send`,
/// DESIGN.md §4.3). Random 16 hex chars — unique enough for a
/// per-device outbox; the server still enforces its own limits.
export function newClientMsgId(): string {
  const bytes = new Uint8Array(8);
  crypto.getRandomValues(bytes);
  return `c-${Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")}`;
}

/// Normalise a host endpoint: strip a trailing slash so
/// `${endpoint}/api/health` is always well-formed.
export function normaliseEndpoint(endpoint: string): string {
  return endpoint.replace(/\/+$/, "");
}
