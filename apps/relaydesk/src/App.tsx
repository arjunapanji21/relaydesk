// RelayDesk M2 shell — DESIGN.md §5.4 layout geometry.
// 56px left rail, 260px collapsible sidebar, flex workspace.
// Emoji-free; Lucide icons at 1.5px stroke. Light/dark with system default.
// M2 scope: @mention dispatch with real routing (router + persistent FIFO
// queue), live message timeline with extracted link cards, worker list with
// real status + queue depth, account drawer with native login, account
// onboarding. Dispatch executes only when the target worker's account view
// is open and signed in; otherwise prompts stay queued and the UI says so
// plainly — no demo replies, no demo accounts.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  Copy,
  ExternalLink,
  Globe,
  MessageSquare,
  Moon,
  Network,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Send,
  Settings,
  Smartphone,
  Sun,
} from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  appHealth,
  createAccount,
  dispatch,
  listMessages,
  listQueue,
  listSiteDrivers,
  listThreads,
  listWorkers,
  type Health,
  type Message,
  type QueueItem,
  type SiteDriver,
  type Thread,
  type Worker,
} from "./lib/api";
import AccountDrawer from "./components/AccountDrawer";
import StatusPill from "./components/StatusPill";
import { SkeletonBlock, SkeletonRow } from "./components/Skeleton";

type View = "chat" | "browser" | "tunnel" | "pairing" | "settings";
type ThemeMode = "system" | "light" | "dark";

const RAIL_ITEMS: { id: View; label: string; icon: typeof MessageSquare; milestone: string }[] = [
  { id: "chat", label: "Relay Chat", icon: MessageSquare, milestone: "M1" },
  { id: "browser", label: "Built-in Browser", icon: Globe, milestone: "M4" },
  { id: "tunnel", label: "Tunnel Manager", icon: Network, milestone: "M3" },
  { id: "pairing", label: "Mobile Pairing", icon: Smartphone, milestone: "M4" },
];

function useTheme() {
  const [mode, setMode] = useState<ThemeMode>(() => {
    const saved = localStorage.getItem("relaydesk-theme");
    return saved === "light" || saved === "dark" || saved === "system"
      ? saved
      : "system";
  });

  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const dark = mode === "dark" || (mode === "system" && media.matches);
      document.documentElement.classList.toggle("dark", dark);
    };
    apply();
    media.addEventListener("change", apply);
    localStorage.setItem("relaydesk-theme", mode);
    return () => media.removeEventListener("change", apply);
  }, [mode]);

  const cycle = () =>
    setMode((m) => (m === "system" ? "light" : m === "light" ? "dark" : "system"));

  return { mode, cycle };
}

