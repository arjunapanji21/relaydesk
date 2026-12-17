// RelayDesk M2 + M3 shell — DESIGN.md §5.4 layout geometry.
// 56px left rail, 260px collapsible sidebar, flex workspace.
// Emoji-free; Lucide icons at 1.5px stroke. Light/dark with system default.
// M2 scope: @mention dispatch with real routing (router + persistent FIFO
// queue), live message timeline with extracted link cards, worker list with
// real status + queue depth, account drawer with native login, account
// onboarding. Dispatch executes only when the target worker's account view
// is open and signed in; otherwise prompts stay queued and the UI says so
// plainly — no demo replies, no demo accounts.
// M4 scope: built-in multi-tab browser (per-tab network pill, Bypass
// Domain, isolated partitions) and the Axum bridge on 127.0.0.1:47821
// with QR pairing, Devices view, and per-command ACL narrowing (the
// worker capability now grants exactly allow-worker-report-result to
// worker-* webviews on the five provider origins). No RelayClient
// exists yet (M5), so pairing can only be exercised with a test client.
// M5 scope: global keyboard shortcuts (DESIGN.md §5.6) + command
// palette + shortcuts list, opt-in LAN bridge bind (Pairing view),
// visual element picker (Account Drawer), and RelayClient itself in
// apps/relayclient/.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown,
  Check,
  Copy,
  ExternalLink,
  Globe,
  Keyboard,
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
  listTunnelProfiles,
  listWorkers,
  type Health,
  type Message,
  type QueueItem,
  type SiteDriver,
  type Thread,
  type TunnelProfile,
  type Worker,
} from "./lib/api";
import AccountDrawer from "./components/AccountDrawer";
import BrowserView from "./components/BrowserView";
import CommandPalette, { type PaletteAction } from "./components/CommandPalette";
import PairingView from "./components/PairingView";
import ShortcutsModal from "./components/ShortcutsModal";
import StatusPill from "./components/StatusPill";
import TunnelView from "./components/TunnelView";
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
  const [addNetworkMode, setAddNetworkMode] = useState("direct");
  const [addProfileId, setAddProfileId] = useState("");
  const [tunnelProfiles, setTunnelProfiles] = useState<TunnelProfile[]>([]);
  const [addError, setAddError] = useState<string | null>(null);
  const composerRef = useRef<HTMLInputElement>(null);
  // Timeline scroll behaviour (2026-12-17): sending always scrolls
  // to the bottom; an AI reply auto-scrolls only when the user is
  // already near the bottom, otherwise a floating badge counts the
  // new replies until they jump down.
  const timelineRef = useRef<HTMLDivElement>(null);
  const nearBottomRef = useRef(true);
  const prevMessageIdsRef = useRef<Set<string> | null>(null);
  const [newReplyCount, setNewReplyCount] = useState(0);

  const scrollTimelineToBottom = useCallback((smooth = true) => {
    const el = timelineRef.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight, behavior: smooth ? "smooth" : "auto" });
    nearBottomRef.current = true;
    setNewReplyCount(0);
  }, []);

  useEffect(() => {
    const prev = prevMessageIdsRef.current;
    const ids = new Set(messages.map((m) => m.id));
    prevMessageIdsRef.current = ids;
    if (prev === null) {
      // First load: land on the newest message.
      if (messages.length > 0) scrollTimelineToBottom(false);
      return;
    }
    const added = messages.filter((m) => !prev.has(m.id));
    if (added.length === 0) return;
    if (added.some((m) => m.direction === "outbound_user") || nearBottomRef.current) {
      scrollTimelineToBottom();
    } else {
      setNewReplyCount((c) => c + added.filter((m) => m.direction === "inbound_ai").length);
    }
  }, [messages, scrollTimelineToBottom]);
  // M5 keyboard shortcuts (DESIGN.md §5.6): global key handler below.
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);

  // Global shortcuts (DESIGN.md §5.6). Ignored while the user types
  // in an input/select/textarea, except Esc (which always closes
  // overlays) and the palette toggle. "/" focuses the composer from
  // anywhere in the chat view; "?" opens the shortcuts list.
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      const target = e.target as HTMLElement | null;
      const typing =
        target != null &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable);
      if (e.key === "Escape") {
        setPaletteOpen(false);
        setShortcutsOpen(false);
        setDrawerWorkerId(null);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((o) => !o);
        return;
      }
      if (typing) return;
      if (e.metaKey || e.ctrlKey || e.altKey) {
        if (e.key === "1") setView("chat");
        else if (e.key === "2") setView("browser");
        else if (e.key === "3") setView("tunnel");
        else if (e.key === "4") setView("pairing");
        return;
      }
      if (e.key === "/") {
        e.preventDefault();
        setView("chat");
        composerRef.current?.focus();
      } else if (e.key === "?") {
        e.preventDefault();
        setShortcutsOpen(true);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const paletteActions: PaletteAction[] = useMemo(
    () => [
      { id: "chat", label: "Go to Relay Chat", hint: "Ctrl/⌘ 1", run: () => setView("chat") },
      { id: "browser", label: "Go to Built-in Browser", hint: "Ctrl/⌘ 2", run: () => setView("browser") },
      { id: "tunnel", label: "Go to Tunnel Manager", hint: "Ctrl/⌘ 3", run: () => setView("tunnel") },
      { id: "pairing", label: "Go to Mobile Pairing", hint: "Ctrl/⌘ 4", run: () => setView("pairing") },
      { id: "settings", label: "Go to Settings", hint: "", run: () => setView("settings") },
      {
        id: "composer",
        label: "Focus the chat composer",
        hint: "/",
        run: () => {
          setView("chat");
          window.setTimeout(() => composerRef.current?.focus(), 0);
        },
      },
      { id: "shortcuts", label: "Show keyboard shortcuts", hint: "?", run: () => setShortcutsOpen(true) },
      { id: "theme", label: "Cycle theme (system / light / dark)", hint: "", run: cycle },
    ],
    [cycle],
  );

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

  // Load tunnel profiles when the Add Account form opens (M3).
  useEffect(() => {
    if (!addOpen) return;
    listTunnelProfiles()
      .then(setTunnelProfiles)
      .catch(() => setTunnelProfiles([]));
  }, [addOpen]);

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
      const blocked = result.targets.filter((t) =>
        t.execution.startsWith("blocked_"),
      );
      if (blocked.length > 0) {
        const reasons = blocked
          .map((t) => `@${t.alias}: ${t.execution.replace("blocked_", "")}`)
          .join("; ");
        setSendInfo(`Blocked — ${reasons}. Fix the tunnel, then send again.`);
      } else if (result.targets.every((t) => t.execution === "awaiting_webview")) {
        setSendInfo(
          "Queued — the worker is not signed in yet. Open its account view and sign in; queued prompts then run automatically, even with the drawer closed.",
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
        networkMode: addNetworkMode,
        tunnelProfileId:
          addNetworkMode === "tunnel" ? addProfileId || null : null,
      });
      setAddAlias("");
      setAddName("");
      setAddNetworkMode("direct");
      setAddProfileId("");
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
                <div className="flex gap-2">
                  <select
                    value={addNetworkMode}
                    onChange={(e) => setAddNetworkMode(e.target.value)}
                    aria-label="Network mode"
                    className="flex-1 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none"
                  >
                    <option value="direct">Direct</option>
                    <option value="tunnel">US Tunnel</option>
                  </select>
                  {addNetworkMode === "tunnel" && (
                    <select
                      value={addProfileId}
                      onChange={(e) => setAddProfileId(e.target.value)}
                      aria-label="Tunnel profile"
                      className="flex-1 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none"
                    >
                      <option value="">Pick a tunnel profile</option>
                      {tunnelProfiles.map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.name}
                          {p.secret_state === "missing" ? " (no secret)" : ""}
                        </option>
                      ))}
                    </select>
                  )}
                </div>
                <p className="text-[12px] text-text-secondary">
                  {addNetworkMode === "tunnel"
                    ? tunnelProfiles.length === 0
                      ? "No tunnel profiles yet — create one in the Tunnel view first."
                      : "Tunnel workers need a connected tunnel before they can dispatch."
                    : "Network: Direct. US Tunnel workers route through a tunnel profile."}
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

            <div className="relative flex min-h-0 flex-1 flex-col">
            <div
              ref={timelineRef}
              onScroll={(e) => {
                const el = e.currentTarget;
                const near = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
                nearBottomRef.current = near;
                if (near) setNewReplyCount(0);
              }}
              className="flex-1 overflow-y-auto px-4 py-4"
            >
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
                      {(m.images ?? []).length > 0 && (
                        <div className="mt-2 space-y-2">
                          {(m.images ?? []).map((src) => (
                            <img
                              key={src.slice(0, 64)}
                              src={src}
                              alt="Image from AI reply"
                              className="max-h-96 w-auto max-w-full rounded-lg border border-border-subtle"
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
            {newReplyCount > 0 && (
              <button
                type="button"
                onClick={() => scrollTimelineToBottom()}
                className="absolute bottom-4 left-1/2 z-10 flex -translate-x-1/2 items-center gap-1.5 rounded-full bg-accent px-3.5 py-1.5 text-[13px] font-medium text-white shadow-lg hover:opacity-90"
              >
                <ArrowDown size={14} strokeWidth={1.5} />
                {newReplyCount} new {newReplyCount === 1 ? "reply" : "replies"}
              </button>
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
        ) : view === "browser" ? (
          <BrowserView />
        ) : view === "pairing" ? (
          <PairingView />
        ) : view === "tunnel" ? (
          <TunnelView />
        ) : (
          <div className="flex flex-1 items-start justify-center overflow-y-auto px-6 py-8">
            <div className="w-full max-w-md space-y-4">
              <div className="rounded-lg border border-border-subtle bg-surface p-6">
                <p className="text-[18px] font-semibold">Settings</p>
                <dl className="mt-3 space-y-2 text-[13px]">
                  <div className="flex justify-between gap-4">
                    <dt className="text-text-secondary">Version</dt>
                    <dd className="font-mono text-[12.5px]">
                      RelayDesk {health?.version ?? "0.1.0"}
                    </dd>
                  </div>
                  <div className="flex justify-between gap-4">
                    <dt className="text-text-secondary">Database</dt>
                    <dd className="font-mono text-[12.5px]">{health?.db_path ?? "—"}</dd>
                  </div>
                  <div className="flex justify-between gap-4">
                    <dt className="text-text-secondary">Theme</dt>
                    <dd>{mode}</dd>
                  </div>
                </dl>
                <button
                  type="button"
                  onClick={() => setShortcutsOpen(true)}
                  className="mt-4 flex items-center gap-2 rounded-lg border border-border-subtle px-3 py-2 text-[13px] hover:bg-elevated"
                >
                  <Keyboard size={15} strokeWidth={1.5} />
                  Keyboard shortcuts
                </button>
                <p className="mt-3 text-[13px] leading-relaxed text-text-secondary">
                  Press Ctrl/⌘ K anywhere for the command palette, or ? for
                  the shortcuts list. Bridge, tunnel, and account settings
                  live in their own views on the rail.
                </p>
              </div>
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

        {paletteOpen && (
          <CommandPalette actions={paletteActions} onClose={() => setPaletteOpen(false)} />
        )}
        {shortcutsOpen && <ShortcutsModal onClose={() => setShortcutsOpen(false)} />}
      </main>
    </div>
  );
}
