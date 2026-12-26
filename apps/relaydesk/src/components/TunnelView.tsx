// Tunnel Manager view — M3 (DESIGN.md §2.2–2.4, §5.4).
// Profile list with start/stop, per-worker routing pills (Direct /
// US Tunnel), kill-switch indicator, geo-guard status, Smart
// Auto-Bypass rules. Emoji-free; Lucide icons at 1.5px stroke.
// DESIGN.md tokens only.
//
// Honest by construction: wireproxy presence, keychain availability
// and the exit country come from the backend on every refresh. A
// profile without a stored secret cannot start, and the UI says why
// instead of showing a fake "connected" state.
import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  FileUp,
  Globe,
  KeyRound,
  Network,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Square,
  Trash2,
  Zap,
} from "lucide-react";
import {
  addBypassDomain,
  createTunnelProfile,
  deleteTunnelProfile,
  geoGuardStatus,
  listBypassDomains,
  listTunnelProfiles,
  listWorkerRouting,
  recheckTunnelEnvironment,
  removeBypassDomain,
  resetKillSwitch,
  setAppSetting,
  setDefaultTunnelProfile,
  setWorkerRouting,
  startTunnel,
  stopTunnel,
  tripKillSwitch,
  tunnelStatus,
  type BypassDomain,
  type GeoGuardView,
  type TunnelProfile,
  type TunnelStatus,
  type WorkerRouting,
} from "../lib/api";
import { SkeletonBlock, SkeletonRow } from "./Skeleton";

function formatTime(ms: number): string {
  return new Date(ms).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}



type ConfSummary = { fileName: string; endpoint: string; address: string; dns: string | null };

// Parse only the non-secret structure of a WireGuard .conf for display.
// Keys are checked for presence only and never shown or logged.
function parseWireGuardConf(text: string): { endpoint: string; address: string; dns: string | null } | null {
  const get = (section: string, key: string) => {
    const m = text.match(new RegExp(`\\[${section}\\][\\s\\S]*?(?:^|\\n)\\s*${key}\\s*=\\s*(.+)`, "i"));
    return m ? m[1].trim() : null;
  };
  if (!get("Interface", "PrivateKey") || !get("Peer", "PublicKey")) return null;
  const endpoint = get("Peer", "Endpoint");
  const address = get("Interface", "Address");
  if (!endpoint || !address) return null;
  return { endpoint, address, dns: get("Interface", "DNS") };
}

function nameFromFile(fileName: string): string {
  return fileName.replace(/\.conf$/i, "").replace(/^wireguard[_-]?conf[_-]?/i, "");
}

function countryFromName(name: string): string | null {
  const m = name.toUpperCase().match(/(?:^|[-_ ])([A-Z]{2})(?:[-_ ]|$)/);
  return m ? m[1] : null;
}

function CheckItem({ ok, label, hint }: { ok: boolean; label: string; hint: string }) {
  return (
    <li className="flex items-start gap-2 text-[13px]">
      {ok
        ? <Check size={15} strokeWidth={1.5} className="mt-0.5 shrink-0 text-status-emerald" />
        : <AlertTriangle size={15} strokeWidth={1.5} className="mt-0.5 shrink-0 text-status-amber" />}
      <span className="text-text-secondary">
        <span className="font-medium text-text-primary">{label}</span> — {hint}
      </span>
    </li>
  );
}

function ProfileStatusPill({ status }: { status: TunnelProfile["status"] }) {
  const map = {
    connected: { dot: "bg-status-emerald", label: "Connected" },
    connecting: { dot: "bg-status-amber", label: "Connecting" },
    error: { dot: "bg-status-rose", label: "Error" },
    disconnected: { dot: "bg-status-sky", label: "Disconnected" },
  } as const;
  const { dot, label } = map[status];
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full border border-border-subtle px-2 py-0.5 text-[12px] text-text-secondary">
      <span className={`h-1.5 w-1.5 rounded-full ${dot}`} />
      {label}
    </span>
  );
}

function KillSwitchBadge({ status }: { status: TunnelStatus }) {
  if (status.kill_switch === "triggered") {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-status-rose/40 px-2 py-0.5 text-[12px] font-medium text-status-rose">
        <ShieldAlert size={13} strokeWidth={1.5} />
        Kill switch tripped{status.kill_reason ? ` — ${status.kill_reason}` : ""}
      </span>
    );
  }
  if (status.kill_switch === "armed") {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-status-amber/40 px-2 py-0.5 text-[12px] font-medium text-status-amber">
        <ShieldCheck size={13} strokeWidth={1.5} />
        Kill switch armed — tunnel traffic protected
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full border border-border-subtle px-2 py-0.5 text-[12px] text-text-secondary">
      <Shield size={13} strokeWidth={1.5} />
      Kill switch disarmed — no tunnel running
    </span>
  );
}

