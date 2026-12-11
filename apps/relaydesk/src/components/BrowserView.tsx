// Built-in multi-tab browser view — M4 (PRD FR-BROWSE-01–03,
// DESIGN.md §2.1, §5.4, FLOWCHART.md §5).
// Tab strip + address bar with a per-tab network pill (Direct / US
// Tunnel / Smart) and a + Bypass Domain action. The page itself renders
// in a native child webview positioned over the viewport div below —
// React reports the div's bounds to Rust with a ResizeObserver, so the
// webview follows window resizes and sidebar collapses (DESIGN.md §5.4).
// Emoji-free; Lucide icons at 1.5px stroke. DESIGN.md tokens only.
//
// Honest by construction:
// * A US Tunnel tab whose tunnel is not connected is refused by the
//   backend (fail-closed) and the error is shown here — the page is
//   never loaded over Direct instead.
// * Tab titles are not read back from the page in M4, so a tab shows
//   its URL's host instead of a page title.
// * Switching a tab's network mode closes and re-opens its webview
//   (a webview cannot change partition or proxy after creation), so
//   the page reloads and its in-page state is lost.
import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  Globe,
  Plus,
  RotateCw,
  Shield,
  X,
  Zap,
} from "lucide-react";
import {
  addBypassDomain,
  browserTabNav,
  closeBrowserTab,
  createBrowserTab,
  hideBrowserTabs,
  layoutBrowserViewport,
  listBypassDomains,
  listBrowserTabs,
  listTunnelProfiles,
  navigateBrowserTab,
  openBrowserTab,
  removeBypassDomain,
  setBrowserTabActive,
  setBrowserTabMode,
  type BrowserTab,
  type BypassDomain,
  type TunnelProfile,
  type Viewport,
} from "../lib/api";
import { SkeletonBlock } from "./Skeleton";

const MODE_LABEL: Record<BrowserTab["network_mode"], string> = {
  direct: "Direct",
  us: "US Tunnel",
  smart: "Smart",
};

const MODE_PILL: Record<BrowserTab["network_mode"], string> = {
  direct: "bg-status-emerald/15 text-status-emerald",
  us: "bg-status-amber/15 text-status-amber",
  smart: "bg-status-sky/15 text-status-sky",
};

function hostOf(url: string): string {
  try {
    return new URL(url).hostname;
  } catch {
    return url;
  }
}

function nextMode(mode: BrowserTab["network_mode"]): BrowserTab["network_mode"] {
  return mode === "direct" ? "us" : mode === "us" ? "smart" : "direct";
}

