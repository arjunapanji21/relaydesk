// RelayDesk shell — DESIGN.md geometry (56px rail, 260px sidebar,
// 600px drawer), emoji-free, Lucide 1.5px, light/dark system default.
// 2026-12-17 prototype applied: threads always visible with own
// scroll + ellipsis + unread badges, Workers Pool capped 45% with
// collapse, no Site drivers in sidebar (Settings only), no rail gear
// (avatar profile menu), centered 760px timeline with grouped
// content-sized bubbles, multiline composer, header search, local
// profile gate + onboarding, working Settings, thread management,
// selector-health badges, in-app reply toast. Relay mechanics
// unchanged: Enter-only send in the provider page, auto-scroll +
// new-reply badge.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown, Bell, Check, ChevronDown, ChevronUp, Copy, ExternalLink, Globe,
  LogOut, MessageSquare, Moon, Network, PanelLeftClose, PanelLeftOpen, Pencil,
  Plus, Search, Send, Settings as SettingsIcon, Smartphone, Sun, Trash2, User,
} from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  appHealth, createAccount, createThread, deleteThread, dispatch, getProfile,
  listMessages, listQueue, listSiteDrivers, listThreads, listTunnelProfiles,
  listWorkers, markThreadRead, renameThread, searchMessages, setWorkerStatus,
  type Health, type Message, type ProfileView, type QueueItem, type SiteDriver,
  type Thread, type TunnelProfile, type Worker,
} from "./lib/api";
import AccountDrawer from "./components/AccountDrawer";
import { LockScreen, Onboarding, ProfileViewPage, RegisterScreen } from "./components/AuthScreens";
import BrowserView from "./components/BrowserView";
import CommandPalette, { type PaletteAction } from "./components/CommandPalette";
import PairingView from "./components/PairingView";
import SettingsView, { type ThemeMode } from "./components/SettingsView";
import ShortcutsModal from "./components/ShortcutsModal";
import StatusPill from "./components/StatusPill";
import TunnelView from "./components/TunnelView";
import { SkeletonBlock, SkeletonRow } from "./components/Skeleton";

type View = "chat" | "browser" | "tunnel" | "pairing" | "settings" | "profile";
type Gate = "loading" | "register" | "onboarding" | "locked" | "app";

const RAIL_ITEMS: { id: View; label: string; icon: typeof MessageSquare }[] = [
  { id: "chat", label: "Relay Chat", icon: MessageSquare },
  { id: "browser", label: "Built-in Browser", icon: Globe },
  { id: "tunnel", label: "Tunnel Manager", icon: Network },
  { id: "pairing", label: "Mobile Pairing", icon: Smartphone },
];

