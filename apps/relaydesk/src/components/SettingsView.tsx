// Pengaturan (2026-12-17 prototype): every control is wired to the
// real backend — theme, bridge bind, per-driver stability persisted
// in site_drivers, local profile/app lock, notifications, database
// export/import. Honest labels where a capability does not exist yet
// (update check, unsigned build).
import { useEffect, useState } from "react";
import { Bell, Database, Info, Keyboard, Lock, Monitor, Network, RefreshCw } from "lucide-react";
import {
  bridgeBindSettings, bridgeStatus, changeLocalPassword, exportDatabase,
  importDatabase, setAppSetting, setBridgeBindMode, updateDriverStability,
  type BridgeBindSettings, type Health, type ProfileView, type SiteDriver,
} from "../lib/api";

export type ThemeMode = "system" | "light" | "dark";

interface Props {
  health: Health | null;
  drivers: SiteDriver[];
  profile: ProfileView;
  theme: ThemeMode;
  onTheme: (m: ThemeMode) => void;
  onProfile: (p: ProfileView) => void;
  onDriversChanged: () => void;
  onShortcuts: () => void;
  onLockNow: () => void;
}

function Section({ icon: Icon, title, children }: { icon: typeof Monitor; title: string; children: React.ReactNode }) {
  return (
    <section className="rounded-lg border border-border-subtle bg-surface p-5">
      <h2 className="flex items-center gap-2 text-[15px] font-semibold">
        <Icon size={17} strokeWidth={1.5} /> {title}
      </h2>
      <div className="mt-4 space-y-4">{children}</div>
    </section>
  );
}

