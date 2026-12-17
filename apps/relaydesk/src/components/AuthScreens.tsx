// Login / Register / Onboarding / Profil (2026-12-17 prototype).
// Local profile gate only — RelayDesk is local-first, there is no
// cloud account. Register creates the local profile (hashed password
// in app_settings); Keluar returns to the lock/login screen.
import { useState } from "react";
import { ArrowLeft, ArrowRight, Check, Eye, EyeOff, Lock, Network, Smartphone, UserPlus } from "lucide-react";
import {
  createAccount, createProfile, setAppSetting, updateProfile, verifyLocalPassword,
  type ProfileView, type SiteDriver,
} from "../lib/api";

const inputCls = "w-full rounded-lg border border-border-subtle bg-elevated px-3 py-2.5 text-[14px] outline-none placeholder:text-text-secondary";
const btnCls = "flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-4 py-2.5 text-[14px] font-semibold text-white disabled:opacity-50";

function Shell({ title, subtitle, children }: { title: string; subtitle: string; children: React.ReactNode }) {
  return (
    <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto bg-canvas px-4 py-8">
      <div className="w-full max-w-md rounded-lg border border-border-subtle bg-surface p-6">
        <div className="flex h-10 w-10 items-center justify-center rounded-lg bg-accent font-mono text-[15px] font-bold text-white">R</div>
        <h1 className="mt-4 text-[18px] font-semibold">{title}</h1>
        <p className="mt-1 text-[13px] leading-relaxed text-text-secondary">{subtitle}</p>
        <div className="mt-5 space-y-3">{children}</div>
      </div>
    </div>
  );
}

function PasswordField({ value, onChange, placeholder, label }: {
  value: string; onChange: (v: string) => void; placeholder: string; label: string;
}) {
  const [show, setShow] = useState(false);
  return (
    <div className="relative">
      <input type={show ? "text" : "password"} value={value} placeholder={placeholder} aria-label={label}
        onChange={(e) => onChange(e.target.value)} className={`${inputCls} pr-10`} />
      <button type="button" aria-label={show ? "Sembunyikan kata sandi" : "Tampilkan kata sandi"}
        onClick={() => setShow((s) => !s)}
        className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-1 text-text-secondary hover:bg-surface">
        {show ? <EyeOff size={16} strokeWidth={1.5} /> : <Eye size={16} strokeWidth={1.5} />}
      </button>
    </div>
  );
}

export function LockScreen({ profile, onUnlock }: { profile: ProfileView; onUnlock: () => void }) {
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function submit() {
    setBusy(true); setError(null);
    try {
      if (await verifyLocalPassword(password)) onUnlock();
      else setError("Kata sandi lokal salah.");
    } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { setBusy(false); }
  }
  return (
    <Shell title={`Halo, ${profile.name || "kembali"}`}
      subtitle="Masukkan kata sandi lokal untuk membuka RelayDesk di perangkat ini. Ini gerbang lokal, bukan akun cloud.">
      <PasswordField value={password} onChange={setPassword} placeholder="Kata sandi lokal" label="Kata sandi lokal" />
      {error && <p className="text-[13px] text-status-rose">{error}</p>}
      <button type="button" disabled={busy || !password} onClick={submit} className={btnCls}>
        <Lock size={16} strokeWidth={1.5} /> Masuk
      </button>
      <p className="text-[12px] leading-relaxed text-text-secondary">
        Lupa kata sandi? Karena profil ini lokal, tidak ada reset lewat email.
        Data tetap ada di database; hubungi pemilik perangkat untuk pemulihan manual.
      </p>
    </Shell>
  );
}

export function RegisterScreen({ onDone, onLogin }: {
  onDone: (p: ProfileView) => void; onLogin: () => void;
}) {
  const [name, setName] = useState(""); const [email, setEmail] = useState("");
  const [pw, setPw] = useState(""); const [pw2, setPw2] = useState("");
  const [error, setError] = useState<string | null>(null); const [busy, setBusy] = useState(false);
  async function submit() {
    if (pw.length < 8) { setError("Kata sandi minimal 8 karakter."); return; }
    if (pw !== pw2) { setError("Konfirmasi kata sandi tidak cocok."); return; }
    setBusy(true); setError(null);
    try { onDone(await createProfile(name, email, pw)); }
    catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { setBusy(false); }
  }
  return (
    <Shell title="Buat profil lokal"
      subtitle="Profil ini hanya tersimpan di perangkat ini sebagai gerbang aplikasi. RelayDesk tidak membuat akun cloud.">
      <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Nama" aria-label="Nama" className={inputCls} />
      <input value={email} onChange={(e) => setEmail(e.target.value)} placeholder="Email" aria-label="Email" type="email" className={inputCls} />
      <PasswordField value={pw} onChange={setPw} placeholder="Kata sandi (min. 8 karakter)" label="Kata sandi" />
      <PasswordField value={pw2} onChange={setPw2} placeholder="Ulangi kata sandi" label="Ulangi kata sandi" />
      {error && <p className="text-[13px] text-status-rose">{error}</p>}
      <button type="button" disabled={busy || !name || !email || !pw} onClick={submit} className={btnCls}>
        <UserPlus size={16} strokeWidth={1.5} /> Daftar & lanjut onboarding
      </button>
      <button type="button" onClick={onLogin} className="w-full text-center text-[13px] text-accent">
        Sudah punya profil? Masuk
      </button>
    </Shell>
  );
}

