// RelayClient — thin mobile companion (M5, DESIGN.md §5.5, PRD §4).
// No embedded AI webviews, no mobile VPN (FR-MOBILE-06). Screens:
// pairing, group chat with quick-mention chips, worker status sheet.
//
// State model:
// * The Rust SQLite cache (DATABASE.md §6) is the offline source of
//   truth: threads/messages load from it first, so the chat is visible
//   even with no connection — labelled with the last-sync time.
// * The WebSocket bridge client (packages/shared) streams live events
//   and sends `chat.send`; acks flip queued rows to `synced` in the
//   cache. Sends made offline stay `pending_upload` and replay on
//   reconnect — never shown as delivered before the ack.
// * Extracted links open natively via the opener plugin (FR-MOBILE-05).
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Copy, ExternalLink, LogOut, RefreshCw, Send, Users } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { BridgeClient, type ConnectionState } from "../../../packages/shared/src/bridgeClient";
import {
  newClientMsgId,
  type MessageView,
  type ThreadView,
  type WorkerStatusView,
} from "../../../packages/shared/src/protocol";
import {
  applySnapshot,
  cacheStats,
  clearDeviceToken,
  listCachedMessages,
  listCachedThreads,
  listHosts,
  loadDeviceToken,
  markMessageFailed,
  markMessageSynced,
  queuePendingMessage,
  storeDeviceToken,
  upsertHost,
  type CacheStats,
  type CachedMessage,
  type PairedHost,
} from "./lib/api";
import PairingScreen from "./components/PairingScreen";
import { SkeletonBlock, SkeletonRow } from "./components/Skeleton";
import WorkerSheet from "./components/WorkerSheet";

