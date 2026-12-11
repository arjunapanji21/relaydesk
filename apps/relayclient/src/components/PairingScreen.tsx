// RelayClient pairing screen (M5, DESIGN.md §5.5, PRD FR-MOBILE-01).
// Two working paths:
// * Paste the QR payload JSON (the desktop Pairing view has a "Copy
//   pairing payload" button) — the full DESIGN.md §4.1 payload.
// * Manual entry: endpoint + pairing code + device name.
// The native camera scan (tauri-plugin-barcode-scanner) is NOT wired
// here: the plugin is not in the offline cargo/npm cache, so a scan
// button would be a dead button. It is shown disabled with the reason
// instead of pretending to scan. The manual paths work against the
// real bridge today (verified by the shared client's node smoke test).
import { useState } from "react";
import { Camera, Link2, QrCode, ScanLine } from "lucide-react";
import { BridgeClient } from "../../../../packages/shared/src/bridgeClient";
import { parseQrPayload } from "../../../../packages/shared/src/protocol";

interface Props {
  onPaired: (result: {
    hostId: string;
    hostName: string;
    endpoint: string;
    deviceToken: string;
    lanEndpoint: string | null;
  }) => void;
}

export default function PairingScreen({ onPaired }: Props) {
  const [mode, setMode] = useState<"paste" | "manual">("paste");
  const [payload, setPayload] = useState("");
  const [endpoint, setEndpoint] = useState("http://192.168.1.15:47821");
  const [code, setCode] = useState("");
  const [deviceName, setDeviceName] = useState("");
  const [platform, setPlatform] = useState<"ios" | "android">(() =>
    /iPhone|iPad|iPod/i.test(navigator.userAgent) ? "ios" : "android",
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function pair() {
    setBusy(true);
    setError(null);
    try {
      const client = new BridgeClient();
      const qrJson =
        mode === "paste"
          ? payload.trim()
          : JSON.stringify({
              v: 1,
              hostName: "RelayDesk",
              endpoints: [endpoint.trim()],
              pairingCode: code.trim(),
            });
      const parsed = parseQrPayload(qrJson);
      const result = await client.pair(
        qrJson,
        deviceName.trim() || "RelayClient",
        platform,
      );
      const lanEndpoint =
        parsed.endpoints.find((e) => !e.includes("127.0.0.1")) ?? null;
      onPaired({
        hostId: result.hostId,
        hostName: parsed.hostName,
        endpoint: result.endpoint,
        deviceToken: result.deviceToken,
        lanEndpoint,
      });
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex-1 overflow-y-auto px-4 py-6">
      <div className="mx-auto w-full max-w-md">
        <h1 className="text-[20px] font-semibold">Pair with RelayDesk</h1>
        <p className="mt-1 text-[13px] leading-relaxed text-text-secondary">
          Pairing exchanges the desktop&apos;s single-use code for a device
          token. The code expires after 5 minutes and can only be used once.
        </p>

        <div className="mt-5 flex gap-2">
          <button
            type="button"
            onClick={() => setMode("paste")}
            className={`flex-1 rounded-lg border px-3 py-2 text-[13px] font-medium ${
              mode === "paste"
                ? "border-accent bg-accent/10 text-accent"
                : "border-border-subtle text-text-secondary"
            }`}
          >
            Paste QR payload
          </button>
          <button
            type="button"
            onClick={() => setMode("manual")}
            className={`flex-1 rounded-lg border px-3 py-2 text-[13px] font-medium ${
              mode === "manual"
                ? "border-accent bg-accent/10 text-accent"
                : "border-border-subtle text-text-secondary"
            }`}
          >
            Manual entry
          </button>
        </div>

        {mode === "paste" ? (
          <div className="mt-4">
            <label htmlFor="qr-payload" className="text-[13px] font-medium">
              QR payload JSON
            </label>
            <textarea
              id="qr-payload"
              value={payload}
              onChange={(e) => setPayload(e.target.value)}
              placeholder='{"v":1,"hostName":"RelayDesk","endpoints":["http://192.168.1.15:47821"],"pairingCode":"…"}'
              rows={5}
              className="mt-1 w-full rounded-lg border border-border-subtle bg-elevated px-3 py-2 font-mono text-[12.5px] outline-none placeholder:text-text-secondary"
            />
            <p className="mt-1 text-[12px] text-text-secondary">
              From the desktop: Mobile Pairing → Generate pairing code → Copy
              pairing payload.
            </p>
          </div>
        ) : (
          <div className="mt-4 space-y-3">
            <div>
              <label htmlFor="endpoint" className="text-[13px] font-medium">
                Desktop endpoint
              </label>
              <input
                id="endpoint"
                type="text"
                value={endpoint}
                onChange={(e) => setEndpoint(e.target.value)}
                placeholder="http://192.168.1.15:47821"
                className="mt-1 w-full rounded-lg border border-border-subtle bg-elevated px-3 py-2 font-mono text-[12.5px] outline-none"
              />
              <p className="mt-1 text-[12px] text-text-secondary">
                The LAN address from the desktop Pairing view (enable LAN bind
                there first), or http://127.0.0.1:47821 for a test client on
                the same machine.
              </p>
            </div>
            <div>
              <label htmlFor="code" className="text-[13px] font-medium">
                Pairing code
              </label>
              <input
                id="code"
                type="text"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                placeholder="32-character code"
                className="mt-1 w-full rounded-lg border border-border-subtle bg-elevated px-3 py-2 font-mono text-[12.5px] outline-none"
              />
            </div>
          </div>
        )}

        <div className="mt-4 grid grid-cols-2 gap-3">
          <div>
            <label htmlFor="device-name" className="text-[13px] font-medium">
              Device name
            </label>
            <input
              id="device-name"
              type="text"
              value={deviceName}
              onChange={(e) => setDeviceName(e.target.value)}
              placeholder="My Phone"
              className="mt-1 w-full rounded-lg border border-border-subtle bg-elevated px-3 py-2 text-[13px] outline-none"
            />
          </div>
          <div>
            <label htmlFor="platform" className="text-[13px] font-medium">
              Platform
            </label>
            <select
              id="platform"
              value={platform}
              onChange={(e) => setPlatform(e.target.value as "ios" | "android")}
              className="mt-1 w-full rounded-lg border border-border-subtle bg-elevated px-3 py-2 text-[13px] outline-none"
            >
              <option value="android">Android</option>
              <option value="ios">iOS</option>
            </select>
          </div>
        </div>

        {error && (
          <p className="mt-4 rounded-lg bg-status-rose/10 px-3 py-2 text-[13px] text-status-rose">
            {error}
          </p>
        )}

        <button
          type="button"
          disabled={busy}
          onClick={pair}
          className="mt-5 flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-4 py-2.5 text-[14px] font-medium text-white disabled:opacity-50"
        >
          <Link2 size={16} strokeWidth={1.5} />
          {busy ? "Pairing…" : "Pair with RelayDesk"}
        </button>

        <div className="mt-5 rounded-lg border border-border-subtle p-4">
          <div className="flex items-center gap-2">
            <ScanLine size={15} strokeWidth={1.5} className="text-text-secondary" />
            <h2 className="text-[13px] font-semibold">Camera QR scan</h2>
          </div>
          <p className="mt-1.5 text-[13px] leading-relaxed text-text-secondary">
            Not available in this build: the native barcode-scanner plugin
            is not in the offline build cache, so a scan button would do
            nothing. Paste the payload or enter the code manually instead —
            both use the same pairing exchange. Camera scanning arrives
            with the first device build that bundles the plugin.
          </p>
          <button
            type="button"
            disabled
            className="mt-3 flex items-center gap-2 rounded-lg border border-border-subtle px-3 py-2 text-[13px] text-text-secondary opacity-50"
          >
            <Camera size={15} strokeWidth={1.5} />
            Scan QR code (unavailable in this build)
          </button>
        </div>

        <p className="mt-4 flex items-start gap-2 text-[12px] leading-relaxed text-text-secondary">
          <QrCode size={14} strokeWidth={1.5} className="mt-0.5 shrink-0" />
          Your device token is stored on this phone and never leaves it
          except to authenticate to your own RelayDesk. Revoke it any time
          from the desktop&apos;s Devices list.
        </p>
      </div>
    </div>
  );
}