function useTheme() {
  const [mode, setMode] = useState<ThemeMode>(() => {
    const saved = localStorage.getItem("relaydesk-theme");
    return saved === "light" || saved === "dark" || saved === "system" ? saved : "system";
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
  const cycle = useCallback(
    () => setMode((m) => (m === "system" ? "light" : m === "light" ? "dark" : "system")), []);
  return { mode, setMode, cycle };
}

const fmtTime = (ms: number) =>
  new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
const dayLabel = (ms: number) => {
  const d = new Date(ms); const today = new Date();
  const yest = new Date(today); yest.setDate(today.getDate() - 1);
  if (d.toDateString() === today.toDateString()) return "Hari ini";
  if (d.toDateString() === yest.toDateString()) return "Kemarin";
  return d.toLocaleDateString([], { day: "numeric", month: "long", year: "numeric" });
};

const ERROR_HUMAN: Record<string, string> = {
  reply_timeout: "Balasan tidak terdeteksi dalam batas waktu tunggu.",
  cancelled_by_user: "Dibatalkan sebelum balasan selesai diterima.",
  inject_failed: "Prompt gagal dimasukkan ke halaman provider.",
  auto_retry_1: "Percobaan pertama tidak dibalas — dicoba ulang otomatis (1/1).",
  blocked_kill_switch: "Tunnel kill switch aktif.",
  blocked_tunnel_down: "Tunnel belum terhubung.",
  blocked_no_profile: "Profil tunnel belum dipilih.",
  blocked_geo_guard: "Pemeriksaan negara exit tunnel gagal.",
  login_required: "Worker perlu masuk ulang.",
};

export default function App() {
  const { mode, setMode, cycle } = useTheme();
  const [gate, setGate] = useState<Gate>("loading");
  const [profile, setProfile] = useState<ProfileView | null>(null);
  const [view, setView] = useState<View>("chat");
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [workersCollapsed, setWorkersCollapsed] = useState(false);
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
  const [copied, setCopied] = useState<string | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [addAlias, setAddAlias] = useState("");
  const [addName, setAddName] = useState("");
  const [addDriver, setAddDriver] = useState("muse");
  const [addNetworkMode, setAddNetworkMode] = useState("direct");
  const [addProfileId, setAddProfileId] = useState("");
  const [tunnelProfiles, setTunnelProfiles] = useState<TunnelProfile[]>([]);
  const [addError, setAddError] = useState<string | null>(null);
  const [profileMenu, setProfileMenu] = useState(false);
  const [threadMenu, setThreadMenu] = useState<string | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchResults, setSearchResults] = useState<Message[] | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const timelineRef = useRef<HTMLDivElement>(null);
  const nearBottomRef = useRef(true);
  const prevMessageIdsRef = useRef<Set<string> | null>(null);
  const [newReplyCount, setNewReplyCount] = useState(0);
  const lastActivityRef = useRef(Date.now());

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
      if (messages.length > 0) scrollTimelineToBottom(false);
      return;
    }
    const added = messages.filter((m) => !prev.has(m.id));
    if (added.length === 0) return;
    const inbound = added.filter((m) => m.direction === "inbound_ai");
    if (inbound.length > 0 && profile?.notifications_enabled) {
      setToast(`Balasan baru dari @${inbound[inbound.length - 1].sender_alias}`);
      window.setTimeout(() => setToast(null), 6000);
    }
    if (added.some((m) => m.direction === "outbound_user") || nearBottomRef.current) {
      scrollTimelineToBottom();
    } else if (inbound.length > 0) {
      setNewReplyCount((c) => c + inbound.length);
    }
  }, [messages, scrollTimelineToBottom, profile?.notifications_enabled]);

  // Auto-grow composer (max ~6 lines).
  useEffect(() => {
    const el = composerRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 144)}px`;
  }, [composer]);

  const refresh = useCallback(async () => {
    const [t, w, m, q] = await Promise.all([
      listThreads(), listWorkers(), listMessages(activeThread), listQueue(),
    ]);
    setThreads(t); setWorkers(w); setMessages(m); setQueue(q);
  }, [activeThread]);

  useEffect(() => {
    let cancelled = false;
    Promise.all([appHealth(), listThreads(), listWorkers(), listMessages(activeThread),
      listQueue(), listSiteDrivers(), getProfile()])
      .then(([h, t, w, m, q, d, prof]) => {
        if (cancelled) return;
        setHealth(h); setThreads(t); setWorkers(w); setMessages(m);
        setQueue(q); setDrivers(d); setProfile(prof); setLoading(false);
        if (!prof.has_profile) setGate("register");
        else if (!prof.onboarding_done) setGate("onboarding");
        else if (prof.app_lock_enabled) setGate("locked");
        else setGate("app");
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : String(e));
        setLoading(false); setGate("app");
      });
    return () => { cancelled = true; };
    // Initial load only; thread switches refresh via refresh().
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (loading || gate !== "app") return;
    const timer = setInterval(() => { refresh().catch(() => undefined); }, 3000);
    return () => clearInterval(timer);
  }, [loading, gate, refresh]);

  useEffect(() => {
    if (!addOpen) return;
    listTunnelProfiles().then(setTunnelProfiles).catch(() => setTunnelProfiles([]));
  }, [addOpen]);

  // Auto-lock on inactivity (Pengaturan > Keamanan).
  useEffect(() => {
    if (gate !== "app" || !profile || profile.auto_lock_minutes <= 0) return;
    const bump = () => { lastActivityRef.current = Date.now(); };
    window.addEventListener("pointerdown", bump);
    window.addEventListener("keydown", bump);
    const timer = setInterval(() => {
      if (Date.now() - lastActivityRef.current > profile.auto_lock_minutes * 60_000) {
        setGate("locked");
      }
    }, 15_000);
    return () => {
      window.removeEventListener("pointerdown", bump);
      window.removeEventListener("keydown", bump);
      clearInterval(timer);
    };
  }, [gate, profile]);

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      const target = e.target as HTMLElement | null;
      const typing = target != null && (target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable);
      if (e.key === "Escape") {
        setPaletteOpen(false); setShortcutsOpen(false);
        setDrawerWorkerId(null); setProfileMenu(false); setThreadMenu(null);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault(); setPaletteOpen((o) => !o); return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key === ",") {
        e.preventDefault(); setView("settings"); return;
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
        e.preventDefault(); setView("chat"); composerRef.current?.focus();
      } else if (e.key === "?") {
        e.preventDefault(); setShortcutsOpen(true);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const paletteActions: PaletteAction[] = useMemo(() => [
    { id: "chat", label: "Go to Relay Chat", hint: "Ctrl/⌘ 1", run: () => setView("chat") },
    { id: "browser", label: "Go to Built-in Browser", hint: "Ctrl/⌘ 2", run: () => setView("browser") },
    { id: "tunnel", label: "Go to Tunnel Manager", hint: "Ctrl/⌘ 3", run: () => setView("tunnel") },
    { id: "pairing", label: "Go to Mobile Pairing", hint: "Ctrl/⌘ 4", run: () => setView("pairing") },
    { id: "settings", label: "Pengaturan", hint: "Ctrl/⌘ ,", run: () => setView("settings") },
    { id: "profile", label: "Profil", hint: "", run: () => setView("profile") },
    { id: "composer", label: "Focus the chat composer", hint: "/",
      run: () => { setView("chat"); window.setTimeout(() => composerRef.current?.focus(), 0); } },
    { id: "shortcuts", label: "Show keyboard shortcuts", hint: "?", run: () => setShortcutsOpen(true) },
    { id: "theme", label: "Cycle theme (system / light / dark)", hint: "", run: cycle },
  ], [cycle]);

  const activeThreadTitle = threads.find((t) => t.id === activeThread)?.title ?? "Relay Chat";
  const readyCount = workers.filter((w) => w.status === "idle").length;
  const openQueue = queue.filter((q) => q.status === "pending" || q.status === "running").length;
  const drawerWorker = workers.find((w) => w.id === drawerWorkerId) ?? null;
  const initials = (profile?.name || "?").split(/\s+/).slice(0, 2)
    .map((w) => w[0]?.toUpperCase()).join("") || "?";

  const mentionMatch = composer.match(/@([A-Za-z0-9_]*)$/);
  const mentionCandidates = useMemo(() => {
    if (!mentionMatch) return [];
    const partial = mentionMatch[1].toLowerCase();
    return ["auto", "all", ...workers.map((w) => w.alias)]
      .filter((n) => n.toLowerCase().startsWith(partial));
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
    setSending(true); setSendError(null); setSendInfo(null);
    try {
      const result = await dispatch(activeThread, text);
      setComposer("");
      const blocked = result.targets.filter((t) => t.execution.startsWith("blocked_"));
      if (blocked.length > 0) {
        setSendInfo(`Terblokir — ${blocked.map((t) => `@${t.alias}: ${t.execution.replace("blocked_", "")}`).join("; ")}. Perbaiki tunnel, lalu kirim lagi.`);
      } else if (result.targets.every((t) => t.execution === "awaiting_webview")) {
        setSendInfo("Antre — worker belum masuk. Buka account view dan masuk; prompt antre berjalan otomatis, termasuk saat drawer tertutup.");
      } else if (result.targets.some((t) => t.execution === "injected")) {
        setSendInfo(`Terkirim ke ${result.targets.map((t) => `@${t.alias}`).join(", ")}.`);
      } else {
        setSendInfo("Antre — menunggu worker menyelesaikan prompt saat ini.");
      }
      await refresh();
    } catch (e) {
      setSendError(e instanceof Error ? e.message : String(e));
    } finally { setSending(false); }
  }

  async function addAccount() {
    setAddError(null);
    try {
      await createAccount({
        alias: addAlias, displayName: addName, driverId: addDriver,
        networkMode: addNetworkMode,
        tunnelProfileId: addNetworkMode === "tunnel" ? addProfileId || null : null,
      });
      setAddAlias(""); setAddName(""); setAddNetworkMode("direct");
      setAddProfileId(""); setAddOpen(false);
      await refresh();
    } catch (e) { setAddError(e instanceof Error ? e.message : String(e)); }
  }

  async function copyText(text: string, key: string) {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(key);
      setTimeout(() => setCopied((c) => (c === key ? null : c)), 2000);
    } catch { setCopied(null); }
  }

  async function selectThread(id: string) {
    setActiveThread(id); setView("chat"); setSearchResults(null);
    prevMessageIdsRef.current = null;
    try {
      await markThreadRead(id);
      const m = await listMessages(id);
      setMessages(m);
      setThreads(await listThreads());
    } catch { /* refresh loop will catch up */ }
  }

  async function newThread() {
    const title = window.prompt("Judul thread baru");
    if (!title?.trim()) return;
    try {
      const t = await createThread(title.trim());
      await refresh();
      await selectThread(t.id);
    } catch (e) { setSendError(e instanceof Error ? e.message : String(e)); }
  }

  async function renameThreadUi(id: string, current: string) {
    setThreadMenu(null);
    const title = window.prompt("Ganti judul thread", current);
    if (!title?.trim() || title.trim() === current) return;
    try { await renameThread(id, title.trim()); await refresh(); }
    catch (e) { setSendError(e instanceof Error ? e.message : String(e)); }
  }

  async function deleteThreadUi(id: string, title: string) {
    setThreadMenu(null);
    if (!window.confirm(`Hapus thread "${title}" beserta pesannya?`)) return;
    try {
      const ok = await deleteThread(id);
      if (!ok) { setSendError("Thread terakhir tidak bisa dihapus."); return; }
      const rest = await listThreads();
      setThreads(rest);
      if (activeThread === id && rest.length > 0) await selectThread(rest[0].id);
      else await refresh();
    } catch (e) { setSendError(e instanceof Error ? e.message : String(e)); }
  }

  async function runSearch() {
    if (!searchQuery.trim()) { setSearchResults(null); return; }
    try { setSearchResults(await searchMessages(activeThread, searchQuery.trim())); }
    catch (e) { setSendError(e instanceof Error ? e.message : String(e)); }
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

  const driverName = (id: string) => drivers.find((d) => d.id === id)?.name ?? id;

  // --- Gates -------------------------------------------------------------
  if (gate === "loading") {
    return (
      <div className="flex h-full items-center justify-center bg-canvas text-text-secondary">
        <div className="w-64 space-y-3"><SkeletonBlock height={20} /><SkeletonBlock height={48} /></div>
      </div>
    );
  }
  if (gate === "register") {
    return (
      <div className="flex h-full w-full bg-canvas text-text-primary">
        <RegisterScreen
          onDone={(p) => { setProfile(p); setGate("onboarding"); }}
          onLogin={() => setGate(profile?.has_profile ? "locked" : "register")} />
      </div>
    );
  }
  if (gate === "onboarding") {
    return (
      <div className="flex h-full w-full bg-canvas text-text-primary">
        <Onboarding drivers={drivers} hasWorkers={workers.length > 0}
          onPairing={() => { setGate("app"); setView("pairing"); }}
          onFinish={(p) => { setProfile(p); setGate("app"); setView("chat"); refresh().catch(() => undefined); }} />
      </div>
    );
  }
  if (gate === "locked" && profile) {
    return (
      <div className="flex h-full w-full bg-canvas text-text-primary">
        <LockScreen profile={profile} onUnlock={() => { lastActivityRef.current = Date.now(); setGate("app"); }} />
      </div>
    );
  }

  // --- Timeline rendering --------------------------------------------------
  let lastDay = "";
  const timeline = messages.map((m, i) => {
    const day = dayLabel(m.created_at);
    const showDay = day !== lastDay;
    lastDay = day;
    const prev = messages[i - 1];
    const grouped = prev != null && prev.direction === m.direction &&
      prev.sender_alias === m.sender_alias && dayLabel(prev.created_at) === day &&
      m.created_at - prev.created_at < 5 * 60_000;
    const outbound = m.direction === "outbound_user";
    const humanError = m.error_reason ? ERROR_HUMAN[m.error_reason] : null;
    return (
      <div key={m.id}>
        {showDay && (
          <div className="my-4 flex items-center gap-3" aria-label={day}>
            <span className="h-px flex-1 bg-border-subtle" />
            <span className="text-[12px] text-text-secondary">{day}</span>
            <span className="h-px flex-1 bg-border-subtle" />
          </div>
        )}
        <div className={`group flex gap-2.5 ${outbound ? "flex-row-reverse" : ""} ${grouped ? "mt-1" : "mt-4"}`}>
          {!outbound && (
            <div aria-hidden className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-elevated font-mono text-[11px] font-bold ${grouped ? "invisible" : ""}`}>
              {m.sender_alias.slice(0, 2).toUpperCase()}
            </div>
          )}
          <div className={`min-w-0 max-w-[75%] ${outbound ? "text-right" : ""}`}>
            {!grouped && (
              <p className="mb-1 text-[12px] text-text-secondary">
                <span className="font-mono font-medium text-text-primary">
                  {outbound ? (profile?.name ?? "Anda") : `@${m.sender_alias}`}
                </span>
                {m.target_directive ? ` · ${m.target_directive}` : ""} · {fmtTime(m.created_at)}
                {m.status === "queued" ? " · Antre" : ""}
                {m.status === "dispatched" ? " · Terkirim" : ""}
                {m.status === "failed" ? " · Gagal" : ""}
              </p>
            )}
            <div className={`inline-block rounded-lg border border-border-subtle p-3 text-left ${outbound ? "bg-elevated" : "bg-surface"}`}>
              <p className="whitespace-pre-wrap text-[14px] leading-relaxed">{m.content_text}</p>
              {(m.images ?? []).length > 0 && (
                <div className="mt-2 space-y-2">
                  {(m.images ?? []).map((src) => (
                    <img key={src.slice(0, 64)} src={src} alt="Gambar dari balasan AI"
                      className="max-h-96 w-auto max-w-full rounded-lg border border-border-subtle" loading="lazy" />
                  ))}
                </div>
              )}
              {m.extracted_urls.length > 0 && (
                <div className="mt-2 space-y-2">
                  {m.extracted_urls.map((u) => (
                    <div key={u.url} className="flex items-center gap-2 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5">
                      <span className="min-w-0 flex-1 truncate font-mono text-[12.5px]">{u.domain} — {u.url}</span>
                      <button type="button" aria-label={`Salin ${u.url}`} title="Salin URL"
                        onClick={() => copyText(u.url, u.url)} className="rounded p-1 text-text-secondary hover:bg-surface">
                        {copied === u.url ? <Check size={14} strokeWidth={1.5} /> : <Copy size={14} strokeWidth={1.5} />}
                      </button>
                      <button type="button" aria-label={`Buka ${u.url}`} title="Buka tautan"
                        onClick={() => openUrl(u.url).catch(() => undefined)}
                        className="rounded p-1 text-text-secondary hover:bg-surface">
                        <ExternalLink size={14} strokeWidth={1.5} />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
            <div className={`mt-1 flex items-center gap-2 ${outbound ? "flex-row-reverse" : ""}`}>
              {m.status === "completed" && outbound && (
                <span className="rounded-full bg-elevated px-2 py-0.5 text-[11px] text-status-emerald">Selesai</span>
              )}
              {m.error_reason && (
                <span className="text-[12px] text-status-rose">
                  {humanError ?? "Terjadi kesalahan."}
                  <details className="inline">
                    <summary className="ml-1 inline cursor-pointer text-text-secondary">Detail teknis</summary>
                    <span className="ml-1 font-mono text-[11px]">{m.error_reason}</span>
                  </details>
                </span>
              )}
              <button type="button" aria-label="Salin pesan" title="Salin pesan"
                onClick={() => copyText(m.content_text, m.id)}
                className="rounded p-1 text-text-secondary opacity-0 hover:bg-elevated group-hover:opacity-100">
                {copied === m.id ? <Check size={13} strokeWidth={1.5} /> : <Copy size={13} strokeWidth={1.5} />}
              </button>
            </div>
          </div>
        </div>
      </div>
    );
  });

  return (
    <div className="flex h-full w-full bg-canvas text-text-primary">
      {/* Rail 56px: views, theme, avatar (no gear — Pengaturan in profile menu). */}
      <nav className="relative flex w-14 shrink-0 flex-col items-center justify-between border-r border-border-subtle bg-surface py-3" aria-label="Primary">
        <div className="flex flex-col items-center gap-1">
          {RAIL_ITEMS.map(({ id, label, icon: Icon }) => (
            <button key={id} type="button" title={label} aria-label={label}
              aria-current={view === id ? "page" : undefined} onClick={() => setView(id)}
              className={`flex h-10 w-10 items-center justify-center rounded-lg ${view === id ? "bg-elevated text-accent" : "text-text-secondary hover:bg-elevated hover:text-text-primary"}`}>
              <Icon size={20} strokeWidth={1.5} />
            </button>
          ))}
        </div>
        <div className="flex flex-col items-center gap-1">
          <button type="button" title={`Tema: ${mode}`} aria-label={`Tema: ${mode}`} onClick={cycle}
            className="flex h-10 w-10 items-center justify-center rounded-lg text-text-secondary hover:bg-elevated hover:text-text-primary">
            {mode === "dark" ? <Moon size={20} strokeWidth={1.5} /> : <Sun size={20} strokeWidth={1.5} />}
          </button>
          <button type="button" title="Profil" aria-label="Profil" aria-haspopup="menu"
            aria-expanded={profileMenu} onClick={() => setProfileMenu((o) => !o)}
            className="flex h-9 w-9 items-center justify-center rounded-full bg-accent text-[12px] font-bold text-white">
            {initials}
          </button>
        </div>
        {profileMenu && (
          <div role="menu" className="absolute bottom-3 left-16 z-30 w-64 rounded-lg border border-border-subtle bg-surface p-2 shadow-lg">
            <div className="flex items-center gap-3 px-2 py-2">
              <div className="flex h-9 w-9 items-center justify-center rounded-full bg-accent text-[12px] font-bold text-white">{initials}</div>
              <div className="min-w-0">
                <p className="truncate text-[13px] font-semibold">{profile?.name}</p>
                <p className="truncate text-[12px] text-text-secondary">{profile?.email} · profil lokal</p>
              </div>
            </div>
            {[
              { label: "Profil", icon: User, run: () => setView("profile") },
              { label: "Pengaturan", icon: SettingsIcon, run: () => setView("settings") },
            ].map(({ label, icon: Icon, run }) => (
              <button key={label} type="button" role="menuitem"
                onClick={() => { setProfileMenu(false); run(); }}
                className="flex w-full items-center gap-2.5 rounded-lg px-2 py-2 text-left text-[13px] hover:bg-elevated">
                <Icon size={16} strokeWidth={1.5} /> {label}
              </button>
            ))}
            <button type="button" role="menuitem"
              onClick={() => { setProfileMenu(false); setGate("locked"); }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2 py-2 text-left text-[13px] text-status-rose hover:bg-elevated">
              <LogOut size={16} strokeWidth={1.5} /> Keluar
            </button>
          </div>
        )}
      </nav>

      {/* Sidebar 260px: Threads (own scroll, always visible) + Workers Pool capped. */}
      {sidebarOpen && (
        <aside className="flex min-h-0 w-[260px] shrink-0 flex-col overflow-x-hidden border-r border-border-subtle bg-surface">
          <div className="flex shrink-0 items-center justify-between border-b border-border-subtle px-3 py-2.5">
            <h2 className="text-[13px] font-semibold uppercase tracking-wide">Threads</h2>
            <span className="flex items-center gap-1">
              <button type="button" aria-label="Thread baru" title="Thread baru" onClick={newThread}
                className="rounded p-1 text-text-secondary hover:bg-elevated">
                <Plus size={16} strokeWidth={1.5} />
              </button>
              <button type="button" aria-label="Collapse sidebar" onClick={() => setSidebarOpen(false)}
                className="rounded p-1 text-text-secondary hover:bg-elevated">
                <PanelLeftClose size={16} strokeWidth={1.5} />
              </button>
            </span>
          </div>

          <div className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden px-2 py-2">
            {loading ? (
              <div className="space-y-2 px-1"><SkeletonRow width="80%" /><SkeletonRow width="60%" /></div>
            ) : (
              <ul className="space-y-0.5">
                {threads.map((t) => (
                  <li key={t.id} className="relative">
                    <button type="button" onClick={() => selectThread(t.id)}
                      className={`flex w-full min-w-0 items-center gap-2 rounded-lg px-2 py-2 text-left ${t.id === activeThread ? "bg-elevated" : "hover:bg-elevated"}`}>
                      <MessageSquare size={15} strokeWidth={1.5} className="shrink-0 text-text-secondary" />
                      <span className="min-w-0 flex-1">
                        <span className={`block truncate text-[13px] ${t.id === activeThread ? "font-semibold" : ""}`}>{t.title}</span>
                        {t.preview && (
                          <span className="block truncate text-[12px] text-text-secondary">{t.preview}</span>
                        )}
                      </span>
                      {(t.unread_count ?? 0) > 0 && t.id !== activeThread && (
                        <span className="shrink-0 rounded-full bg-accent px-1.5 py-0.5 text-[11px] font-semibold text-white">
                          {t.unread_count}
                        </span>
                      )}
                    </button>
                    <button type="button" aria-label={`Menu thread ${t.title}`}
                      onClick={() => setThreadMenu(threadMenu === t.id ? null : t.id)}
                      className="absolute right-1 top-1 rounded p-1 text-text-secondary opacity-0 hover:bg-surface focus:opacity-100">
                      <ChevronDown size={14} strokeWidth={1.5} />
                    </button>
                    {threadMenu === t.id && (
                      <div className="absolute right-1 top-8 z-20 w-44 rounded-lg border border-border-subtle bg-surface p-1 shadow-lg">
                        <button type="button" onClick={() => renameThreadUi(t.id, t.title)}
                          className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] hover:bg-elevated">
                          <Pencil size={14} strokeWidth={1.5} /> Ganti judul
                        </button>
                        <button type="button" onClick={() => deleteThreadUi(t.id, t.title)}
                          className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] text-status-rose hover:bg-elevated">
                          <Trash2 size={14} strokeWidth={1.5} /> Hapus thread
                        </button>
                      </div>
                    )}
                  </li>
                ))}
              </ul>
            )}
          </div>

          <div className="flex shrink-0 items-center justify-between border-t border-border-subtle px-3 py-2.5">
            <h2 className="text-[13px] font-semibold uppercase tracking-wide">Workers Pool</h2>
            <span className="flex items-center gap-1 text-[12px] text-text-secondary">
              {workers.length} akun
              <button type="button" aria-label="Add account" title="Add account"
                onClick={() => { setWorkersCollapsed(false); setAddOpen((o) => !o); }}
                className="rounded p-1 hover:bg-elevated"><Plus size={16} strokeWidth={1.5} /></button>
              <button type="button" aria-label={workersCollapsed ? "Bentangkan Workers Pool" : "Lipat Workers Pool"}
                aria-expanded={!workersCollapsed} onClick={() => setWorkersCollapsed((c) => !c)}
                className="rounded p-1 hover:bg-elevated">
                {workersCollapsed ? <ChevronUp size={16} strokeWidth={1.5} /> : <ChevronDown size={16} strokeWidth={1.5} />}
              </button>
            </span>
          </div>

          {!workersCollapsed && (
            <div className="max-h-[45%] shrink-0 overflow-y-auto overflow-x-hidden px-2 pb-3">
              {loading ? (
                <div className="space-y-2"><SkeletonBlock height={52} /><SkeletonBlock height={52} /></div>
              ) : workers.length === 0 ? (
                <p className="rounded-lg bg-elevated px-2 py-2 text-[13px] text-text-secondary">
                  Belum ada worker. Tambah akun untuk mengirim prompt — tidak ada akun demo.
                </p>
              ) : (
                <div className="space-y-2">
                  {workers.map((w) => {
                    const depth = queueDepthByWorker.get(w.id) ?? 0;
                    return (
                      <div key={w.id} className="rounded-lg border border-border-subtle px-2.5 py-2">
                        <button type="button" onClick={() => setDrawerWorkerId(w.id)} className="w-full min-w-0 text-left">
                          <span className="flex items-center justify-between gap-2">
                            <span className="truncate font-mono text-[12.5px] font-semibold">@{w.alias}</span>
                            <span className="shrink-0 truncate text-[12px] text-text-secondary">
                              {driverName(w.driver_id)} · {w.display_name || w.alias}
                            </span>
                          </span>
                          <span className="mt-1.5 flex flex-wrap items-center gap-1.5">
                            <span className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${w.network_mode === "tunnel" ? "bg-elevated text-status-amber" : "bg-elevated text-status-emerald"}`}>
                              {w.network_mode === "tunnel" ? "US Tunnel" : "Direct"}
                            </span>
                            <StatusPill status={w.status} />
                            {depth > 0 && <span className="text-[12px] text-text-secondary">{depth} antre</span>}
                            {w.health_status === "needs_calibration" && (
                              <span className="rounded-full bg-elevated px-2 py-0.5 text-[11px] font-semibold text-status-amber">
                                Perlu kalibrasi
                              </span>
                            )}
                          </span>
                        </button>
                        <span className="mt-2 flex gap-1.5">
                          <button type="button" onClick={() => setDrawerWorkerId(w.id)}
                            className="rounded-lg border border-border-subtle px-2.5 py-1 text-[12px] hover:bg-elevated">
                            Open View
                          </button>
                          <button type="button"
                            onClick={() => setWorkerStatus(w.id, w.status === "sleeping" ? "idle" : "sleeping")
                              .then(() => refresh()).catch((e) => setSendError(String(e)))}
                            className="rounded-lg border border-border-subtle px-2.5 py-1 text-[12px] hover:bg-elevated">
                            {w.status === "sleeping" ? "Wake" : "Sleep"}
                          </button>
                          {w.health_status === "needs_calibration" && (
                            <button type="button" onClick={() => setDrawerWorkerId(w.id)}
                              className="rounded-lg border border-status-amber/50 px-2.5 py-1 text-[12px] font-medium text-status-amber hover:bg-elevated">
                              Kalibrasi ulang
                            </button>
                          )}
                        </span>
                      </div>
                    );
                  })}
                </div>
              )}

              {addOpen && (
                <div className="mt-3 space-y-2 rounded-lg border border-border-subtle px-2 py-3">
                  <h3 className="text-[13px] font-semibold">Add account</h3>
                  <input type="text" value={addAlias} onChange={(e) => setAddAlias(e.target.value)}
                    placeholder="alias, e.g. claude_1" aria-label="Account alias"
                    className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none" />
                  <input type="text" value={addName} onChange={(e) => setAddName(e.target.value)}
                    placeholder="Display name (opsional — otomatis dari akun setelah masuk)" aria-label="Display name"
                    className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none" />
                  <select value={addDriver} onChange={(e) => setAddDriver(e.target.value)} aria-label="Site driver"
                    className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none">
                    {drivers.map((d) => <option key={d.id} value={d.id}>{d.name}</option>)}
                  </select>
                  <div className="flex gap-2">
                    <select value={addNetworkMode} onChange={(e) => setAddNetworkMode(e.target.value)}
                      aria-label="Network mode"
                      className="min-w-0 flex-1 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none">
                      <option value="direct">Direct</option>
                      <option value="tunnel">US Tunnel</option>
                    </select>
                    {addNetworkMode === "tunnel" && (
                      <select value={addProfileId} onChange={(e) => setAddProfileId(e.target.value)}
                        aria-label="Tunnel profile"
                        className="min-w-0 flex-1 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none">
                        <option value="">Pick a tunnel profile</option>
                        {tunnelProfiles.map((p) => (
                          <option key={p.id} value={p.id}>{p.name}{p.secret_state === "missing" ? " (no secret)" : ""}</option>
                        ))}
                      </select>
                    )}
                  </div>
                  {addError && <p className="text-[13px] text-status-rose">{addError}</p>}
                  <button type="button" onClick={addAccount}
                    className="w-full rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white">
                    Add account
                  </button>
                  <p className="text-[12px] leading-relaxed text-text-secondary">
                    Setelah ditambah, buka account view untuk masuk dengan akun provider Anda sendiri.
                    Display name kosong akan terisi otomatis dari nama agent di akun setelah masuk.
                    Sesi tiap akun terisolasi; akun lama dari sebelum perbaikan isolasi perlu masuk
                    ulang satu kali per akun.
                  </p>
                </div>
              )}
            </div>
          )}
        </aside>
      )}

      <main className={`relative flex min-w-0 flex-1 flex-col ${sidebarOpen ? "" : "pl-14"}`}>
        {!sidebarOpen && (
          <button type="button" aria-label="Expand sidebar" onClick={() => setSidebarOpen(true)}
            className="absolute left-3 top-3 z-10 rounded-lg border border-border-subtle bg-surface p-1.5 text-text-secondary hover:bg-elevated">
            <PanelLeftOpen size={16} strokeWidth={1.5} />
          </button>
        )}

        {view === "chat" ? (
          <>
            <header className="flex flex-wrap items-center gap-3 border-b border-border-subtle bg-surface px-4 py-3">
              <div className="min-w-0 flex-1">
                <h1 className="truncate text-[18px] font-semibold">{activeThreadTitle}</h1>
                <p className="text-[12px] text-text-secondary">
                  {loading ? "Memuat worker…" : `${readyCount} Ready · ${workers.length} workers${openQueue > 0 ? ` · ${openQueue} antre` : ""}`}
                </p>
              </div>
              <span className={`rounded-full px-2.5 py-0.5 text-[12px] font-medium ${readyCount > 0 ? "bg-elevated text-status-emerald" : "bg-elevated text-text-secondary"}`}>
                {readyCount} Ready
              </span>
              {openQueue > 0 && (
                <span className="rounded-full bg-elevated px-2.5 py-0.5 text-[12px] text-status-amber">{openQueue} antre</span>
              )}
              <button type="button" aria-label="Cari pesan di thread" title="Cari pesan"
                onClick={() => setSearchOpen((o) => !o)}
                className="rounded-lg border border-border-subtle p-2 text-text-secondary hover:bg-elevated">
                <Search size={16} strokeWidth={1.5} />
              </button>
              <button type="button" onClick={() => setPaletteOpen(true)}
                className="hidden items-center gap-2 rounded-lg border border-border-subtle bg-elevated px-3 py-1.5 text-[13px] text-text-secondary md:flex">
                Cari thread / worker…
                <kbd className="rounded border border-border-subtle bg-surface px-1.5 font-mono text-[11px]">Ctrl K</kbd>
              </button>
            </header>

            {searchOpen && (
              <div className="border-b border-border-subtle bg-surface px-4 py-2">
                <div className="mx-auto flex w-full max-w-[760px] gap-2">
                  <input value={searchQuery} onChange={(e) => setSearchQuery(e.target.value)}
                    onKeyDown={(e) => { if (e.key === "Enter") runSearch(); }}
                    placeholder="Cari pesan di thread ini…" aria-label="Cari pesan di thread ini"
                    className="min-w-0 flex-1 rounded-lg border border-border-subtle bg-elevated px-3 py-2 text-[13px] outline-none" />
                  <button type="button" onClick={runSearch}
                    className="rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white">Cari</button>
                  {searchResults && (
                    <button type="button" onClick={() => { setSearchResults(null); setSearchQuery(""); }}
                      className="rounded-lg border border-border-subtle px-3 py-2 text-[13px]">Tutup hasil</button>
                  )}
                </div>
                {searchResults && (
                  <div className="mx-auto mt-2 w-full max-w-[760px] space-y-1">
                    <p className="text-[12px] text-text-secondary">{searchResults.length} hasil</p>
                    {searchResults.map((m) => (
                      <p key={m.id} className="truncate rounded-lg bg-elevated px-3 py-1.5 text-[13px]">
                        <span className="font-mono text-[12px]">{m.direction === "outbound_user" ? "Anda" : `@${m.sender_alias}`}</span>
                        {" · "}{fmtTime(m.created_at)}{" — "}{m.content_text}
                      </p>
                    ))}
                  </div>
                )}
              </div>
            )}

            <div className="relative flex min-h-0 flex-1 flex-col">
              <div ref={timelineRef}
                onScroll={(e) => {
                  const el = e.currentTarget;
                  const near = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
                  nearBottomRef.current = near;
                  if (near) setNewReplyCount(0);
                }}
                className="flex-1 overflow-y-auto px-4 py-4">
                <div className="mx-auto w-full max-w-[760px]">
                  {loading ? (
                    <div className="space-y-3">
                      <SkeletonBlock height={72} /><SkeletonBlock height={48} /><SkeletonBlock height={72} />
                    </div>
                  ) : error ? (
                    <div className="rounded-lg border border-status-rose/40 bg-surface p-4">
                      <p className="font-medium text-status-rose">Tidak bisa memuat dari backend Tauri</p>
                      <p className="mt-1 font-mono text-[12.5px] text-text-secondary">{error}</p>
                      <p className="mt-2 text-[13px] text-text-secondary">
                        Jalankan shell ini di dalam aplikasi Tauri. Health:{" "}
                        {health ? (health.ok ? "database ok" : "database check failed") : "unknown"}.
                      </p>
                    </div>
                  ) : messages.length === 0 ? (
                    <div className="rounded-lg border border-border-subtle bg-surface p-4">
                      <p className="font-medium">Belum ada pesan</p>
                      <p className="mt-1 text-[13px] text-text-secondary">
                        {workers.length === 0
                          ? "Tambah akun di Workers Pool dulu, lalu kirim prompt seperti @claude_1 halo. Balasan hanya dari akun asli yang sudah masuk."
                          : "Kirim prompt di bawah, mulai dengan @alias, @auto, atau @all."}
                      </p>
                      {health && (
                        <p className="mt-3 font-mono text-[12.5px] text-text-secondary">
                          RelayDesk {health.version} · database ok · {health.db_path}
                        </p>
                      )}
                    </div>
                  ) : timeline}
                </div>
              </div>
              {newReplyCount > 0 && (
                <button type="button" onClick={() => scrollTimelineToBottom()}
                  className="absolute bottom-4 left-1/2 z-10 flex -translate-x-1/2 items-center gap-1.5 rounded-full bg-accent px-3.5 py-1.5 text-[13px] font-medium text-white shadow-lg hover:opacity-90">
                  <ArrowDown size={14} strokeWidth={1.5} />
                  {newReplyCount} balasan baru
                </button>
              )}
            </div>

            <div className="border-t border-border-subtle bg-surface px-4 py-3">
              <div className="mx-auto w-full max-w-[760px]">
                <div className="mb-2 flex flex-wrap gap-1.5">
                  {["auto", "all", ...workers.map((w) => w.alias)].map((name) => {
                    const w = workers.find((x) => x.alias === name);
                    return (
                      <button key={name} type="button" onClick={() => insertChip(name)}
                        className="flex items-center gap-1.5 rounded-full border border-border-subtle bg-elevated px-2.5 py-0.5 font-mono text-[12.5px] text-text-secondary hover:text-text-primary">
                        {w && <span aria-hidden className={`h-1.5 w-1.5 rounded-full ${w.status === "idle" ? "bg-status-emerald" : w.status === "busy" ? "bg-status-amber" : "bg-status-rose"}`} />}
                        @{name}
                      </button>
                    );
                  })}
                </div>
                <div className="relative">
                  {mentionCandidates.length > 0 && (
                    <div className="absolute bottom-full left-0 z-10 mb-1 w-64 overflow-hidden rounded-lg border border-border-subtle bg-surface shadow-lg">
                      {mentionCandidates.map((name) => (
                        <button key={name} type="button"
                          onMouseDown={(e) => { e.preventDefault(); insertMention(name); }}
                          className="block w-full px-3 py-2 text-left font-mono text-[12.5px] hover:bg-elevated">
                          @{name}
                        </button>
                      ))}
                    </div>
                  )}
                  <div className="flex items-end gap-2 rounded-lg border border-border-subtle bg-elevated px-3 py-2">
                    <textarea ref={composerRef} value={composer} rows={1}
                      onChange={(e) => { setComposer(e.target.value); setSendError(null); setSendInfo(null); }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(); }
                      }}
                      placeholder="Ketik @ untuk memilih worker, lalu tulis prompt…"
                      aria-label="Message composer" disabled={sending}
                      className="max-h-36 min-w-0 flex-1 resize-none bg-transparent text-[14px] outline-none placeholder:text-text-secondary" />
                    <button type="button" onClick={send} disabled={sending || composer.trim() === ""}
                      aria-label="Send"
                      className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-accent text-white disabled:opacity-50">
                      <Send size={16} strokeWidth={1.5} />
                    </button>
                  </div>
                </div>
                <div className="mt-1.5 flex flex-wrap justify-between gap-2 text-[12px] text-text-secondary">
                  <span>
                    <kbd className="rounded border border-border-subtle bg-elevated px-1 font-mono text-[11px]">Enter</kbd> kirim ·{" "}
                    <kbd className="rounded border border-border-subtle bg-elevated px-1 font-mono text-[11px]">Shift+Enter</kbd> baris baru ·
                    Routing: 1 worker = 1 prompt.
                  </span>
                  <span>{composer.length} karakter · antrean total {openQueue}</span>
                </div>
                {sendError && <p className="mt-2 text-[13px] text-status-rose">{sendError}</p>}
                {sendInfo && <p className="mt-2 text-[13px] text-text-secondary">{sendInfo}</p>}
                {workers.length === 0 && (
                  <p className="mt-2 text-[13px] text-text-secondary">
                    Belum ada worker — tambah akun di Workers Pool untuk mengirim prompt.
                  </p>
                )}
              </div>
            </div>
          </>
        ) : view === "browser" ? <BrowserView />
        : view === "pairing" ? <PairingView />
        : view === "tunnel" ? <TunnelView />
        : view === "profile" && profile ? (
          <ProfileViewPage profile={profile} onProfile={setProfile}
            onSettings={() => setView("settings")} onLock={() => setGate("locked")} />
        ) : profile ? (
          <SettingsView health={health} drivers={drivers} profile={profile}
            theme={mode} onTheme={setMode} onProfile={setProfile}
            onDriversChanged={() => listSiteDrivers().then(setDrivers).catch(() => undefined)}
            onShortcuts={() => setShortcutsOpen(true)}
            onLockNow={() => setGate("locked")} />
        ) : null}

        {toast && (
          <button type="button" onClick={() => { setToast(null); setView("chat"); scrollTimelineToBottom(); }}
            className="absolute bottom-24 right-4 z-30 flex items-center gap-2 rounded-lg border border-border-subtle bg-surface px-3.5 py-2.5 text-[13px] font-medium shadow-lg">
            <Bell size={15} strokeWidth={1.5} /> {toast}
          </button>
        )}

        {drawerWorker && (
          <AccountDrawer worker={drawerWorker} drivers={drivers} queue={queue}
            onClose={() => setDrawerWorkerId(null)} onChanged={refresh} />
        )}
        {paletteOpen && <CommandPalette actions={paletteActions} onClose={() => setPaletteOpen(false)} />}
        {shortcutsOpen && <ShortcutsModal onClose={() => setShortcutsOpen(false)} />}
      </main>
    </div>
  );
}
