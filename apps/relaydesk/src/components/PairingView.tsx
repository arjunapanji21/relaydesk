// Devices + QR pairing view — M4 (PRD FR-BRIDGE-01–04, DESIGN.md
// §2.1, §5.6, FLOWCHART.md §4.3). Shows bridge status (loopback-only),
// the pairing code + QR, and the list of paired devices with revoke.
// Emoji-free; Lucide icons at 1.5px stroke. DESIGN.md tokens only.
//
// Honest by construction: no RelayClient mobile app exists yet (M5),
// so no real device can pair from here — the bridge listens on
// 127.0.0.1 only, and the empty state says so instead of showing a
// fake device. Pairing codes are single-use and expire after 5 minutes;
// the code text is the only secret shown, never a stored token.
import { useCallback, useEffect, useState } from "react";
import { Check, Copy, QrCode, RefreshCw, Smartphone, Unplug, Wifi, WifiOff } from "lucide-react";
import QRCode from "react-qr-code";
import {
  bridgeBindSettings,
  bridgeStatus,
  generatePairingCode,
  listPairedDevices,
  revokeDevice,
  setBridgeBindMode,
  type BridgeBindSettings,
  type BridgeStatus,
  type PairedDevice,
  type PairingCode,
} from "../lib/api";
import { SkeletonBlock } from "./Skeleton";

function formatLastSeen(ms: number | null): string {
  if (!ms) return "Never";
  const d = new Date(ms);
  return `${d.toLocaleDateString()} ${d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`;
}

