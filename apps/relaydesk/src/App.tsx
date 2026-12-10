// RelayDesk M1 shell — DESIGN.md §5.4 layout geometry.
// 56px left rail, 260px collapsible sidebar, flex workspace.
// Emoji-free; Lucide icons at 1.5px stroke. Light/dark with system default.
// M1 scope: shell + database reads only. Dispatch, browser, tunnel and
// pairing views arrive in M2–M4; their rail entries show which milestone
// delivers them instead of pretending to work.
import { useEffect, useMemo, useState } from "react";
import {
  Globe,
  MessageSquare,
  Moon,
  Network,
  PanelLeftClose,
  PanelLeftOpen,
  Send,
  Settings,
  Smartphone,
  Sun,
} from "lucide-react";
import {
  appHealth,
  listSiteDrivers,
  listThreads,
  listWorkers,
  type Health,
  type SiteDriver,
  type Thread,
  type Worker,
} from "./lib/api";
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
  const [activeThread, setActiveThread] = useState<string>("thread-general");

  useEffect(() => {
    let cancelled = false;
    Promise.all([appHealth(), listThreads(), listWorkers(), listSiteDrivers()])
      .then(([h, t, w, d]) => {
        if (cancelled) return;
        setHealth(h);
        setThreads(t);
        setWorkers(w);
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
  }, []);

  const activeThreadTitle = useMemo(
    () => threads.find((t) => t.id === activeThread)?.title ?? "Relay Chat",
    [threads, activeThread],
  );
  const readyCount = workers.filter((w) => w.status === "idle").length;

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

            <h2 className="mt-5 px-2 text-[13px] font-semibold">Workers Pool</h2>
            <div className="mt-2 space-y-2 px-1">
              {loading ? (
                <>
                  <SkeletonBlock height={52} />
                  <SkeletonBlock height={52} />
                </>
              ) : workers.length === 0 ? (
                <p className="rounded-lg bg-elevated px-2 py-2 text-[13px] text-text-secondary">
                  No workers yet. Accounts are added in M2.
                </p>
              ) : (
                workers.map((w) => (
                  <div
                    key={w.id}
                    className="rounded-lg border border-border-subtle px-2 py-2"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-mono text-[12.5px] font-medium">
                        @{w.alias}
                      </span>
                      <StatusPill status={w.status} />
                    </div>
                    <p className="mt-0.5 text-[13px] text-text-secondary">
                      {w.display_name} · {w.network_mode}
                    </p>
                  </div>
                ))
              )}
            </div>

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
      <main className="flex min-w-0 flex-1 flex-col">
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
                  : `${readyCount} Ready · ${workers.length} workers`}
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
              ) : (
                <div className="rounded-lg border border-border-subtle bg-surface p-4">
                  <p className="font-medium">No messages yet</p>
                  <p className="mt-1 text-[13px] text-text-secondary">
                    This thread is empty. Prompt dispatch and worker replies arrive in M2;
                    M1 covers the shell and the database only.
                  </p>
                  {health && (
                    <p className="mt-3 font-mono text-[12.5px] text-text-secondary">
                      RelayDesk {health.version} · database ok · {health.db_path}
                    </p>
                  )}
                </div>
              )}
            </div>

            <div className="border-t border-border-subtle bg-surface px-4 py-3">
              <div className="flex items-center gap-2 rounded-lg border border-border-subtle bg-elevated px-3 py-2">
                <input
                  type="text"
                  disabled
                  placeholder="@mention dispatch arrives in M2 — workers and routing are not wired yet"
                  aria-label="Message composer (disabled in M1)"
                  className="min-w-0 flex-1 bg-transparent text-[14px] outline-none placeholder:text-text-secondary disabled:opacity-70"
                />
                <button
                  type="button"
                  disabled
                  aria-label="Send (disabled in M1)"
                  className="flex h-8 w-8 items-center justify-center rounded-lg bg-accent text-white opacity-50"
                >
                  <Send size={16} strokeWidth={1.5} />
                </button>
              </div>
            </div>
          </>
        ) : (
          <div className="flex flex-1 items-center justify-center px-6">
            <div className="max-w-md rounded-lg border border-border-subtle bg-surface p-6 text-center">
              <p className="text-[18px] font-semibold">
                {RAIL_ITEMS.find((i) => i.id === view)?.label ?? "Settings"}
              </p>
              <p className="mt-2 text-[13px] text-text-secondary">
                This view is not part of M1. It is delivered in{" "}
                {view === "settings"
                  ? "a later milestone"
                  : RAIL_ITEMS.find((i) => i.id === view)?.milestone}
                . The M1 shell covers the Relay Chat view and the database.
              </p>
            </div>
          </div>
        )}
      </main>
    </div>
  );
}