export default function TunnelView() {
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<TunnelStatus | null>(null);
  const [profiles, setProfiles] = useState<TunnelProfile[]>([]);
  const [routing, setRouting] = useState<WorkerRouting[]>([]);
  const [domains, setDomains] = useState<BypassDomain[]>([]);
  const [guards, setGuards] = useState<Record<string, GeoGuardView>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [formName, setFormName] = useState("");
  const [formProtocol, setFormProtocol] = useState("wireguard");
  const [formConfig, setFormConfig] = useState("");
  const [formPort, setFormPort] = useState("25344");
  const [formCountry, setFormCountry] = useState("US");
  const [formDefault, setFormDefault] = useState(false);
  const [manualOpen, setManualOpen] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [confSummary, setConfSummary] = useState<ConfSummary | null>(null);
  const [fileError, setFileError] = useState<string | null>(null);
  const [bypassDomain, setBypassDomain] = useState("");
  const [bypassSubs, setBypassSubs] = useState(true);
  const [bypassProfile, setBypassProfile] = useState("");

  const refresh = useCallback(async () => {
    const [s, p, r, d] = await Promise.all([
      tunnelStatus(),
      listTunnelProfiles(),
      listWorkerRouting(),
      listBypassDomains(),
    ]);
    setStatus(s);
    setProfiles(p);
    setRouting(r);
    setDomains(d);
    const guardEntries = await Promise.all(
      r.map(async (w) => [w.account_id, await geoGuardStatus(w.account_id)] as const),
    );
    setGuards(Object.fromEntries(guardEntries));
  }, []);

  useEffect(() => {
    let cancelled = false;
    refresh()
      .then(() => {
        if (!cancelled) setLoading(false);
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : String(e));
        setLoading(false);
      });
    const timer = setInterval(() => {
      refresh().catch(() => undefined);
    }, 3000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [refresh]);

  async function runAction(key: string, fn: () => Promise<unknown>) {
    setBusy(key);
    setActionError(null);
    try {
      await fn();
      await refresh();
    } catch (e: unknown) {
      setActionError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  }

  async function createProfile() {
    const port = Number.parseInt(formPort, 10);
    if (!Number.isInteger(port)) {
      setActionError("Local SOCKS port must be a number, 1024–65535.");
      return;
    }
    await runAction("create", async () => {
      await createTunnelProfile({
        name: formName,
        protocol: formProtocol,
        configText: formConfig,
        localSocksPort: port,
        expectedCountry: formCountry.toUpperCase(),
        isDefaultUs: formDefault,
      });
      setFormName("");
      setFormConfig("");
      setFormPort("25344");
      setFormCountry("US");
      setFormDefault(false);
      setConfSummary(null);
      setFileError(null);
      setManualOpen(false);
      setCreateOpen(false);
    });
  }


  async function handleConfFile(file: File) {
    setFileError(null);
    const text = await file.text();
    const parsed = parseWireGuardConf(text);
    if (!parsed) {
      setConfSummary(null);
      setFileError("File ini bukan konfigurasi WireGuard yang valid — harus ada [Interface] PrivateKey/Address dan [Peer] PublicKey/Endpoint. Unduh ulang .conf dari Proton lalu coba lagi.");
      return;
    }
    const name = nameFromFile(file.name);
    const country = countryFromName(name) ?? countryFromName(file.name);
    setFormConfig(text);
    setFormProtocol("wireguard");
    setFormName(name);
    if (country) {
      setFormCountry(country);
      setFormDefault(country === "US");
    }
    setConfSummary({ fileName: file.name, ...parsed });
  }

  async function changeRouting(
    worker: WorkerRouting,
    patch: Partial<WorkerRouting>,
  ) {
    const next = { ...worker, ...patch };
    await runAction(`route-${worker.account_id}`, async () => {
      await setWorkerRouting({
        accountId: worker.account_id,
        networkMode: next.network_mode,
        tunnelProfileId:
          next.network_mode === "tunnel" ? next.tunnel_profile_id : null,
        requireUsExit: next.require_us_exit,
        blockHeavyMedia: next.block_heavy_media,
      });
    });
  }

  const profileName = (id: string | null) =>
    profiles.find((p) => p.id === id)?.name ?? "—";
  const activeProfileId = status?.session?.profile_id ?? null;

  return (
    <div className="flex-1 overflow-y-auto px-4 py-4">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-[18px] font-semibold">Tunnel Manager</h1>
          <p className="mt-0.5 text-[13px] text-text-secondary">
            Split-tunnel SOCKS5 loopback, per-worker routing, fail-closed
            kill switch, and Smart Auto-Bypass.
          </p>
        </div>
        {status && <KillSwitchBadge status={status} />}
      </header>

      {loading ? (
        <div className="mt-4 space-y-3">
          <SkeletonBlock height={96} />
          <SkeletonBlock height={120} />
          <SkeletonRow width="60%" />
        </div>
      ) : error ? (
        <div className="mt-4 rounded-lg border border-status-rose/40 bg-surface p-4">
          <p className="font-medium text-status-rose">
            Could not load tunnel state
          </p>
          <p className="mt-1 font-mono text-[12.5px] text-text-secondary">
            {error}
          </p>
        </div>
      ) : (
        <>

          {/* Panduan setup — langkah demi langkah, status live. */}
          <section className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-[13px] font-semibold">Panduan setup tunnel</h2>
              <button type="button" disabled={busy !== null}
                onClick={() => runAction("recheck", async () => setStatus(await recheckTunnelEnvironment()))}
                className="inline-flex items-center gap-1.5 rounded-lg border border-border-subtle px-2.5 py-1 text-[13px] text-text-secondary hover:bg-elevated disabled:opacity-50">
                <RefreshCw size={14} strokeWidth={1.5} /> Periksa ulang
              </button>
            </div>
            <ul className="mt-3 space-y-1.5">
              <CheckItem ok={(status?.wireproxy === "bundled" || status?.wireproxy === "installed")} label="wireproxy siap"
                hint={status?.wireproxy === "bundled" ? "terbundel di dalam aplikasi — tidak perlu install apa pun." : status?.wireproxy === "installed" ? "binary ditemukan di PATH (fallback)." : "belum ditemukan — build resmi membundelnya; untuk build dev ikuti catatan fallback Langkah 1, lalu Periksa ulang."} />
              <CheckItem ok={status?.secret_store === "local_encrypted_file"} label="Penyimpanan secret siap"
                hint="secret profil tersimpan terenkripsi lokal (AES-256-GCM, kunci master file 0600 di folder data aplikasi) — bukan OS Keychain." />
              <CheckItem ok={profiles.some((pr) => pr.secret_state === "stored")} label="Profil dengan secret tersimpan"
                hint={profiles.some((pr) => pr.secret_state === "stored") ? "ada profil siap start." : "belum ada — upload .conf di Langkah 2 (profil lama tanpa secret harus dibuat ulang)."} />
              <CheckItem ok={!!status?.session} label="Tunnel berjalan"
                hint={status?.session ? `${status.session.profile_name} aktif.` : "belum ada sesi aktif — start dari daftar profil."} />
              <CheckItem ok={!!status?.session?.exit_country} label="Negara exit terverifikasi"
                hint={status?.session?.exit_country ? `exit teramati ${status.session.exit_country}.` : "belum teramati; worker yang mewajibkan exit US diblokir (fail-closed) sampai terverifikasi."} />
            </ul>
            <p className="mt-3 text-[13px] text-text-secondary">
              wireproxy terbundel di aplikasi — tidak perlu install apa pun.
            </p>
            <label className="mt-3 flex items-start gap-2 text-[13px] text-text-secondary">
              <input type="checkbox" className="mt-0.5"
                checked={status?.auto_connect ?? true}
                onChange={(e) => runAction("auto-connect", async () => {
                  await setAppSetting("tunnel_auto_connect", e.target.checked ? "1" : "0");
                })} />
              <span>
                <span className="font-medium text-text-primary">Auto-connect saat aplikasi dibuka</span>
                {" "}— profil default dengan secret tersimpan dimulai otomatis di latar belakang.
                {status?.auto_connect_error && (
                  <span className="mt-1 block text-status-rose">
                    Auto-connect terakhir gagal: {status.auto_connect_error}
                  </span>
                )}
              </span>
            </label>
            <ol className="mt-3 list-decimal space-y-3 pl-5 text-[13px] leading-relaxed text-text-secondary">
              <li>
                <span className="font-medium text-text-primary">Ambil file .conf dari Proton VPN Free.</span>{" "}
                Buat akun gratis di <span className="font-mono text-[12.5px]">proton.me</span>, login ke
                <span className="font-mono text-[12.5px]"> account.protonvpn.com</span> → Downloads → WireGuard configuration,
                lalu <span className="font-medium text-text-primary">pilih manual server Free US (US-FREE#…)</span> —
                jangan terima rekomendasi otomatisnya — supaya exit terkunci ke US. Klik Create, lalu Download file .conf.
                Catatan: akun Free hanya 1 koneksi; PrivateKey di dalam .conf perlakukan seperti password, jangan
                dibagikan; daftar server Free bisa berotasi, generate ulang bila endpoint mati. Windscribe Free tidak
                bisa membuat config WireGuard (khusus berbayar).
              </li>
              <li>
                <span className="font-medium text-text-primary">Upload .conf di bawah.</span>{" "}
                Klik New profile, pilih atau seret file .conf — nama profil, negara, dan ringkasannya terisi
                otomatis. Periksa nama/negara/port (default 25344), lalu Create profile. Secret tersimpan
                terenkripsi lokal, bukan plaintext. Input manual tersedia bila Anda lebih suka menempel teks.
              </li>
              <li>
                <span className="font-medium text-text-primary">Start dan verifikasi exit US.</span>{" "}
                Dengan auto-connect aktif (default), profil default mulai sendiri saat aplikasi dibuka; atau klik Start pada profil. Tunggu checklist negara exit terverifikasi US. Bila exit teramati
                bukan US, tunnel dihentikan (fail-closed) — periksa server pada .conf Anda.
              </li>
              <li>
                <span className="font-medium text-text-primary">Arahkan worker, kirim prompt tes.</span>{" "}
                Di Per-worker routing ubah worker ke US Tunnel dan pilih profilnya, atau pakai Smart
                Auto-Bypass untuk domain tertentu. Kill switch: bila tunnel mati di tengah, dispatch worker
                tunnel diblokir sampai di-reset — traffic tidak pernah bocor ke Direct.
              </li>
            </ol>
            <div className="mt-4 rounded-lg bg-elevated px-3 py-2 text-[12px] leading-relaxed text-text-secondary">
              <span className="font-medium text-text-primary">Troubleshooting:</span>{" "}
              negara exit tidak cocok → .conf menunjuk server negara lain, generate ulang dari server US-FREE.
              Port bentrok → ganti port profil (1024–65535). Profil lama tanpa secret → hapus dan buat ulang.
              Endpoint mati → unduh .conf baru dari Proton.
            </div>
            <p className="mt-3 text-[12px] leading-relaxed text-text-secondary">
              wireproxy © Tsz Fung Wong dan kontributor wireproxy
              (github.com/windtf/wireproxy), dipakai di bawah lisensi ISC-nya;
              binary terbundel diambil dari rilis resmi dan diverifikasi
              checksum SHA-256 saat build.
            </p>
          </section>

          {/* Environment — what this machine can actually do. */}
          <section className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
            <h2 className="text-[13px] font-semibold">Environment</h2>
            <ul className="mt-2 space-y-1.5 text-[13px] text-text-secondary">
              <li className="flex items-center gap-2">
                <Network size={15} strokeWidth={1.5} />
                wireproxy:{" "}
                {status?.wireproxy === "bundled" ? (
                  <span className="text-status-emerald">terbundel di aplikasi</span>
                ) : status?.wireproxy === "installed" ? (
                  <span className="text-status-emerald">installed (PATH)</span>
                ) : (
                  <span className="text-status-rose">
                    tidak ditemukan — klik Periksa ulang; build resmi membundelnya
                  </span>
                )}
              </li>
              <li className="flex items-center gap-2">
                <KeyRound size={15} strokeWidth={1.5} />
                Penyimpanan secret:{" "}
                <span className="text-status-emerald">
                  terenkripsi lokal (AES-256-GCM) — bukan OS Keychain
                </span>
              </li>
              <li className="flex items-center gap-2">
                <Globe size={15} strokeWidth={1.5} />
                Smart Auto-Bypass proxy:{" "}
                {status?.smart_port != null ? (
                  <span className="font-mono text-[12.5px]">
                    127.0.0.1:{status.smart_port} ·{" "}
                    {status.smart_proxy_up ? "listening" : "down"}
                  </span>
                ) : (
                  <span className="text-status-rose">not listening</span>
                )}
              </li>
            </ul>
            <p className="mt-2 text-[12px] leading-relaxed text-text-secondary">
              Tunnel nyata butuh konfigurasi WireGuard Anda sendiri; binary
              wireproxy terbundel di build resmi. Tidak ada koneksi palsu di sini: profil tanpa secret
              tersimpan tidak bisa start, dan tunnel yang negara exit-nya tidak
              terverifikasi memblokir dispatch geo-locked.
            </p>
            <div className="mt-3 flex flex-wrap gap-2">
              {status?.kill_switch === "triggered" && (
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() =>
                    runAction("reset-ks", () => resetKillSwitch())
                  }
                  className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white disabled:opacity-50"
                >
                  <RotateCcw size={15} strokeWidth={1.5} />
                  Reset kill switch
                </button>
              )}
              <button
                type="button"
                disabled={busy !== null || status?.kill_switch === "triggered"}
                onClick={() =>
                  runAction("trip-ks", () =>
                    tripKillSwitch("tripped manually from the Tunnel view"),
                  )
                }
                className="inline-flex items-center gap-1.5 rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] text-text-secondary hover:bg-elevated disabled:opacity-50"
              >
                <Zap size={15} strokeWidth={1.5} />
                Trip kill switch (test)
              </button>
            </div>
          </section>

          {/* Active session. */}
          {status?.session && (
            <section className="mt-4 rounded-lg border border-status-emerald/40 bg-surface p-4">
              <h2 className="text-[13px] font-semibold">Active tunnel</h2>
              <p className="mt-2 text-[13px] text-text-secondary">
                <span className="font-medium text-text-primary">
                  {status.session.profile_name}
                </span>{" "}
                · SOCKS5 127.0.0.1:{status.session.socks_port} · exit
                country{" "}
                {status.session.exit_country ?? (
                  <span className="text-status-amber">
                    unknown — geo-locked dispatch is blocked
                  </span>
                )}{" "}
                · started {formatTime(status.session.started_at_ms)}
              </p>
              <button
                type="button"
                disabled={busy !== null}
                onClick={() => runAction("stop", () => stopTunnel())}
                className="mt-3 inline-flex items-center gap-1.5 rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] text-text-secondary hover:bg-elevated disabled:opacity-50"
              >
                <Square size={15} strokeWidth={1.5} />
                Stop tunnel
              </button>
            </section>
          )}

          {actionError && (
            <p className="mt-4 rounded-lg border border-status-rose/40 bg-surface px-3 py-2 text-[13px] text-status-rose">
              {actionError}
            </p>
          )}

          {/* Profiles. */}
          <section className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
            <div className="flex items-center justify-between">
              <h2 className="text-[13px] font-semibold">Tunnel profiles</h2>
              <button
                type="button"
                onClick={() => setCreateOpen((o) => !o)}
                className="inline-flex items-center gap-1.5 rounded-lg border border-border-subtle px-2.5 py-1 text-[13px] text-text-secondary hover:bg-elevated"
              >
                <Plus size={15} strokeWidth={1.5} />
                New profile
              </button>
            </div>

            {createOpen && (
              <div className="mt-3 space-y-2 rounded-lg border border-border-subtle p-3">
                <label
                  onDragOver={(e) => { e.preventDefault(); setDragOver(true); }}
                  onDragLeave={() => setDragOver(false)}
                  onDrop={(e) => { e.preventDefault(); setDragOver(false); const f = e.dataTransfer.files[0]; if (f) void handleConfFile(f); }}
                  className={`flex cursor-pointer flex-col items-center gap-1 rounded-lg border border-dashed px-3 py-5 text-center ${dragOver ? "border-accent bg-elevated" : "border-border-subtle hover:bg-elevated"}`}
                >
                  <FileUp size={20} strokeWidth={1.5} className="text-text-secondary" />
                  <span className="text-[13px] font-medium">Upload file .conf WireGuard</span>
                  <span className="text-[12px] text-text-secondary">Klik untuk memilih, atau seret file ke sini. File dibaca lokal, tidak diunggah ke mana pun.</span>
                  <input type="file" accept=".conf,text/plain" className="hidden" aria-label="Upload file .conf"
                    onChange={(e) => { const f = e.target.files?.[0]; if (f) void handleConfFile(f); e.target.value = ""; }} />
                </label>
                {fileError && <p className="rounded-lg border border-status-rose/40 px-3 py-2 text-[13px] text-status-rose">{fileError}</p>}
                {confSummary && (
                  <p className="rounded-lg bg-elevated px-3 py-2 font-mono text-[12.5px] text-text-secondary">
                    {confSummary.fileName} · endpoint {confSummary.endpoint} · address {confSummary.address}
                    {confSummary.dns ? ` · DNS ${confSummary.dns}` : ""}
                  </p>
                )}
                <input type="text" value={formName} onChange={(e) => setFormName(e.target.value)}
                  placeholder="Nama profil, mis. US-FREE-113" aria-label="Nama profil"
                  className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none placeholder:text-text-secondary" />
                <div className="flex gap-2">
                  <input type="text" value={formPort} onChange={(e) => setFormPort(e.target.value)}
                    placeholder="Port SOCKS" aria-label="Port SOCKS lokal"
                    className="w-32 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 font-mono text-[12.5px] outline-none" />
                  <input type="text" value={formCountry} onChange={(e) => { setFormCountry(e.target.value); setFormDefault(e.target.value.toUpperCase() === "US"); }}
                    placeholder="US" aria-label="Negara diharapkan"
                    className="w-20 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 font-mono text-[12.5px] outline-none" />
                  <label className="flex items-center gap-2 text-[13px] text-text-secondary">
                    <input type="checkbox" checked={formDefault} onChange={(e) => setFormDefault(e.target.checked)} />
                    Default US tunnel
                  </label>
                </div>
                <button type="button" onClick={() => setManualOpen((o) => !o)}
                  className="inline-flex items-center gap-1 text-[13px] text-text-secondary hover:text-text-primary">
                  <ChevronDown size={14} strokeWidth={1.5} className={manualOpen ? "rotate-180" : ""} />
                  Input manual
                </button>
                {manualOpen && (
                  <div className="space-y-2">
                    <select value={formProtocol} onChange={(e) => setFormProtocol(e.target.value)} aria-label="Protokol"
                      className="rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none">
                      <option value="wireguard">WireGuard</option>
                      <option value="socks5">SOCKS5</option>
                      <option value="http">HTTP proxy</option>
                    </select>
                    <textarea value={formConfig} onChange={(e) => { setFormConfig(e.target.value); setConfSummary(null); }}
                      placeholder={formProtocol === "wireguard" ? "Tempel isi file .conf WireGuard (PrivateKey, Peer, Endpoint)" : "URL proxy, mis. socks5://user:pass@host:1080"}
                      aria-label="Konfigurasi tunnel" rows={4}
                      className="w-full rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 font-mono text-[12.5px] outline-none placeholder:text-text-secondary" />
                  </div>
                )}
                <p className="text-[12px] leading-relaxed text-text-secondary">
                  Konfigurasi divalidasi lalu tersimpan terenkripsi lokal (AES-256-GCM, kunci master file 0600 — bukan OS Keychain). Plaintext tidak pernah ditulis ke database atau log.
                </p>
                <button type="button"
                  disabled={busy === "create" || formName.trim() === "" || formConfig.trim() === ""}
                  onClick={createProfile}
                  className="rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white disabled:opacity-50">
                  Buat profil
                </button>
              </div>
            )}

            {profiles.length === 0 ? (
              <p className="mt-3 rounded-lg bg-elevated px-2 py-2 text-[13px] text-text-secondary">
                Belum ada profil tunnel. Ikuti Panduan setup di atas, lalu buat
                profil BYOK Anda — secret-nya tersimpan terenkripsi lokal.
              </p>
            ) : (
              <ul className="mt-3 space-y-2">
                {profiles.map((p) => {
                  const isActive = p.id === activeProfileId;
                  const canStart =
                    (status?.wireproxy === "bundled" || status?.wireproxy === "installed") &&
                    p.secret_state === "stored" &&
                    !isActive &&
                    status?.kill_switch !== "triggered";
                  return (
                    <li
                      key={p.id}
                      className="rounded-lg border border-border-subtle px-3 py-2.5"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <span className="font-medium text-[13px]">
                          {p.name}
                          {p.is_default_us ? " · default US" : ""}
                        </span>
                        <ProfileStatusPill status={p.status} />
                      </div>
                      <p className="mt-1 font-mono text-[12.5px] text-text-secondary">
                        {p.protocol} · 127.0.0.1:{p.local_socks_port ?? "—"} ·
                        expect {p.expected_country}
                        {p.last_verified_country
                          ? ` · last exit ${p.last_verified_country}`
                          : ""}
                      </p>
                      <p className="mt-1 text-[12px] text-text-secondary">
                        {p.secret_state === "stored" ? (
                          <span className="text-status-emerald">
                            Secret stored (AES-256-GCM)
                          </span>
                        ) : (
                          <span className="text-status-amber">
                            Secret belum tersimpan — buat ulang profil ini agar secret terenkripsi
                          </span>
                        )}
                      </p>
                      <div className="mt-2 flex flex-wrap gap-2">
                        {isActive ? (
                          <button
                            type="button"
                            disabled={busy !== null}
                            onClick={() => runAction("stop", () => stopTunnel())}
                            className="inline-flex items-center gap-1.5 rounded-lg border border-border-subtle px-2.5 py-1 text-[13px] text-text-secondary hover:bg-elevated disabled:opacity-50"
                          >
                            <Square size={14} strokeWidth={1.5} />
                            Stop
                          </button>
                        ) : (
                          <button
                            type="button"
                            disabled={!canStart || busy !== null}
                            title={
                              (status?.wireproxy !== "bundled" && status?.wireproxy !== "installed")
                                ? "wireproxy is not installed"
                                : p.secret_state !== "stored"
                                  ? "No secret stored for this profile"
                                  : status?.kill_switch === "triggered"
                                    ? "Kill switch is tripped — reset it first"
                                    : "Start tunnel"
                            }
                            onClick={() =>
                              runAction(`start-${p.id}`, () => startTunnel(p.id))
                            }
                            className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-2.5 py-1 text-[13px] font-medium text-white disabled:opacity-50"
                          >
                            <Play size={14} strokeWidth={1.5} />
                            Start
                          </button>
                        )}
                        {!p.is_default_us && (
                          <button
                            type="button"
                            disabled={busy !== null}
                            onClick={() =>
                              runAction(`default-${p.id}`, () =>
                                setDefaultTunnelProfile(p.id),
                              )
                            }
                            className="rounded-lg border border-border-subtle px-2.5 py-1 text-[13px] text-text-secondary hover:bg-elevated disabled:opacity-50"
                          >
                            Set as default
                          </button>
                        )}
                        <button
                          type="button"
                          disabled={busy !== null || isActive}
                          onClick={() =>
                            runAction(`delete-${p.id}`, () =>
                              deleteTunnelProfile(p.id),
                            )
                          }
                          className="inline-flex items-center gap-1.5 rounded-lg border border-border-subtle px-2.5 py-1 text-[13px] text-text-secondary hover:bg-elevated disabled:opacity-50"
                          aria-label={`Delete ${p.name}`}
                        >
                          <Trash2 size={14} strokeWidth={1.5} />
                          Delete
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>

          {/* Per-worker routing. */}
          <section className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
            <h2 className="text-[13px] font-semibold">Per-worker routing</h2>
            {routing.length === 0 ? (
              <p className="mt-3 rounded-lg bg-elevated px-2 py-2 text-[13px] text-text-secondary">
                No workers yet. Add an account in the Workers Pool first.
              </p>
            ) : (
              <ul className="mt-3 space-y-2">
                {routing.map((w) => {
                  const guard = guards[w.account_id];
                  return (
                    <li
                      key={w.account_id}
                      className="rounded-lg border border-border-subtle px-3 py-2.5"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <span className="font-mono text-[12.5px] font-medium">
                          @{w.alias}
                        </span>
                        <span
                          className={`inline-flex items-center rounded-full border px-2 py-0.5 text-[12px] ${
                            w.network_mode === "tunnel"
                              ? "border-status-amber/40 text-status-amber"
                              : "border-border-subtle text-text-secondary"
                          }`}
                        >
                          {w.network_mode === "tunnel"
                            ? "US Tunnel"
                            : "Direct"}
                        </span>
                      </div>
                      <div className="mt-2 flex flex-wrap items-center gap-2">
                        <select
                          value={w.network_mode}
                          disabled={busy === `route-${w.account_id}`}
                          onChange={(e) =>
                            changeRouting(w, {
                              network_mode: e.target.value,
                              tunnel_profile_id:
                                e.target.value === "tunnel"
                                  ? (w.tunnel_profile_id ??
                                    profiles.find((p) => p.is_default_us)?.id ??
                                    profiles[0]?.id ??
                                    null)
                                  : null,
                            })
                          }
                          aria-label={`Network mode for @${w.alias}`}
                          className="rounded-lg border border-border-subtle bg-elevated px-2 py-1 text-[13px] outline-none"
                        >
                          <option value="direct">Direct</option>
                          <option value="tunnel">US Tunnel</option>
                        </select>
                        {w.network_mode === "tunnel" && (
                          <select
                            value={w.tunnel_profile_id ?? ""}
                            disabled={busy === `route-${w.account_id}`}
                            onChange={(e) =>
                              changeRouting(w, {
                                tunnel_profile_id: e.target.value || null,
                              })
                            }
                            aria-label={`Tunnel profile for @${w.alias}`}
                            className="rounded-lg border border-border-subtle bg-elevated px-2 py-1 text-[13px] outline-none"
                          >
                            {profiles.length === 0 && (
                              <option value="">No profiles yet</option>
                            )}
                            {profiles.map((p) => (
                              <option key={p.id} value={p.id}>
                                {p.name}
                              </option>
                            ))}
                          </select>
                        )}
                        <label className="flex items-center gap-1.5 text-[13px] text-text-secondary">
                          <input
                            type="checkbox"
                            checked={w.require_us_exit}
                            disabled={busy === `route-${w.account_id}`}
                            onChange={(e) =>
                              changeRouting(w, {
                                require_us_exit: e.target.checked,
                              })
                            }
                          />
                          Require US exit
                        </label>
                        <label className="flex items-center gap-1.5 text-[13px] text-text-secondary">
                          <input
                            type="checkbox"
                            checked={w.block_heavy_media}
                            disabled={busy === `route-${w.account_id}`}
                            onChange={(e) =>
                              changeRouting(w, {
                                block_heavy_media: e.target.checked,
                              })
                            }
                          />
                          Block heavy media
                        </label>
                      </div>
                      {w.network_mode === "tunnel" && (
                        <p className="mt-2 text-[13px]">
                          {guard ? (
                            guard.allowed ? (
                              <span className="text-status-emerald">
                                Geo guard: pass
                                {status?.session?.exit_country
                                  ? ` — exit ${status.session.exit_country}`
                                  : ""}
                              </span>
                            ) : (
                              <span className="text-status-rose">
                                Geo guard: blocked — {guard.message}
                              </span>
                            )
                          ) : (
                            <span className="text-text-secondary">
                              Geo guard: checking…
                            </span>
                          )}
                          {w.tunnel_profile_id && (
                            <span className="text-text-secondary">
                              {" "}
                              · profile {profileName(w.tunnel_profile_id)}
                            </span>
                          )}
                        </p>
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </section>

          {/* Smart Auto-Bypass rules. */}
          <section className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
            <h2 className="text-[13px] font-semibold">
              Smart Auto-Bypass domains
            </h2>
            <p className="mt-1 text-[12px] leading-relaxed text-text-secondary">
              Matched domains go through the tunnel; everything else goes
              direct. A matched domain with no tunnel is dropped, never sent
              direct. These rules feed the Rust CONNECT proxy
              {status?.smart_port != null
                ? ` on 127.0.0.1:${status.smart_port}`
                : ""}
              ; browser tabs in Smart mode arrive in M4.
            </p>
            <div className="mt-3 flex flex-wrap gap-2">
              <input
                type="text"
                value={bypassDomain}
                onChange={(e) => setBypassDomain(e.target.value)}
                placeholder="Domain, e.g. muse.ai"
                aria-label="Bypass domain"
                className="min-w-0 flex-1 rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none placeholder:text-text-secondary"
              />
              <label className="flex items-center gap-1.5 text-[13px] text-text-secondary">
                <input
                  type="checkbox"
                  checked={bypassSubs}
                  onChange={(e) => setBypassSubs(e.target.checked)}
                />
                Include subdomains
              </label>
              <select
                value={bypassProfile}
                onChange={(e) => setBypassProfile(e.target.value)}
                aria-label="Bypass tunnel profile (optional)"
                className="rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none"
              >
                <option value="">Any tunnel</option>
                {profiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
              <button
                type="button"
                disabled={busy === "bypass-add" || bypassDomain.trim() === ""}
                onClick={() =>
                  runAction("bypass-add", async () => {
                    await addBypassDomain({
                      domain: bypassDomain,
                      includeSubdomains: bypassSubs,
                      tunnelProfileId: bypassProfile || null,
                    });
                    setBypassDomain("");
                  })
                }
                className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white disabled:opacity-50"
              >
                <Plus size={15} strokeWidth={1.5} />
                Add
              </button>
            </div>
            {domains.length === 0 ? (
              <p className="mt-3 rounded-lg bg-elevated px-2 py-2 text-[13px] text-text-secondary">
                No bypass rules yet. Add a domain above to route it through
                the tunnel in Smart mode.
              </p>
            ) : (
              <ul className="mt-3 space-y-1.5">
                {domains.map((d) => (
                  <li
                    key={d.id}
                    className="flex items-center justify-between gap-2 rounded-lg border border-border-subtle px-3 py-2"
                  >
                    <span className="font-mono text-[12.5px]">
                      {d.domain}
                      {d.include_subdomains ? " · +subdomains" : ""}
                      {d.tunnel_profile_id
                        ? ` · ${profileName(d.tunnel_profile_id)}`
                        : ""}
                      {!d.is_enabled ? " · disabled" : ""}
                    </span>
                    <button
                      type="button"
                      disabled={busy !== null}
                      onClick={() =>
                        runAction(`bypass-${d.id}`, () =>
                          removeBypassDomain(d.id),
                        )
                      }
                      className="rounded p-1 text-text-secondary hover:bg-elevated disabled:opacity-50"
                      aria-label={`Remove ${d.domain}`}
                    >
                      <Trash2 size={14} strokeWidth={1.5} />
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </>
      )}
    </div>
  );
}