const STEPS = ["Selamat datang", "Akun AI pertama", "Mode jaringan", "Pairing RelayClient", "Ringkasan"];

export function Onboarding({ drivers, hasWorkers, onFinish, onPairing }: {
  drivers: SiteDriver[]; hasWorkers: boolean;
  onFinish: (p: ProfileView) => void; onPairing: () => void;
}) {
  const [step, setStep] = useState(0);
  const [driverId, setDriverId] = useState("muse");
  const [alias, setAlias] = useState("muse_1");
  const [displayName, setDisplayName] = useState("");
  const [network, setNetwork] = useState("direct");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [created, setCreated] = useState<string | null>(null);

  async function next() {
    setError(null);
    if (step === 1 && !hasWorkers && !created) {
      if (!/^[a-z0-9_]{1,32}$/.test(alias) || alias === "auto" || alias === "all") {
        setError("Alias harus huruf kecil/angka/underscore, bukan auto/all."); return;
      }
      setBusy(true);
      try {
        const w = await createAccount({
          alias, displayName: displayName || alias, driverId,
          networkMode: network === "tunnel" ? "tunnel" : "direct",
          tunnelProfileId: null,
        });
        setCreated(w.alias);
      } catch (e) {
        // Tunnel without profile etc: surface honestly, allow skip.
        setError(e instanceof Error ? e.message : String(e));
        setBusy(false); return;
      }
      setBusy(false);
    }
    if (step === STEPS.length - 1) {
      setBusy(true);
      try { onFinish(await setAppSetting("onboarding_done", "1")); }
      catch (e) { setError(e instanceof Error ? e.message : String(e)); }
      finally { setBusy(false); }
      return;
    }
    setStep((s) => s + 1);
  }

  return (
    <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto bg-canvas px-4 py-8">
      <div className="w-full max-w-lg rounded-lg border border-border-subtle bg-surface p-6">
        <ol className="flex flex-wrap gap-1.5" aria-label="Langkah onboarding">
          {STEPS.map((label, i) => (
            <li key={label} aria-current={i === step ? "step" : undefined}
              className={`rounded-full px-2.5 py-0.5 text-[12px] ${i === step ? "bg-accent font-semibold text-white" : i < step ? "bg-elevated text-text-primary" : "bg-elevated text-text-secondary"}`}>
              {i + 1}. {label}
            </li>
          ))}
        </ol>
        <h1 className="mt-5 text-[18px] font-semibold">{STEPS[step]}</h1>
        <div className="mt-3 space-y-3 text-[13px] leading-relaxed text-text-secondary">
          {step === 0 && <p>
            RelayDesk menghubungkan akun AI Anda (Muse, Claude, ChatGPT, Gemini, Perplexity)
            ke satu chat dengan @mention. Semua data tersimpan lokal di perangkat ini.
            {hasWorkers ? " Data dan worker yang sudah ada tetap dipertahankan." : ""}
          </p>}
          {step === 1 && (hasWorkers || created ? (
            <p>Worker {created ? `@${created} berhasil dibuat` : "sudah ada"} di Workers Pool.
              Buka account view-nya untuk masuk dengan akun provider Anda sendiri — RelayDesk tidak pernah meminta kata sandi provider.</p>
          ) : (<>
            <div className="grid grid-cols-2 gap-2">
              {drivers.filter((d) => d.id !== "universal").map((d) => (
                <button key={d.id} type="button" aria-pressed={driverId === d.id} onClick={() => setDriverId(d.id)}
                  className={`rounded-lg border px-3 py-2.5 text-left text-[13px] ${driverId === d.id ? "border-accent bg-elevated font-semibold text-text-primary" : "border-border-subtle"}`}>
                  {d.name}
                </button>
              ))}
            </div>
            <input value={alias} onChange={(e) => setAlias(e.target.value.toLowerCase())}
              placeholder="alias, contoh muse_1" aria-label="Alias worker" className={`${inputCls} font-mono`} />
            <input value={displayName} onChange={(e) => setDisplayName(e.target.value)}
              placeholder="Nama tampil (opsional)" aria-label="Nama tampil" className={inputCls} />
          </>))}
          {step === 2 && (<>
            {[
              ["direct", "Direct", "Koneksi internet biasa dari perangkat ini."],
              ["tunnel", "US Tunnel", "Lewat profil WireGuard Anda sendiri; perlu profil tunnel dibuat di Tunnel Manager dulu."],
              ["smart", "Smart Auto-Bypass", "Domain tertentu lewat tunnel, sisanya direct (untuk browser bawaan)."],
            ].map(([v, label, desc]) => (
              <button key={v} type="button" aria-pressed={network === v} onClick={() => setNetwork(v)}
                className={`flex w-full items-start gap-2 rounded-lg border px-3 py-2.5 text-left ${network === v ? "border-accent bg-elevated" : "border-border-subtle"}`}>
                <Network size={16} strokeWidth={1.5} className="mt-0.5 shrink-0" />
                <span><span className="font-semibold text-text-primary">{label}</span><br />{desc}</span>
              </button>
            ))}
            <p>Pilihan ini keterangan awal; mode per worker bisa diubah kapan saja.</p>
          </>)}
          {step === 3 && (<>
            <p className="flex items-start gap-2"><Smartphone size={16} strokeWidth={1.5} className="mt-0.5 shrink-0" />
              RelayClient di ponsel bisa mengirim prompt dan memantau worker lewat bridge lokal.
              Pairing opsional dan bisa dilakukan nanti dari menu Mobile Pairing.</p>
            <button type="button" onClick={onPairing}
              className="rounded-lg border border-border-subtle px-3 py-2 text-[13px] text-text-primary hover:bg-elevated">
              Buka pairing sekarang
            </button>
          </>)}
          {step === 4 && <p>
            Profil lokal siap{created ? `, worker @${created} dibuat` : ""}, mode jaringan awal: {network}.
            Langkah berikutnya: buka account view worker, masuk ke provider, lalu kirim prompt
            seperti <span className="font-mono text-text-primary">@{created ?? alias} halo</span> di Relay Chat.
          </p>}
          {error && <p className="text-status-rose">{error}</p>}
        </div>
        <div className="mt-6 flex items-center justify-between gap-2">
          <button type="button" disabled={step === 0 || busy} onClick={() => setStep((s) => s - 1)}
            className="flex items-center gap-1.5 rounded-lg border border-border-subtle px-3 py-2 text-[13px] disabled:opacity-40">
            <ArrowLeft size={15} strokeWidth={1.5} /> Kembali
          </button>
          <div className="flex gap-2">
            {step > 0 && step < STEPS.length - 1 && (
              <button type="button" disabled={busy} onClick={() => setStep((s) => s + 1)}
                className="rounded-lg px-3 py-2 text-[13px] text-text-secondary hover:bg-elevated">Lewati</button>
            )}
            <button type="button" disabled={busy} onClick={next}
              className="flex items-center gap-1.5 rounded-lg bg-accent px-4 py-2 text-[13px] font-semibold text-white disabled:opacity-50">
              {step === STEPS.length - 1 ? <><Check size={15} strokeWidth={1.5} /> Masuk ke Relay Chat</>
                : <>Lanjut <ArrowRight size={15} strokeWidth={1.5} /></>}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

export function ProfileViewPage({ profile, onProfile, onSettings, onLock }: {
  profile: ProfileView; onProfile: (p: ProfileView) => void;
  onSettings: () => void; onLock: () => void;
}) {
  const [name, setName] = useState(profile.name);
  const [email, setEmail] = useState(profile.email);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const initials = (profile.name || "?").split(/\s+/).slice(0, 2).map((w) => w[0]?.toUpperCase()).join("");
  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-6 py-6">
      <div className="mx-auto w-full max-w-2xl space-y-4">
        <header className="flex items-center gap-4">
          <div className="flex h-14 w-14 items-center justify-center rounded-full bg-accent text-[18px] font-bold text-white">{initials}</div>
          <div>
            <h1 className="text-[18px] font-semibold">{profile.name}</h1>
            <p className="text-[13px] text-text-secondary">{profile.email} · profil lokal di perangkat ini</p>
          </div>
        </header>
        <section className="space-y-3 rounded-lg border border-border-subtle bg-surface p-5">
          <input value={name} onChange={(e) => setName(e.target.value)} aria-label="Nama" className={inputCls} />
          <input value={email} onChange={(e) => setEmail(e.target.value)} aria-label="Email" type="email" className={inputCls} />
          {notice && <p className="text-[13px]">{notice}</p>}
          {error && <p className="text-[13px] text-status-rose">{error}</p>}
          <div className="flex flex-wrap gap-2">
            <button type="button" className="rounded-lg bg-accent px-4 py-2 text-[13px] font-semibold text-white"
              onClick={async () => {
                setError(null);
                try { onProfile(await updateProfile(name, email)); setNotice("Profil tersimpan."); }
                catch (e) { setError(e instanceof Error ? e.message : String(e)); }
              }}>Simpan profil</button>
            <button type="button" onClick={onSettings}
              className="rounded-lg border border-border-subtle px-4 py-2 text-[13px] hover:bg-elevated">Buka Pengaturan</button>
            <button type="button" onClick={onLock}
              className="rounded-lg border border-border-subtle px-4 py-2 text-[13px] text-status-rose hover:bg-elevated">Keluar (kunci aplikasi)</button>
          </div>
        </section>
      </div>
    </div>
  );
}