function formatTime(ms: number): string {
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function formatSync(ms: number | null): string {
  if (!ms) return "never synced";
  const d = new Date(ms);
  return `cached from ${d.toLocaleDateString()} ${d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`;
}

export default function App() {
  const [booted, setBooted] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);
  const [host, setHost] = useState<PairedHost | null>(null);
  const [endpoint, setEndpoint] = useState<string | null>(null);
  const [connection, setConnection] = useState<ConnectionState>("disconnected");
  const [threads, setThreads] = useState<ThreadView[]>([]);
  const [messages, setMessages] = useState<CachedMessage[]>([]);
  const [workers, setWorkers] = useState<WorkerStatusView[]>([]);
  const [stats, setStats] = useState<CacheStats | null>(null);
  const [activeThread, setActiveThread] = useState<string>("thread-general");
  const [composer, setComposer] = useState("");
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [copiedUrl, setCopiedUrl] = useState<string | null>(null);
  const clientRef = useRef<BridgeClient | null>(null);
  const composerRef = useRef<HTMLInputElement>(null);
  // The bridge callbacks (snapshot/ack) refresh the *currently* open
  // thread; a ref keeps them correct after a thread switch without
  // re-creating the client (re-creating it would drop the socket).
  const activeThreadRef = useRef(activeThread);
  useEffect(() => {
    activeThreadRef.current = activeThread;
  }, [activeThread]);

  const refreshCache = useCallback(async (hostId: string, threadId: string) => {
    const [t, m, s] = await Promise.all([
      listCachedThreads(hostId),
      listCachedMessages(threadId),
      cacheStats(hostId),
    ]);
    setThreads(t as ThreadView[]);
    setMessages(m);
    setStats(s);
  }, []);

  const connectToHost = useCallback(
    (pairedHost: PairedHost, ep: string, token: string) => {
      const client = new BridgeClient({
        onState: (s) => setConnection(s),
        onSnapshot: (snap) => {
          // Hydrate the cache from the snapshot, then re-read it.
          applySnapshot(
            pairedHost.host_id,
            JSON.stringify({
              type: "sync.snapshot",
              threads: snap.threads,
              messages: snap.messages,
              workers: snap.workers,
              tunnels: snap.tunnels,
            }),
          )
            .then(() => refreshCache(pairedHost.host_id, activeThreadRef.current))
            .catch(() => undefined);
          setWorkers(snap.workers);
        },
        onChatMessage: (msg) => {
          // A completed reply arrives as a bridge event: fold it into
          // the cached timeline via a snapshot-shaped upsert.
          applySnapshot(
            pairedHost.host_id,
            JSON.stringify({
              type: "sync.snapshot",
              threads: [],
              messages: [
                {
                  id: msg.messageId,
                  thread_id: msg.threadId,
                  direction: "inbound_ai",
                  sender_alias: msg.senderAlias,
                  target_directive: null,
                  content_text: msg.text,
                  extracted_urls: msg.extractedUrls,
                  images: msg.images ?? [],
                  status: "completed",
                  error_reason: null,
                  created_at: msg.createdAt,
                  completed_at: msg.createdAt,
                } satisfies MessageView,
              ],
              workers: [],
              tunnels: [],
            }),
          )
            .then(() => refreshCache(pairedHost.host_id, activeThreadRef.current))
            .catch(() => undefined);
        },
        onWorkerStatus: (status) => {
          setWorkers((prev) => {
            const next = prev.filter((w) => w.alias !== status.alias);
            next.push({
              alias: status.alias,
              status: status.status,
              queueLength: status.queueLength,
            });
            return next.sort((a, b) => a.alias.localeCompare(b.alias));
          });
        },
        onAck: (ack) => {
          if (ack.serverMsgId) {
            markMessageSynced({ clientMsgId: ack.clientMsgId, serverMsgId: ack.serverMsgId })
              .then(() => refreshCache(pairedHost.host_id, activeThreadRef.current))
              .catch(() => undefined);
          } else if (ack.status.startsWith("failed")) {
            markMessageFailed(ack.clientMsgId)
              .then(() => refreshCache(pairedHost.host_id, activeThreadRef.current))
              .catch(() => undefined);
          }
        },
      });
      clientRef.current = client;
      client.connect(ep, token);
    },
    [refreshCache],
  );

  // Boot: load the cached host (if any) and reconnect with its token.
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const hosts = await listHosts();
        const paired = hosts.find((h) => h.is_active) ?? hosts[0] ?? null;
        if (!paired) {
          setBooted(true);
          return;
        }
        setHost(paired);
        const ep = paired.lan_endpoint ?? paired.tailscale_endpoint;
        await refreshCache(paired.host_id, "thread-general");
        if (cancelled) return;
        setBooted(true);
        if (!ep) return;
        const token = await loadDeviceToken(paired.host_id);
        if (cancelled) return;
        if (token) {
          setEndpoint(ep);
          connectToHost(paired, ep, token);
        }
      } catch (e: unknown) {
        if (!cancelled) {
          setBootError(e instanceof Error ? e.message : String(e));
          setBooted(true);
        }
      }
    })();
    return () => {
      cancelled = true;
      clientRef.current?.disconnect();
    };
  }, [connectToHost, refreshCache]);

  async function onPaired(result: {
    hostId: string;
    hostName: string;
    endpoint: string;
    deviceToken: string;
    lanEndpoint: string | null;
  }) {
    await upsertHost({
      hostId: result.hostId,
      hostName: result.hostName,
      lanEndpoint: result.lanEndpoint,
      tailscaleEndpoint: null,
    });
    await storeDeviceToken(result.hostId, result.deviceToken);
    const paired: PairedHost = {
      host_id: result.hostId,
      host_name: result.hostName,
      lan_endpoint: result.lanEndpoint,
      tailscale_endpoint: null,
      is_active: true,
      last_connected_at: null,
    };
    setHost(paired);
    setEndpoint(result.endpoint);
    connectToHost(paired, result.endpoint, result.deviceToken);
  }

  async function unpair() {
    if (!host) return;
    clientRef.current?.disconnect();
    clientRef.current = null;
    await clearDeviceToken(host.host_id).catch(() => undefined);
    setHost(null);
    setEndpoint(null);
    setThreads([]);
    setMessages([]);
    setWorkers([]);
    setStats(null);
    setConnection("disconnected");
  }

  async function send() {
    const text = composer.trim();
    if (!text || sending || !host) return;
    setSending(true);
    setSendError(null);
    const clientMsgId = newClientMsgId();
    try {
      await queuePendingMessage({
        threadId: activeThread,
        clientMsgId,
        rawText: text,
      });
      setComposer("");
      await refreshCache(host.host_id, activeThread);
      const client = clientRef.current;
      if (!client || connection !== "connected") {
        setSendError("Offline — the message is queued and will send when the bridge reconnects.");
        return;
      }
      const ack = await client.sendChat(clientMsgId, activeThread, text);
      if (!ack.serverMsgId) {
        setSendError(`Send failed: ${ack.status.replace(/^failed: /, "")}`);
      }
    } catch (e: unknown) {
      setSendError(e instanceof Error ? e.message : String(e));
    } finally {
      setSending(false);
    }
  }

  async function copyUrl(url: string) {
    try {
      await navigator.clipboard.writeText(url);
      setCopiedUrl(url);
      setTimeout(() => setCopiedUrl((c) => (c === url ? null : c)), 2000);
    } catch {
      setCopiedUrl(null);
    }
  }

  const mentionMatch = composer.match(/@([A-Za-z0-9_]*)$/);
  const mentionCandidates = useMemo(() => {
    if (!mentionMatch) return [];
    const partial = mentionMatch[1].toLowerCase();
    const names = ["auto", "all", ...workers.map((w) => w.alias)];
    return names.filter((n) => n.toLowerCase().startsWith(partial));
  }, [mentionMatch, workers]);

  function insertMention(name: string) {
    setComposer((c) => c.replace(/@([A-Za-z0-9_]*)$/, `@${name} `));
    composerRef.current?.focus();
  }

  function insertChip(name: string) {
    setComposer((c) => (c.trim() === "" ? `@${name} ` : c.replace(/^@\S+\s*/, `@${name} `)));
    composerRef.current?.focus();
  }

  const readyCount = workers.filter((w) => w.status === "idle").length;
  const activeThreadTitle =
    threads.find((t) => t.id === activeThread)?.title ?? "Relay Chat";
  const offline = connection !== "connected";

  if (!booted) {
    return (
      <div className="flex h-full flex-col gap-3 bg-canvas p-4 text-text-primary">
        <SkeletonRow width="50%" />
        <SkeletonBlock height={120} />
        <SkeletonBlock height={72} />
      </div>
    );
  }

  if (bootError) {
    return (
      <div className="flex h-full items-center justify-center bg-canvas p-6 text-text-primary">
        <div className="rounded-lg border border-status-rose/40 bg-surface p-4">
          <p className="font-medium text-status-rose">Could not load the local cache</p>
          <p className="mt-1 font-mono text-[12.5px] text-text-secondary">{bootError}</p>
        </div>
      </div>
    );
  }

  if (!host) {
    return (
      <div className="flex h-full flex-col bg-canvas text-text-primary">
        <header className="border-b border-border-subtle bg-surface px-4 py-3">
          <h1 className="text-[18px] font-semibold">RelayClient</h1>
          <p className="text-[13px] text-text-secondary">Thin companion for RelayDesk</p>
        </header>
        <PairingScreen onPaired={onPaired} />
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col bg-canvas text-text-primary">
      <header className="border-b border-border-subtle bg-surface px-4 py-3">
        <div className="flex items-center justify-between gap-2">
          <div className="min-w-0">
            <h1 className="truncate text-[16px] font-semibold">{activeThreadTitle}</h1>
            <p className="text-[12px] text-text-secondary">
              {host.host_name}
              {endpoint ? ` · ${endpoint}` : ""} · {readyCount} Ready
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              aria-label="Worker status"
              title="Worker status"
              onClick={() => setSheetOpen(true)}
              className="flex items-center gap-1 rounded-lg border border-border-subtle px-2 py-1.5 text-[12px] text-text-secondary hover:bg-elevated"
            >
              <Users size={14} strokeWidth={1.5} />
              {workers.length} workers
            </button>
            <button
              type="button"
              aria-label="Unpair this device"
              title="Unpair"
              onClick={() => void unpair()}
              className="rounded-lg border border-border-subtle p-1.5 text-text-secondary hover:bg-elevated"
            >
              <LogOut size={15} strokeWidth={1.5} />
            </button>
          </div>
        </div>
        {offline && (
          <p className="mt-2 rounded-lg bg-status-amber/10 px-3 py-2 text-[13px] text-status-amber">
            {connection === "connecting" || connection === "reconnecting"
              ? "Connecting to RelayDesk…"
              : "Offline — showing cached data"}{" "}
            ({formatSync(stats?.last_sync_at_ms ?? null)}).
            {stats && stats.pending_uploads > 0
              ? ` ${stats.pending_uploads} message${stats.pending_uploads > 1 ? "s" : ""} queued to send.`
              : ""}
          </p>
        )}
      </header>

      {threads.length > 1 && (
        <div className="flex gap-2 overflow-x-auto border-b border-border-subtle bg-surface px-3 py-2">
          {threads.map((t) => (
            <button
              key={t.id}
              type="button"
              onClick={() => {
                setActiveThread(t.id);
                refreshCache(host.host_id, t.id).catch(() => undefined);
              }}
              className={`shrink-0 rounded-full border px-3 py-1 text-[13px] ${
                t.id === activeThread
                  ? "border-accent bg-accent/10 text-accent"
                  : "border-border-subtle text-text-secondary"
              }`}
            >
              {t.title}
            </button>
          ))}
        </div>
      )}

      <div className="flex-1 overflow-y-auto px-4 py-4">
        {messages.length === 0 ? (
          <div className="rounded-lg border border-border-subtle bg-surface p-4">
            <p className="font-medium">No messages yet</p>
            <p className="mt-1 text-[13px] text-text-secondary">
              {offline
                ? "Nothing is cached for this thread yet — connect to RelayDesk to sync."
                : "Send a prompt below, starting with @alias, @auto, or @all."}
            </p>
          </div>
        ) : (
          <div className="space-y-3">
            {messages.map((m) => (
              <div
                key={m.id}
                className={`max-w-[92%] rounded-lg border border-border-subtle bg-surface p-3 ${
                  m.direction === "outbound_user" ? "ml-auto bg-elevated" : ""
                }`}
              >
                <div className="flex items-center justify-between gap-3">
                  <span className="font-mono text-[12.5px] font-medium">
                    {m.direction === "outbound_user" ? "You" : `@${m.sender_alias}`}
                  </span>
                  <span className="text-[12px] text-text-secondary">
                    {formatTime(m.created_at)}
                    {m.sync_status === "pending_upload" ? " · queued" : ""}
                    {m.sync_status === "failed" ? " · failed to send" : ""}
                  </span>
                </div>
                <p className="mt-1 whitespace-pre-wrap text-[14px]">{m.content_text}</p>
                {(m.images ?? []).length > 0 && (
                  <div className="mt-2 space-y-2">
                    {(m.images ?? []).map((src) => (
                      <img
                        key={src.slice(0, 64)}
                        src={src}
                        alt="Image from AI reply"
                        className="max-h-80 w-auto max-w-full rounded-lg border border-border-subtle"
                        loading="lazy"
                      />
                    ))}
                  </div>
                )}
                {m.extracted_urls.length > 0 && (
                  <div className="mt-2 space-y-2">
                    {m.extracted_urls.map((u) => (
                      <div
                        key={u.url}
                        className="flex items-center gap-2 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5"
                      >
                        <span className="min-w-0 flex-1 truncate font-mono text-[12.5px]">
                          {u.domain} — {u.url}
                        </span>
                        <button
                          type="button"
                          aria-label={`Copy ${u.url}`}
                          onClick={() => copyUrl(u.url)}
                          className="rounded p-1 text-text-secondary hover:bg-surface"
                        >
                          {copiedUrl === u.url ? (
                            <Check size={14} strokeWidth={1.5} />
                          ) : (
                            <Copy size={14} strokeWidth={1.5} />
                          )}
                        </button>
                        <button
                          type="button"
                          aria-label={`Open ${u.url}`}
                          onClick={() => openUrl(u.url).catch(() => undefined)}
                          className="rounded p-1 text-text-secondary hover:bg-surface"
                        >
                          <ExternalLink size={14} strokeWidth={1.5} />
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="border-t border-border-subtle bg-surface px-4 py-3">
        <div className="mb-2 flex gap-1.5 overflow-x-auto">
          {["auto", "all", ...workers.map((w) => w.alias)].map((name) => (
            <button
              key={name}
              type="button"
              onClick={() => insertChip(name)}
              className="shrink-0 rounded-full border border-border-subtle bg-elevated px-2.5 py-0.5 font-mono text-[12.5px] text-text-secondary hover:text-text-primary"
            >
              @{name}
            </button>
          ))}
        </div>
        <div className="relative">
          {mentionCandidates.length > 0 && (
            <div className="absolute bottom-full left-0 z-10 mb-1 w-64 overflow-hidden rounded-lg border border-border-subtle bg-surface shadow-lg">
              {mentionCandidates.map((name) => (
                <button
                  key={name}
                  type="button"
                  onMouseDown={(e) => {
                    e.preventDefault();
                    insertMention(name);
                  }}
                  className="block w-full px-3 py-2 text-left font-mono text-[12.5px] hover:bg-elevated"
                >
                  @{name}
                </button>
              ))}
            </div>
          )}
          <div className="flex items-center gap-2 rounded-lg border border-border-subtle bg-elevated px-3 py-2">
            <input
              ref={composerRef}
              type="text"
              value={composer}
              onChange={(e) => {
                setComposer(e.target.value);
                setSendError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  send();
                }
              }}
              placeholder="@alias, @auto, or @all, then your prompt"
              aria-label="Message composer"
              disabled={sending}
              className="min-w-0 flex-1 bg-transparent text-[14px] outline-none placeholder:text-text-secondary"
            />
            <button
              type="button"
              onClick={send}
              disabled={sending || composer.trim() === ""}
              aria-label="Send"
              className="flex h-9 w-9 items-center justify-center rounded-lg bg-accent text-white disabled:opacity-50"
            >
              <Send size={16} strokeWidth={1.5} />
            </button>
          </div>
        </div>
        {sendError && (
          <p className="mt-2 text-[13px] text-status-rose">{sendError}</p>
        )}
        <button
          type="button"
          onClick={() => void refreshCache(host.host_id, activeThread)}
          className="mt-2 flex items-center gap-1.5 text-[12px] text-text-secondary"
        >
          <RefreshCw size={12} strokeWidth={1.5} />
          Refresh cached view
        </button>
      </div>

      {sheetOpen && <WorkerSheet workers={workers} onClose={() => setSheetOpen(false)} />}
    </div>
  );
}