function Seg<T extends string>({ value, options, onChange, label }: {
  value: T; options: { v: T; label: string }[]; onChange: (v: T) => void; label: string;
}) {
  return (
    <div className="flex rounded-lg border border-border-subtle bg-elevated p-0.5" role="group" aria-label={label}>
      {options.map((o) => (
        <button key={o.v} type="button" aria-pressed={value === o.v} onClick={() => onChange(o.v)}
          className={`rounded-md px-3 py-1 text-[13px] ${value === o.v ? "bg-surface font-semibold shadow-sm" : "text-text-secondary"}`}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

export default function SettingsView(p: Props) {
  const [bind, setBind] = useState<BridgeBindSettings | null>(null);
  const [endpoint, setEndpoint] = useState<string>("");
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [stability, setStability] = useState<Record<string, string>>({});
  const [curPw, setCurPw] = useState(""); const [newPw, setNewPw] = useState("");
  const [exportPath, setExportPath] = useState("");
  const [importPath, setImportPath] = useState("");
  const [importConfirm, setImportConfirm] = useState(false);

  useEffect(() => {
    bridgeBindSettings().then(setBind).catch(() => undefined);
    bridgeStatus().then((s) => setEndpoint(s.bind_addr)).catch(() => undefined);
  }, []);
  useEffect(() => {
    setStability(Object.fromEntries(p.drivers.map((d) => [d.id, String(d.stability_ms)])));
  }, [p.drivers]);

  async function run(fn: () => Promise<void>, ok: string) {
    setError(null); setNotice(null);
    try { await fn(); setNotice(ok); }
    catch (e) { setError(e instanceof Error ? e.message : String(e)); }
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-6 py-6">
      <div className="mx-auto w-full max-w-3xl space-y-4">
        <header>
          <h1 className="text-[18px] font-semibold">Pengaturan</h1>
          <p className="mt-1 text-[13px] text-text-secondary">
            Semua kontrol di halaman ini terhubung ke backend aplikasi dan tersimpan lokal.
          </p>
        </header>
        {notice && <p className="rounded-lg border border-status-emerald/40 bg-surface px-3 py-2 text-[13px]">{notice}</p>}
        {error && <p className="rounded-lg border border-status-rose/40 bg-surface px-3 py-2 text-[13px] text-status-rose">{error}</p>}

        <Section icon={Monitor} title="Tampilan">
          <div className="flex items-center justify-between gap-4">
            <div>
              <p className="font-medium">Tema</p>
              <p className="text-[13px] text-text-secondary">Sistem mengikuti tema perangkat.</p>
            </div>
            <Seg label="Tema" value={p.theme} onChange={p.onTheme}
              options={[{ v: "system", label: "Sistem" }, { v: "light", label: "Terang" }, { v: "dark", label: "Gelap" }]} />
          </div>
          <div className="flex items-center justify-between gap-4">
            <div>
              <p className="font-medium">Bahasa antarmuka</p>
              <p className="text-[13px] text-text-secondary">Label dan status memakai bahasa Indonesia.</p>
            </div>
            <span className="rounded-full bg-elevated px-2.5 py-0.5 text-[12px]">Indonesia</span>
          </div>
        </Section>

        <Section icon={Network} title="Bridge Server">
          <div className="flex items-center justify-between gap-4">
            <div>
              <p className="font-medium">Mode bind</p>
              <p className="text-[13px] text-text-secondary">
                Loopback hanya dari host ini. LAN membuka endpoint ke jaringan lokal agar RelayClient terhubung.
                Perubahan berlaku setelah aplikasi dimulai ulang.
              </p>
            </div>
            <Seg label="Mode bind" value={bind?.mode ?? "loopback"}
              options={[{ v: "loopback", label: "Loopback" }, { v: "lan", label: "LAN" }]}
              onChange={(mode) => run(async () => {
                await setBridgeBindMode({ mode, lanIp: bind?.lan_ip ?? bind?.candidates[0] ?? null });
                setBind(await bridgeBindSettings());
              }, `Mode bind ${mode === "lan" ? "LAN" : "Loopback"} tersimpan — mulai ulang aplikasi untuk menerapkannya.`)} />
          </div>
          <dl className="space-y-1 text-[13px]">
            <div className="flex justify-between"><dt className="text-text-secondary">Endpoint aktif</dt>
              <dd className="font-mono text-[12.5px]">{endpoint || "—"}</dd></div>
            {(bind?.endpoints ?? []).map((e) => (
              <div key={e} className="flex justify-between"><dt className="text-text-secondary">Kandidat LAN</dt>
                <dd className="font-mono text-[12.5px]">{e}</dd></div>
            ))}
          </dl>
        </Section>

        <Section icon={RefreshCw} title="Site drivers — stabilitas teks">
          <p className="text-[13px] text-text-secondary">
            Berapa lama teks balasan harus berhenti berubah sebelum dianggap selesai.
            Selector per akun diatur lewat kalibrasi di drawer worker.
          </p>
          {p.drivers.map((d) => (
            <div key={d.id} className="flex items-center justify-between gap-4">
              <span className="text-[13px]">{d.name}</span>
              <span className="flex items-center gap-2">
                <input type="number" min={500} max={15000} step={100} aria-label={`Stabilitas ${d.name}`}
                  value={stability[d.id] ?? d.stability_ms}
                  onChange={(e) => setStability((s) => ({ ...s, [d.id]: e.target.value }))}
                  className="w-24 rounded-lg border border-border-subtle bg-elevated px-2 py-1 text-right font-mono text-[12.5px] outline-none" />
                <span className="text-[12px] text-text-secondary">ms</span>
                <button type="button" className="rounded-lg border border-border-subtle px-2.5 py-1 text-[13px] hover:bg-elevated"
                  onClick={() => run(async () => {
                    await updateDriverStability(d.id, Number(stability[d.id]));
                    p.onDriversChanged();
                  }, `Stabilitas ${d.name} tersimpan.`)}>Simpan</button>
              </span>
            </div>
          ))}
        </Section>

        <Section icon={Lock} title="Keamanan — profil lokal">
          <p className="text-[13px] text-text-secondary">
            Profil ini gerbang lokal di perangkat ini, bukan akun cloud. Kata sandi disimpan sebagai hash.
          </p>
          <div className="flex items-center justify-between gap-4">
            <div><p className="font-medium">Kunci aplikasi</p>
              <p className="text-[13px] text-text-secondary">Minta kata sandi lokal saat aplikasi dibuka.</p></div>
            <Seg label="Kunci aplikasi" value={p.profile.app_lock_enabled ? "on" : "off"}
              options={[{ v: "off", label: "Mati" }, { v: "on", label: "Aktif" }]}
              onChange={(v) => run(async () => p.onProfile(await setAppSetting("app_lock_enabled", v === "on" ? "1" : "0")),
                v === "on" ? "Kunci aplikasi aktif." : "Kunci aplikasi dimatikan.")} />
          </div>
          <div className="flex items-center justify-between gap-4">
            <div><p className="font-medium">Kunci otomatis</p>
              <p className="text-[13px] text-text-secondary">Setelah tidak ada aktivitas.</p></div>
            <select aria-label="Kunci otomatis" value={p.profile.auto_lock_minutes}
              onChange={(e) => run(async () => p.onProfile(await setAppSetting("auto_lock_minutes", e.target.value)), "Kunci otomatis tersimpan.")}
              className="rounded-lg border border-border-subtle bg-elevated px-2 py-1.5 text-[13px] outline-none">
              <option value={0}>Tidak pernah</option><option value={5}>5 menit</option>
              <option value={15}>15 menit</option><option value={30}>30 menit</option><option value={60}>60 menit</option>
            </select>
          </div>
          <div className="grid gap-2 sm:grid-cols-[1fr_1fr_auto]">
            <input type="password" value={curPw} onChange={(e) => setCurPw(e.target.value)}
              placeholder="Kata sandi saat ini" aria-label="Kata sandi saat ini"
              className="rounded-lg border border-border-subtle bg-elevated px-3 py-2 text-[13px] outline-none" />
            <input type="password" value={newPw} onChange={(e) => setNewPw(e.target.value)}
              placeholder="Kata sandi baru (min. 8)" aria-label="Kata sandi baru"
              className="rounded-lg border border-border-subtle bg-elevated px-3 py-2 text-[13px] outline-none" />
            <button type="button" className="rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white"
              onClick={() => run(async () => { await changeLocalPassword(curPw, newPw); setCurPw(""); setNewPw(""); }, "Kata sandi lokal diganti.")}>
              Ganti kata sandi</button>
          </div>
          <button type="button" onClick={p.onLockNow}
            className="rounded-lg border border-border-subtle px-3 py-2 text-[13px] hover:bg-elevated">
            Kunci sekarang
          </button>
        </Section>

        <Section icon={Bell} title="Notifikasi">
          <div className="flex items-center justify-between gap-4">
            <div><p className="font-medium">Notifikasi balasan</p>
              <p className="text-[13px] text-text-secondary">
                Toast di dalam aplikasi + badge belum dibaca saat balasan AI tiba.
                Notifikasi sistem operasi belum tersedia di build ini.
              </p></div>
            <Seg label="Notifikasi" value={p.profile.notifications_enabled ? "on" : "off"}
              options={[{ v: "off", label: "Mati" }, { v: "on", label: "Aktif" }]}
              onChange={(v) => run(async () => p.onProfile(await setAppSetting("notifications_enabled", v === "on" ? "1" : "0")), "Pengaturan notifikasi tersimpan.")} />
          </div>
        </Section>

        <Section icon={Database} title="Data — export & import database">
          <p className="text-[13px] text-text-secondary">
            Export membuat snapshot SQLite konsisten (termasuk riwayat, kalibrasi, profil lokal).
            Tulis path tujuan lengkap; file tidak boleh sudah ada.
          </p>
          <div className="flex gap-2">
            <input value={exportPath} onChange={(e) => setExportPath(e.target.value)}
              placeholder="/Users/nama/relaydesk-backup.db" aria-label="Path export database"
              className="min-w-0 flex-1 rounded-lg border border-border-subtle bg-elevated px-3 py-2 font-mono text-[12.5px] outline-none" />
            <button type="button" className="rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white"
              onClick={() => run(async () => { await exportDatabase(exportPath); }, `Database diexport ke ${exportPath}`)}>
              Export</button>
          </div>
          <p className="text-[13px] text-text-secondary">
            Import mengganti database aktif. Database saat ini otomatis dibackup di sampingnya dulu;
            mulai ulang aplikasi setelah import agar bridge/tunnel membaca data baru.
          </p>
          <div className="flex gap-2">
            <input value={importPath} onChange={(e) => { setImportPath(e.target.value); setImportConfirm(false); }}
              placeholder="Path file database RelayDesk" aria-label="Path import database"
              className="min-w-0 flex-1 rounded-lg border border-border-subtle bg-elevated px-3 py-2 font-mono text-[12.5px] outline-none" />
            <button type="button"
              className={`rounded-lg px-3 py-2 text-[13px] font-medium text-white ${importConfirm ? "bg-status-rose" : "bg-accent"}`}
              onClick={() => {
                if (!importConfirm) { setImportConfirm(true); setError("Import akan mengganti database aktif. Klik sekali lagi untuk konfirmasi."); return; }
                run(async () => {
                  const backup = await importDatabase(importPath);
                  setImportConfirm(false);
                  setNotice(`Import selesai. Backup database lama: ${backup}. Mulai ulang aplikasi.`);
                }, "");
              }}>
              {importConfirm ? "Konfirmasi import" : "Import"}</button>
          </div>
        </Section>

        <Section icon={Keyboard} title="Pintasan keyboard">
          <button type="button" onClick={p.onShortcuts}
            className="flex items-center gap-2 rounded-lg border border-border-subtle px-3 py-2 text-[13px] hover:bg-elevated">
            <Keyboard size={15} strokeWidth={1.5} /> Lihat daftar pintasan (Ctrl/⌘ K, Ctrl+, , ?)
          </button>
        </Section>

        <Section icon={Info} title="Tentang">
          <dl className="space-y-2 text-[13px]">
            <div className="flex justify-between gap-4"><dt className="text-text-secondary">Versi</dt>
              <dd className="font-mono text-[12.5px]">RelayDesk {p.health?.version ?? "—"}</dd></div>
            <div className="flex justify-between gap-4"><dt className="text-text-secondary">Database</dt>
              <dd className="break-all text-right font-mono text-[12.5px]">{p.health?.db_path ?? "—"}</dd></div>
            <div className="flex justify-between gap-4"><dt className="text-text-secondary">Pembaruan</dt>
              <dd className="text-right">Cek otomatis belum tersedia — unduh build terbaru dari GitHub Actions.</dd></div>
            <div className="flex justify-between gap-4"><dt className="text-text-secondary">Tanda tangan build</dt>
              <dd className="text-right">Build belum ditandatangani (notarization macOS ditunda) — Gatekeeper/SmartScreen dapat memberi peringatan.</dd></div>
          </dl>
        </Section>
      </div>
    </div>
  );
}