export default function PairingView() {
  const [status, setStatus] = useState<BridgeStatus | null>(null);
  const [devices, setDevices] = useState<PairedDevice[]>([]);
  const [code, setCode] = useState<PairingCode | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [generating, setGenerating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  // M5 LAN opt-in (DESIGN.md §4.1, PRD FR-BRIDGE-01): loopback is the
  // safe default; LAN exposes the bridge to the Wi-Fi network, so it
  // is an explicit choice with a warning, and applies on restart.
  const [bind, setBind] = useState<BridgeBindSettings | null>(null);
  const [lanIp, setLanIp] = useState("");
  const [bindBusy, setBindBusy] = useState(false);
  const [bindNote, setBindNote] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const [s, d, b] = await Promise.all([
        bridgeStatus(),
        listPairedDevices(),
        bridgeBindSettings(),
      ]);
      setStatus(s);
      setDevices(d);
      setBind(b);
      setLanIp(b.lan_ip ?? b.candidates[0] ?? "");
      setError(null);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    refresh().finally(() => {
      if (!cancelled) setLoading(false);
    });
    const timer = window.setInterval(() => {
      setRefreshing(true);
      refresh().finally(() => setRefreshing(false));
    }, 5000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [refresh]);

  async function onGenerate() {
    setGenerating(true);
    setError(null);
    setCopied(false);
    try {
      setCode(await generatePairingCode());
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setGenerating(false);
    }
  }

  async function onCopy() {
    if (!code) return;
    try {
      await navigator.clipboard.writeText(code.payload);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      setError("Could not copy to clipboard — select the code text manually.");
    }
  }

  async function onRevoke(device: PairedDevice) {
    setRevokingId(device.id);
    setError(null);
    try {
      await revokeDevice(device.id);
      await refresh();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setRevokingId(null);
    }
  }

  const listening = status?.listening === true;

  async function onSetBindMode(mode: "loopback" | "lan") {
    setBindBusy(true);
    setBindNote(null);
    setError(null);
    try {
      const note = await setBridgeBindMode({
        mode,
        lanIp: mode === "lan" ? lanIp : null,
      });
      setBindNote(note);
      await refresh();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBindBusy(false);
    }
  }

  return (
    <div className="flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-3xl p-6">
        <h1 className="text-[20px] font-semibold">Devices &amp; Pairing</h1>
        <p className="mt-1 text-[13px] text-text-secondary">
          RelayClient devices pair by scanning the QR code below. Pairing is
          explicit and revocable; a revoked device stops receiving updates
          immediately.
        </p>

        {loading ? (
          <div className="mt-6 space-y-4">
            <SkeletonBlock height={64} />
            <SkeletonBlock height={280} />
            <SkeletonBlock height={120} />
          </div>
        ) : (
          <>
            {/* Bridge status */}
            <div className="mt-6 rounded-lg border border-border-subtle bg-surface p-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <Wifi
                    size={16}
                    strokeWidth={1.5}
                    className={listening ? "text-status-emerald" : "text-status-rose"}
                  />
                  <span className="text-[14px] font-medium">
                    {listening
                      ? `Bridge listening on 127.0.0.1:${status?.port ?? "?"}`
                      : "Bridge not listening"}
                  </span>
                </div>
                <button
                  type="button"
                  onClick={() => {
                    setRefreshing(true);
                    refresh().finally(() => setRefreshing(false));
                  }}
                  className="flex items-center gap-1.5 rounded-lg border border-border-subtle px-2.5 py-1.5 text-[13px] text-text-secondary hover:bg-elevated"
                >
                  <RefreshCw size={14} strokeWidth={1.5} className={refreshing ? "animate-spin" : ""} />
                  Refresh
                </button>
              </div>
              <dl className="mt-3 space-y-1 text-[13px] text-text-secondary">
                <div className="flex justify-between gap-4">
                  <dt>Bind address</dt>
                  <dd className="font-mono text-[12.5px] text-text-primary">
                    {status?.bind_addr ?? "—"} (loopback only)
                  </dd>
                </div>
                <div className="flex justify-between gap-4">
                  <dt>Host ID</dt>
                  <dd className="font-mono text-[12.5px] text-text-primary">
                    {status?.host_id ?? "—"}
                  </dd>
                </div>
                <div className="flex justify-between gap-4">
                  <dt>Paired devices</dt>
                  <dd className="text-text-primary">{status?.paired_devices ?? 0}</dd>
                </div>
                <div className="flex justify-between gap-4">
                  <dt>Connected now</dt>
                  <dd className="text-text-primary">{status?.connected_devices ?? 0}</dd>
                </div>
              </dl>
              {status?.error && (
                <p className="mt-3 text-[13px] text-status-rose">{status.error}</p>
              )}
              {error && (
                <p className="mt-3 text-[13px] text-status-rose">{error}</p>
              )}
            </div>

            {/* M5 LAN reachability — opt-in, applies on restart */}
            <div className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
              <div className="flex items-center gap-2">
                {status?.bind_mode === "lan" ? (
                  <Wifi size={16} strokeWidth={1.5} className="text-status-sky" />
                ) : (
                  <WifiOff size={16} strokeWidth={1.5} />
                )}
                <h2 className="text-[15px] font-medium">LAN reachability</h2>
              </div>
              <p className="mt-2 text-[13px] leading-relaxed text-text-secondary">
                By default the bridge listens on 127.0.0.1 only, so a phone on
                your Wi-Fi cannot reach it. LAN mode binds one explicit
                address on this network instead. Only enable it on a Wi-Fi
                network you trust — pairing still requires the single-use
                code, and a revoked device is cut off immediately.
              </p>
              {status?.bind_mode === "lan" && status.lan_endpoints.length > 0 && (
                <dl className="mt-3 space-y-1 text-[13px] text-text-secondary">
                  {status.lan_endpoints.map((ep) => (
                    <div key={ep} className="flex justify-between gap-4">
                      <dt>Reachable at</dt>
                      <dd className="font-mono text-[12.5px] text-text-primary">{ep}</dd>
                    </div>
                  ))}
                </dl>
              )}
              <div className="mt-3 flex flex-wrap items-center gap-2">
                <select
                  value={lanIp}
                  onChange={(e) => setLanIp(e.target.value)}
                  disabled={bindBusy || (bind?.candidates.length ?? 0) === 0}
                  className="rounded-lg border border-border-subtle bg-surface px-2.5 py-1.5 font-mono text-[12.5px]"
                  aria-label="LAN address to bind"
                >
                  {(bind?.candidates ?? []).map((ip) => (
                    <option key={ip} value={ip}>
                      {ip}
                    </option>
                  ))}
                  {(bind?.candidates.length ?? 0) === 0 && (
                    <option value="">No LAN interface found</option>
                  )}
                </select>
                {bind?.mode === "lan" ? (
                  <button
                    type="button"
                    disabled={bindBusy}
                    onClick={() => void onSetBindMode("loopback")}
                    className="rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] hover:bg-elevated disabled:opacity-50"
                  >
                    Switch back to loopback only
                  </button>
                ) : (
                  <button
                    type="button"
                    disabled={bindBusy || (bind?.candidates.length ?? 0) === 0}
                    onClick={() => void onSetBindMode("lan")}
                    className="rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white disabled:opacity-50"
                  >
                    Enable LAN bind
                  </button>
                )}
              </div>
              {bindNote && (
                <p className="mt-2 text-[13px] text-text-secondary">{bindNote}</p>
              )}
              {bind?.mode === "lan" && status?.bind_mode !== "lan" && (
                <p className="mt-2 text-[13px] text-status-amber">
                  LAN mode is set but not active yet — restart RelayDesk to apply it.
                </p>
              )}
            </div>

            {/* Pairing code + QR */}
            <div className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
              <div className="flex items-center gap-2">
                <QrCode size={16} strokeWidth={1.5} />
                <h2 className="text-[15px] font-medium">Pair a new device</h2>
              </div>
              {code ? (
                <div className="mt-4 flex flex-col items-center gap-4 sm:flex-row sm:items-start">
                  <div className="rounded-lg border border-border-subtle bg-white p-3">
                    <QRCode value={code.payload} size={192} />
                  </div>
                  <div className="min-w-0 flex-1 text-center sm:text-left">
                    <p className="text-[13px] text-text-secondary">
                      Scan with RelayClient, or enter the code manually:
                    </p>
                    <p className="mt-2 break-all font-mono text-[20px] font-semibold tracking-wider">
                      {code.code}
                    </p>
                    <p className="mt-2 text-[12px] text-text-secondary">
                      Single-use, expires{" "}
                      {new Date(code.expires_at_ms).toLocaleTimeString()}.
                    </p>
                    <button
                      type="button"
                      onClick={() => void onCopy()}
                      className="mt-3 flex items-center gap-1.5 rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] text-text-secondary hover:bg-elevated"
                    >
                      {copied ? (
                        <Check size={14} strokeWidth={1.5} className="text-status-emerald" />
                      ) : (
                        <Copy size={14} strokeWidth={1.5} />
                      )}
                      {copied ? "Copied" : "Copy pairing payload"}
                    </button>
                  </div>
                </div>
              ) : (
                <p className="mt-3 text-[13px] text-text-secondary">
                  No pairing code shown. Codes are generated on demand and
                  expire after 5 minutes.
                </p>
              )}
              <button
                type="button"
                onClick={() => void onGenerate()}
                disabled={generating || !listening}
                className="mt-4 rounded-lg bg-accent px-4 py-2 text-[13px] font-medium text-white disabled:opacity-50"
              >
                {generating ? "Generating…" : code ? "Generate a new code" : "Generate pairing code"}
              </button>
              {!listening && (
                <p className="mt-2 text-[13px] text-status-rose">
                  The bridge is not listening, so pairing is unavailable.
                </p>
              )}
            </div>

            {/* Paired devices */}
            <div className="mt-4 rounded-lg border border-border-subtle bg-surface p-4">
              <div className="flex items-center gap-2">
                <Smartphone size={16} strokeWidth={1.5} />
                <h2 className="text-[15px] font-medium">Paired devices</h2>
              </div>
              {devices.length === 0 ? (
                <p className="mt-3 text-[13px] text-text-secondary">
                  No devices paired yet. RelayClient (the mobile app) pairs
                  from this screen&apos;s QR code — enable LAN bind above
                  first if the phone is on Wi-Fi, since the bridge listens
                  on 127.0.0.1 by default.
                </p>
              ) : (
                <ul className="mt-3 divide-y divide-border-subtle">
                  {devices.map((d) => (
                    <li key={d.id} className="flex items-center justify-between gap-3 py-3">
                      <div className="min-w-0">
                        <p className="truncate text-[14px] font-medium">
                          {d.device_name}
                          {d.revoked_at != null && (
                            <span className="ml-2 rounded-full bg-status-rose/15 px-2 py-0.5 text-[11px] font-medium text-status-rose">
                              Revoked
                            </span>
                          )}
                        </p>
                        <p className="mt-0.5 text-[12px] text-text-secondary">
                          {d.platform}
                          {d.last_ip ? ` · ${d.last_ip}` : ""} · Last seen{" "}
                          {formatLastSeen(d.last_seen_at)}
                        </p>
                      </div>
                      {d.revoked_at == null && (
                        <button
                          type="button"
                          onClick={() => void onRevoke(d)}
                          disabled={revokingId === d.id}
                          className="flex shrink-0 items-center gap-1.5 rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] text-status-rose hover:bg-elevated disabled:opacity-50"
                        >
                          <Unplug size={14} strokeWidth={1.5} />
                          {revokingId === d.id ? "Revoking…" : "Revoke"}
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </>
        )}
      </div>
    </div>
  );
}