export default function BrowserView() {
  const viewportRef = useRef<HTMLDivElement>(null);
  const [tabs, setTabs] = useState<BrowserTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [urlInput, setUrlInput] = useState("");
  const [bypassDomains, setBypassDomains] = useState<BypassDomain[]>([]);
  const [profiles, setProfiles] = useState<TunnelProfile[]>([]);
  const activeTab = tabs.find((t) => t.id === activeTabId) ?? null;

  const measureViewport = useCallback((): Viewport | null => {
    const el = viewportRef.current;
    if (!el) return null;
    const rect = el.getBoundingClientRect();
    if (rect.width < 10 || rect.height < 10) return null;
    return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
  }, []);

  const refreshTabs = useCallback(async () => {
    const list = await listBrowserTabs();
    setTabs(list);
    return list;
  }, []);

  // Initial load: tabs + bypass rules + tunnel profiles, then open the
  // active tab's webview at the measured viewport bounds.
  useEffect(() => {
    let cancelled = false;
    Promise.all([listBrowserTabs(), listBypassDomains(), listTunnelProfiles()])
      .then(([t, b, p]) => {
        if (cancelled) return;
        setTabs(t);
        setBypassDomains(b);
        setProfiles(p);
        const active = t.find((tab) => tab.is_active) ?? t[0] ?? null;
        if (active) {
          setActiveTabId(active.id);
          setUrlInput(active.url);
          const viewport = measureViewport();
          if (viewport) {
            openBrowserTab(active.id, viewport).catch((e: unknown) => {
              if (!cancelled) {
                setError(e instanceof Error ? e.message : String(e));
              }
            });
          }
        }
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
  }, [measureViewport]);

  // Keep the active tab's webview aligned with the viewport div.
  useEffect(() => {
    const el = viewportRef.current;
    if (!el || !activeTabId) return;
    const observer = new ResizeObserver(() => {
      const viewport = measureViewport();
      if (viewport) {
        layoutBrowserViewport(activeTabId, viewport).catch(() => undefined);
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [activeTabId, measureViewport]);

  // Hide all tab webviews when leaving the Browser view.
  useEffect(() => {
    return () => {
      hideBrowserTabs().catch(() => undefined);
    };
  }, []);

  // Keyboard shortcuts (DESIGN.md §5.6): Ctrl/Cmd+T new tab, Ctrl/Cmd+W
  // close tab, Ctrl/Cmd+Shift+U cycle the active tab's network mode.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (!mod) return;
      if (e.key.toLowerCase() === "t") {
        e.preventDefault();
        void newTab();
      } else if (e.key.toLowerCase() === "w") {
        e.preventDefault();
        if (activeTabId) void closeTab(activeTabId);
      } else if (e.key.toLowerCase() === "u" && e.shiftKey) {
        e.preventDefault();
        if (activeTab) void cycleMode(activeTab);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabId, activeTab, tabs]);

  async function newTab() {
    setError(null);
    setInfo(null);
    const viewport = measureViewport();
    if (!viewport) {
      setError("Browser viewport is not ready yet.");
      return;
    }
    try {
      const tab = await createBrowserTab({
        url: "https://www.google.com",
        networkMode: "direct",
        tunnelProfileId: null,
        viewport,
      });
      setTabs((prev) => [...prev.map((t) => ({ ...t, is_active: false })), tab]);
      setActiveTabId(tab.id);
      setUrlInput(tab.url);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function activateTab(tab: BrowserTab) {
    setError(null);
    setActiveTabId(tab.id);
    setUrlInput(tab.url);
    const viewport = measureViewport();
    if (!viewport) return;
    try {
      await setBrowserTabActive(tab.id, viewport);
      await refreshTabs();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function closeTab(tabId: string) {
    setError(null);
    try {
      await closeBrowserTab(tabId);
      const list = await refreshTabs();
      const next = list.find((t) => t.is_active) ?? list[0] ?? null;
      setActiveTabId(next ? next.id : null);
      setUrlInput(next ? next.url : "");
      if (next) {
        const viewport = measureViewport();
        if (viewport) {
          await openBrowserTab(next.id, viewport).catch((e: unknown) => {
            setError(e instanceof Error ? e.message : String(e));
          });
        }
      }
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function navigate() {
    if (!activeTab) return;
    const url = urlInput.trim();
    if (!url) return;
    setError(null);
    const viewport = measureViewport();
    if (!viewport) {
      setError("Browser viewport is not ready yet.");
      return;
    }
    try {
      const tab = await navigateBrowserTab(activeTab.id, url, viewport);
      setTabs((prev) => prev.map((t) => (t.id === tab.id ? tab : t)));
      setUrlInput(tab.url);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function cycleMode(tab: BrowserTab) {
    const mode = nextMode(tab.network_mode);
    setError(null);
    setInfo(null);
    const viewport = measureViewport();
    if (!viewport) return;
    let profileId: string | null = null;
    if (mode === "us") {
      const preferred =
        profiles.find((p) => p.is_default_us) ?? profiles[0] ?? null;
      if (!preferred) {
        setError(
          "No tunnel profile yet — create one in the Tunnel view before switching a tab to US Tunnel.",
        );
        return;
      }
      profileId = preferred.id;
    }
    try {
      const updated = await setBrowserTabMode({
        tabId: tab.id,
        networkMode: mode,
        tunnelProfileId: profileId,
        viewport,
      });
      setTabs((prev) => prev.map((t) => (t.id === updated.id ? updated : t)));
      if (mode !== "direct") {
        setInfo(
          `Tab is now ${MODE_LABEL[mode]} — the page reloaded on a new partition.`,
        );
      }
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function addBypassForActiveTab() {
    if (!activeTab) return;
    const host = hostOf(activeTab.url);
    setError(null);
    setInfo(null);
    try {
      await addBypassDomain({
        domain: host,
        includeSubdomains: true,
        tunnelProfileId: null,
      });
      setBypassDomains(await listBypassDomains());
      setInfo(
        `${host} now routes via the tunnel in Smart mode. Switch this tab to Smart to use it.`,
      );
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function removeBypass(id: string) {
    try {
      await removeBypassDomain(id);
      setBypassDomains(await listBypassDomains());
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <div className="flex h-full flex-col">
      {/* Tab strip */}
      <div className="flex items-center gap-1 overflow-x-auto border-b border-border-subtle bg-surface px-2 py-1.5">
        {loading ? (
          <div className="px-2 py-1">
            <SkeletonBlock height={28} />
          </div>
        ) : (
          tabs.map((tab) => (
            <div
              key={tab.id}
              className={`flex shrink-0 items-center gap-1.5 rounded-lg px-2 py-1.5 text-[13px] ${
                tab.id === activeTabId
                  ? "bg-elevated font-medium"
                  : "text-text-secondary hover:bg-elevated"
              }`}
            >
              <button
                type="button"
                onClick={() => void activateTab(tab)}
                className="flex min-w-0 items-center gap-1.5"
                title={tab.url}
              >
                <Globe size={14} strokeWidth={1.5} className="shrink-0" />
                <span className="max-w-32 truncate">{hostOf(tab.url)}</span>
                <span
                  className={`rounded-full px-1.5 py-0.5 text-[11px] font-medium ${MODE_PILL[tab.network_mode]}`}
                >
                  {MODE_LABEL[tab.network_mode]}
                </span>
              </button>
              <button
                type="button"
                aria-label={`Close ${hostOf(tab.url)}`}
                onClick={() => void closeTab(tab.id)}
                className="rounded p-0.5 text-text-secondary hover:text-text-primary"
              >
                <X size={13} strokeWidth={1.5} />
              </button>
            </div>
          ))
        )}
        <button
          type="button"
          aria-label="New tab"
          title="New tab (Ctrl+T)"
          onClick={() => void newTab()}
          className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-text-secondary hover:bg-elevated"
        >
          <Plus size={16} strokeWidth={1.5} />
        </button>
      </div>

      {/* Address bar */}
      <div className="flex items-center gap-2 border-b border-border-subtle bg-surface px-3 py-2">
        <button
          type="button"
          aria-label="Back"
          title="Back"
          disabled={!activeTab}
          onClick={() => activeTab && void browserTabNav(activeTab.id, "back").catch(() => undefined)}
          className="rounded p-1.5 text-text-secondary hover:bg-elevated disabled:opacity-40"
        >
          <ArrowLeft size={16} strokeWidth={1.5} />
        </button>
        <button
          type="button"
          aria-label="Forward"
          title="Forward"
          disabled={!activeTab}
          onClick={() => activeTab && void browserTabNav(activeTab.id, "forward").catch(() => undefined)}
          className="rounded p-1.5 text-text-secondary hover:bg-elevated disabled:opacity-40"
        >
          <ArrowRight size={16} strokeWidth={1.5} />
        </button>
        <button
          type="button"
          aria-label="Reload"
          title="Reload"
          disabled={!activeTab}
          onClick={() => activeTab && void browserTabNav(activeTab.id, "reload").catch(() => undefined)}
          className="rounded p-1.5 text-text-secondary hover:bg-elevated disabled:opacity-40"
        >
          <RotateCw size={16} strokeWidth={1.5} />
        </button>
        <input
          type="text"
          value={urlInput}
          onChange={(e) => setUrlInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void navigate();
            }
          }}
          placeholder="Enter a URL, e.g. example.com"
          aria-label="Address bar"
          disabled={!activeTab}
          className="min-w-0 flex-1 rounded-lg border border-border-subtle bg-elevated px-3 py-1.5 font-mono text-[12.5px] outline-none placeholder:text-text-secondary"
        />
        {activeTab && (
          <>
            <button
              type="button"
              title="Cycle network mode (Ctrl+Shift+U)"
              onClick={() => void cycleMode(activeTab)}
              className={`flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[12px] font-medium ${MODE_PILL[activeTab.network_mode]}`}
            >
              <Zap size={13} strokeWidth={1.5} />
              {MODE_LABEL[activeTab.network_mode]}
            </button>
            <button
              type="button"
              title="Route this domain via the tunnel in Smart mode"
              onClick={() => void addBypassForActiveTab()}
              className="flex items-center gap-1.5 rounded-lg border border-border-subtle px-2.5 py-1.5 text-[13px] text-text-secondary hover:bg-elevated hover:text-text-primary"
            >
              <Shield size={14} strokeWidth={1.5} />
              + Bypass Domain
            </button>
          </>
        )}
      </div>

      {/* Smart bypass rules */}
      {bypassDomains.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 border-b border-border-subtle bg-surface px-3 py-1.5">
          <span className="text-[12px] text-text-secondary">Smart bypass:</span>
          {bypassDomains.map((d) => (
            <span
              key={d.id}
              className="flex items-center gap-1 rounded-full bg-elevated px-2 py-0.5 font-mono text-[12px] text-text-secondary"
            >
              {d.domain}
              <button
                type="button"
                aria-label={`Remove ${d.domain} from bypass`}
                onClick={() => void removeBypass(d.id)}
                className="rounded p-0.5 hover:text-text-primary"
              >
                <X size={11} strokeWidth={1.5} />
              </button>
            </span>
          ))}
        </div>
      )}

      {error && (
        <div className="border-b border-status-rose/40 bg-surface px-4 py-2 text-[13px] text-status-rose">
          {error}
        </div>
      )}
      {info && (
        <div className="border-b border-border-subtle bg-surface px-4 py-2 text-[13px] text-text-secondary">
          {info}
        </div>
      )}

      {/* Page viewport — the native child webview is positioned here. */}
      <div ref={viewportRef} className="relative min-h-0 flex-1 bg-canvas">
        {!activeTab && !loading && (
          <div className="absolute inset-0 flex items-center justify-center px-6">
            <div className="max-w-md rounded-lg border border-border-subtle bg-surface p-6 text-center">
              <p className="text-[18px] font-semibold">No tabs open</p>
              <p className="mt-2 text-[13px] text-text-secondary">
                Open a tab to browse. Each tab runs in its own isolated
                partition with its own network mode — Direct, US Tunnel, or
                Smart Auto-Bypass.
              </p>
              <button
                type="button"
                onClick={() => void newTab()}
                className="mt-4 rounded-lg bg-accent px-4 py-2 text-[13px] font-medium text-white"
              >
                New tab
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