function formatTime(ms: number): string {
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

export default function App() {
  const { mode, cycle } = useTheme();
  const [view, setView] = useState<View>("chat");
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [health, setHealth] = useState<Health | null>(null);
  const [threads, setThreads] = useState<Thread[]>([]);
  const [workers, setWorkers] = useState<Worker[]>([]);
  const [drivers, setDrivers] = useState<SiteDriver[]>([]);
  const [messages, setMessages] = useState<Message[]>([]);
  const [queue, setQueue] = useState<QueueItem[]>([]);
  const [activeThread, setActiveThread] = useState<string>("thread-general");
  const [drawerWorkerId, setDrawerWorkerId] = useState<string | null>(null);
  const [composer, setComposer] = useState("");
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [sendInfo, setSendInfo] = useState<string | null>(null);
  const [copiedUrl, setCopiedUrl] = useState<string | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [addAlias, setAddAlias] = useState("");
  const [addName, setAddName] = useState("");
  const [addDriver, setAddDriver] = useState("claude");
  const [addError, setAddError] = useState<string | null>(null);
  const composerRef = useRef<HTMLInputElement>(null);

  const refresh = useCallback(async () => {
    const [w, m, q] = await Promise.all([
      listWorkers(),
      listMessages(activeThread),
      listQueue(),
    ]);
    setWorkers(w);
    setMessages(m);
    setQueue(q);
  }, [activeThread]);

  useEffect(() => {
    let cancelled = false;
    Promise.all([appHealth(), listThreads(), listWorkers(), listMessages(activeThread), listQueue(), listSiteDrivers()])
      .then(([h, t, w, m, q, d]) => {
        if (cancelled) return;
        setHealth(h);
        setThreads(t);
        setWorkers(w);
        setMessages(m);
        setQueue(q);
        setDrivers(d);
        setLoading(false);
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : String(e));
        setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeThread]);

  // Live refresh: workers, messages and queue change while prompts run.
  useEffect(() => {
    if (loading) return;
    const timer = setInterval(() => {
      refresh().catch(() => undefined);
    }, 3000);
    return () => clearInterval(timer);
  }, [loading, refresh]);

  const activeThreadTitle = useMemo(
    () => threads.find((t) => t.id === activeThread)?.title ?? "Relay Chat",
    [threads, activeThread],
  );
  const readyCount = workers.filter((w) => w.status === "idle").length;
  const openQueue = queue.filter((q) => q.status === "pending" || q.status === "running").length;
  const drawerWorker = workers.find((w) => w.id === drawerWorkerId) ?? null;

  // @mention autocomplete: the last "@partial" at the end of the composer.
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

  async function send() {
    const text = composer.trim();
    if (!text || sending) return;
    setSending(true);
    setSendError(null);
    setSendInfo(null);
    try {
      const result = await dispatch(activeThread, text);
      setComposer("");
      if (result.targets.every((t) => t.execution === "awaiting_webview")) {
        setSendInfo(
          "Queued — open the account view and sign in so the worker can run it.",
        );
      } else if (result.targets.some((t) => t.execution === "injected")) {
        setSendInfo(`Sent to ${result.targets.map((t) => `@${t.alias}`).join(", ")}.`);
      } else {
        setSendInfo("Queued — waiting for the worker to finish its current prompt.");
      }
      await refresh();
    } catch (e: unknown) {
      setSendError(e instanceof Error ? e.message : String(e));
    } finally {
      setSending(false);
    }
  }

  async function addAccount() {
    setAddError(null);
    try {
      await createAccount({
        alias: addAlias,
        displayName: addName,
        driverId: addDriver,
        networkMode: "direct",
      });
      setAddAlias("");
      setAddName("");
      setAddOpen(false);
      await refresh();
    } catch (e: unknown) {
      setAddError(e instanceof Error ? e.message : String(e));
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

  const queueDepthByWorker = useMemo(() => {
    const map = new Map<string, number>();
    for (const q of queue) {
      if (q.status === "pending" || q.status === "running") {
        map.set(q.account_id, (map.get(q.account_id) ?? 0) + 1);
      }
    }
    return map;
  }, [queue]);

  return (
    <div className="flex h-full w-full bg-canvas text-text-primary">
      {/* Left navigation rail — 56px fixed (DESIGN.md §5.4). */}
      <nav
        className="flex w-14 shrink-0 flex-col items-center justify-between border-r border-border-subtle bg-surface py-3"
        aria-label="Primary"
      >
        <div className="flex flex-col items-center gap-1">
          {RAIL_ITEMS.map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              type="button"
              title={label}
              aria-label={label}
              aria-current={view === id ? "page" : undefined}
              onClick={() => setView(id)}
              className={`flex h-10 w-10 items-center justify-center rounded-lg transition-colors ${
                view === id
                  ? "bg-elevated text-accent"
                  : "text-text-secondary hover:bg-elevated hover:text-text-primary"
              }`}
            >
              <Icon size={20} strokeWidth={1.5} />
            </button>
          ))}
        </div>
        <div className="flex flex-col items-center gap-1">
          <button
            type="button"
            title={`Theme: ${mode} (click to change)`}
            aria-label={`Theme: ${mode}`}
            onClick={cycle}
            className="flex h-10 w-10 items-center justify-center rounded-lg text-text-secondary hover:bg-elevated hover:text-text-primary"
          >
            {mode === "dark" ? (
              <Moon size={20} strokeWidth={1.5} />
            ) : (
              <Sun size={20} strokeWidth={1.5} />
            )}
          </button>
          <button
            type="button"
            title="Settings"
            aria-label="Settings"
            onClick={() => setView("settings")}
            className={`flex h-10 w-10 items-center justify-center rounded-lg transition-colors ${
              view === "settings"
                ? "bg-elevated text-accent"
                : "text-text-secondary hover:bg-elevated hover:text-text-primary"
            }`}
          >
            <Settings size={20} strokeWidth={1.5} />
          </button>
        </div>
      </nav>

      {/* Secondary sidebar — 260px, collapsible (DESIGN.md §5.4). */}
      {sidebarOpen && (
        <aside className="flex w-[260px] shrink-0 flex-col border-r border-border-subtle bg-surface">
          <div className="flex items-center justify-between border-b border-border-subtle px-3 py-2.5">
            <h2 className="text-[13px] font-semibold">Threads</h2>
            <button
              type="button"
              aria-label="Collapse sidebar"
              onClick={() => setSidebarOpen(false)}
              className="rounded p-1 text-text-secondary hover:bg-elevated"
            >
              <PanelLeftClose size={16} strokeWidth={1.5} />
            </button>
          </div>

          <div className="flex-1 overflow-y-auto px-2 py-2">
            {loading ? (
              <div className="space-y-2 px-1">
                <SkeletonRow width="80%" />
                <SkeletonRow width="60%" />
                <SkeletonRow width="70%" />
              </div>
            ) : (
              <ul className="space-y-0.5">
                {threads.map((t) => (
                  <li key={t.id}>
                    <button
                      type="button"
                      onClick={() => setActiveThread(t.id)}
                      className={`w-full rounded-lg px-2 py-2 text-left text-[13px] ${
                        t.id === activeThread
                          ? "bg-elevated font-medium text-text-primary"
                          : "text-text-secondary hover:bg-elevated"
                      }`}
                    >
                      {t.title}
                    </button>
                  </li>
                ))}
              </ul>
            )}

            <div className="mt-5 flex items-center justify-between px-2">
              <h2 className="text-[13px] font-semibold">Workers Pool</h2>
              <button
                type="button"
                aria-label="Add account"
                title="Add account"
                onClick={() => setAddOpen((o) => !o)}
                className="rounded p-1 text-text-secondary hover:bg-elevated"
              >
                <Plus size={16} strokeWidth={1.5} />
              </button>
            </div>
            <div className="mt-2 space-y-2 px-1">
              {loading ? (
                <>
                  <SkeletonBlock height={52} />
                  <SkeletonBlock height={52} />
                </>
              ) : workers.length === 0 ? (
                <p className="rounded-lg bg-elevated px-2 py-2 text-[13px] text-text-secondary">
                  No workers yet. Add an account to dispatch prompts — no demo
                  accounts are shown.
                </p>
              ) : (
                workers.map((w) => {
                  const depth = queueDepthByWorker.get(w.id) ?? 0;
                  return (
                    <button
                      key={w.id}
                      type="button"
                      onClick={() => setDrawerWorkerId(w.id)}
                      className="w-full rounded-lg border border-border-subtle px-2 py-2 text-left hover:bg-elevated"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-mono text-[12.5px] font-medium">
                          @{w.alias}
                        </span>
                        <StatusPill status={w.status} />
                      </div>
                      <p className="mt-0.5 text-[13px] text-text-secondary">
                        {w.display_name} · {w.network_mode}
                        {depth > 0 ? ` · ${depth} queued` : ""}
                      </p>
                    </button>
                  );
                })
              )}
            </div>

            {addOpen && (
              <div className="mt-3 space-y-2 rounded-lg border border-border-subtle px-2 py-3">
                <h3 className="text-[13px] font-semibold">Add account</h3>
                <input
                  type="text"
                  value={addAlias}
                  onChange={(e) => setAddAlias(e.target.value)}
                  placeholder="alias, e.g. claude_1"
                  aria-label="Account alias"
                  className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none placeholder:text-text-secondary"
                />
                <input
                  type="text"
                  value={addName}
                  onChange={(e) => setAddName(e.target.value)}
                  placeholder="Display name"
                  aria-label="Display name"
                  className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none placeholder:text-text-secondary"
                />
                <select
                  value={addDriver}
                  onChange={(e) => setAddDriver(e.target.value)}
                  aria-label="Site driver"
                  className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none"
                >
                  {drivers.map((d) => (
                    <option key={d.id} value={d.id}>
                      {d.name}
                    </option>
                  ))}
                </select>
                <p className="text-[12px] text-text-secondary">
                  Network: Direct. US Tunnel arrives in M3.
                </p>
                {addError && (
                  <p className="text-[13px] text-status-rose">{addError}</p>
                )}
                <button
                  type="button"
                  onClick={addAccount}
                  className="w-full rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white"
                >
                  Add account
                </button>
                <p className="text-[12px] leading-relaxed text-text-secondary">
                  After adding, open the account to sign in with your own
                  provider account.
                </p>
              </div>
            )}

            <h2 className="mt-5 px-2 text-[13px] font-semibold">Site drivers</h2>
            <ul className="mt-2 space-y-0.5 px-1">
              {loading ? (
                <>
                  <SkeletonRow width="70%" />
                  <SkeletonRow width="55%" />
                </>
              ) : (
                drivers.map((d) => (
                  <li
                    key={d.id}
                    className="flex items-center justify-between px-2 py-1 text-[13px] text-text-secondary"
                  >
                    <span>{d.name}</span>
                    <span className="font-mono text-[12.5px]">{d.stability_ms} ms</span>
                  </li>
                ))
              )}
            </ul>
          </div>
        </aside>
      )}

      {/* Primary workspace. */}
      <main className="relative flex min-w-0 flex-1 flex-col">
        {!sidebarOpen && (
          <button
            type="button"
            aria-label="Expand sidebar"
            onClick={() => setSidebarOpen(true)}
            className="absolute left-[60px] top-3 z-10 rounded-lg border border-border-subtle bg-surface p-1.5 text-text-secondary hover:bg-elevated"
          >
            <PanelLeftOpen size={16} strokeWidth={1.5} />
          </button>
        )}

        {view === "chat" ? (
          <>
            <header className="flex items-center justify-between border-b border-border-subtle bg-surface px-4 py-3">
              <h1 className="text-[18px] font-semibold">{activeThreadTitle}</h1>
              <span className="text-[13px] text-text-secondary">
                {loading
                  ? "Loading workers…"
                  : `${readyCount} Ready · ${workers.length} workers${openQueue > 0 ? ` · ${openQueue} queued` : ""}`}
              </span>
            </header>

            <div className="flex-1 overflow-y-auto px-4 py-4">
              {loading ? (
                <div className="space-y-3">
                  <SkeletonBlock height={72} />
                  <SkeletonBlock height={48} />
                  <SkeletonBlock height={72} />
                </div>
              ) : error ? (
                <div className="rounded-lg border border-status-rose/40 bg-surface p-4">
                  <p className="font-medium text-status-rose">
                    Could not load from the Tauri backend
                  </p>
                  <p className="mt-1 font-mono text-[12.5px] text-text-secondary">
                    {error}
                  </p>
                  <p className="mt-2 text-[13px] text-text-secondary">
                    Run this shell inside the Tauri app. Health:{" "}
                    {health ? (health.ok ? "database ok" : "database check failed") : "unknown"}.
                  </p>
                </div>
              ) : messages.length === 0 ? (
                <div className="rounded-lg border border-border-subtle bg-surface p-4">
                  <p className="font-medium">No messages yet</p>
                  <p className="mt-1 text-[13px] text-text-secondary">
                    {workers.length === 0
                      ? "Add an account in the Workers Pool first, then send a prompt like @claude_1 hello. Replies appear here only from real signed-in accounts."
                      : "Send a prompt below, starting with @alias, @auto, or @all."}
                  </p>
                  {health && (
                    <p className="mt-3 font-mono text-[12.5px] text-text-secondary">
                      RelayDesk {health.version} · database ok · {health.db_path}
                    </p>
                  )}
                </div>
              ) : (
                <div className="space-y-3">
                  {messages.map((m) => (
                    <div
                      key={m.id}
                      className={`max-w-[85%] rounded-lg border border-border-subtle bg-surface p-3 ${
                        m.direction === "outbound_user" ? "ml-auto bg-elevated" : ""
                      }`}
                    >
                      <div className="flex items-center justify-between gap-3">
                        <span className="font-mono text-[12.5px] font-medium">
                          {m.direction === "outbound_user"
                            ? "You"
                            : `@${m.sender_alias}`}
                          {m.target_directive
                            ? ` · ${m.target_directive}`
                            : ""}
                        </span>
                        <span className="text-[12px] text-text-secondary">
                          {formatTime(m.created_at)}
                          {m.status === "queued" ? " · queued" : ""}
                          {m.status === "dispatched" ? " · sent" : ""}
                          {m.status === "failed" ? " · failed" : ""}
                        </span>
                      </div>
                      <p className="mt-1 whitespace-pre-wrap text-[14px]">
                        {m.content_text}
                      </p>
                      {m.error_reason && (
                        <p className="mt-1 text-[13px] text-status-rose">
                          {m.error_reason}
                        </p>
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
                                title="Copy URL"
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
                                title="Open link"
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
              <div className="mb-2 flex flex-wrap gap-1.5">
                {["auto", "all", ...workers.map((w) => w.alias)].map((name) => (
                  <button
                    key={name}
                    type="button"
                    onClick={() => insertChip(name)}
                    className="rounded-full border border-border-subtle bg-elevated px-2.5 py-0.5 font-mono text-[12.5px] text-text-secondary hover:text-text-primary"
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
                      setSendInfo(null);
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
                    className="flex h-8 w-8 items-center justify-center rounded-lg bg-accent text-white disabled:opacity-50"
                  >
                    <Send size={16} strokeWidth={1.5} />
                  </button>
                </div>
              </div>
              {sendError && (
                <p className="mt-2 text-[13px] text-status-rose">{sendError}</p>
              )}
              {sendInfo && (
                <p className="mt-2 text-[13px] text-text-secondary">{sendInfo}</p>
              )}
              {workers.length === 0 && (
                <p className="mt-2 text-[13px] text-text-secondary">
                  No workers yet — add an account in the Workers Pool to dispatch prompts.
                </p>
              )}
            </div>
          </>
        ) : (
          <div className="flex flex-1 items-center justify-center px-6">
            <div className="max-w-md rounded-lg border border-border-subtle bg-surface p-6 text-center">
              <p className="text-[18px] font-semibold">
                {RAIL_ITEMS.find((i) => i.id === view)?.label ?? "Settings"}
              </p>
              <p className="mt-2 text-[13px] text-text-secondary">
                This view is not part of M1 or M2. It is delivered in{" "}
                {view === "settings"
                  ? "a later milestone"
                  : RAIL_ITEMS.find((i) => i.id === view)?.milestone}
                . M2 covers workers, @mention dispatch, and the account drawer.
              </p>
            </div>
          </div>
        )}

        {drawerWorker && (
          <AccountDrawer
            worker={drawerWorker}
            drivers={drivers}
            queue={queue}
            onClose={() => setDrawerWorkerId(null)}
            onChanged={refresh}
          />
        )}
      </main>
    </div>
  );
}
