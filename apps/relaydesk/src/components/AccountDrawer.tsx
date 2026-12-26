// Slide-over account drawer (DESIGN.md §5.4: 520–640px right overlay).
// Shows one worker's live state and its isolated partition, and opens the
// native provider view for sign-in. The provider page renders in a native
// child webview positioned over the placeholder rect below the control
// panel (worker_host.rs) — native webviews always render above HTML, so
// the drawer reports only the placeholder bounds and its own controls
// (close, status, picker) stay reachable. The drawer itself never
// pretends to be the provider page, and it never asks for provider
// credentials — sign-in happens natively inside the webview, and the
// host detects it automatically (login-state probe in lib.rs).
import { useCallback, useEffect, useRef, useState } from "react";
import { Crosshair, Eye, EyeOff, HeartPulse, Moon, Power, X } from "lucide-react";
import {
  cancelQueueItem,
  checkWorkerHealth,
  closeAccountView,
  getWorkerDiag,
  getWorkerDiags,
  openAccountView,
  pickerSkip,
  pickerStatus,
  savePickerSelectors,
  setAccountViewBounds,
  setWorkerStatus,
  startPicker,
  stopPicker,
  type CustomSelectors,
  type PickerStatus,
  type QueueItem,
  type SiteDriver,
  type DispatchDiag,
  type WorkerDiag,
  type Viewport,
  type Worker,
} from "../lib/api";
import StatusPill from "./StatusPill";

interface Props {
  worker: Worker;
  drivers: SiteDriver[];
  queue: QueueItem[];
  onClose: () => void;
  onChanged: () => void;
}

export default function AccountDrawer({ worker, drivers, queue, onClose, onChanged }: Props) {
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [viewOpen, setViewOpen] = useState(false);
  const placeholderRef = useRef<HTMLDivElement | null>(null);
  const viewOpenRef = useRef(false);
  // M5 visual element picker (DESIGN.md §3.5): click provider-page
  // elements to record custom selectors. Needs the account view open.
  const [picker, setPicker] = useState<PickerStatus | null>(null);
  const [pickerBusy, setPickerBusy] = useState(false);
  const [pickerNotice, setPickerNotice] = useState<string | null>(null);
  const [savedSelectors, setSavedSelectors] = useState<CustomSelectors | null>(null);
  const [diag, setDiag] = useState<WorkerDiag | null>(null);
  const [diagHistory, setDiagHistory] = useState<DispatchDiag[]>([]);

  // Last injection diagnostic, refreshed while the drawer is open so a
  // stuck job shows whether the prompt actually reached the provider.
  useEffect(() => {
    let cancelled = false;
    const load = () => {
      getWorkerDiag(worker.id)
        .then((d) => { if (!cancelled) setDiag(d); })
        .catch(() => {});
      getWorkerDiags(worker.id)
        .then((d) => { if (!cancelled) setDiagHistory(d); })
        .catch(() => {});
    };
    load();
    const timer = setInterval(load, 3000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [worker.id]);

  useEffect(() => {
    let cancelled = false;
    pickerStatus(worker.id)
      .then((s) => {
        if (cancelled) return;
        setPicker(s);
        setSavedSelectors(s.saved);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [worker.id]);

  // While a session is active, poll for picks (the overlay reports
  // each click through the worker-scoped command).
  useEffect(() => {
    if (!picker?.active) return;
    const timer = window.setInterval(() => {
      pickerStatus(worker.id)
        .then((s) => {
          setPicker(s);
          setSavedSelectors(s.saved);
        })
        .catch(() => undefined);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [picker?.active, worker.id]);

  const measurePlaceholder = useCallback((): Viewport | null => {
    const el = placeholderRef.current;
    if (!el) return null;
    const rect = el.getBoundingClientRect();
    if (rect.width < 10 || rect.height < 10) return null;
    return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
  }, []);

  // Open the native view over the placeholder once it is laid out, and
  // keep it aligned on resize (window resize, control panel height).
  useEffect(() => {
    if (!viewOpen) return;
    let cancelled = false;
    const bounds = measurePlaceholder();
    if (!bounds) {
      setViewOpen(false);
      setNotice("Account view could not be laid out — try again.");
      return;
    }
    openAccountView(worker.id, bounds)
      .then(() => {
        if (cancelled) return;
        viewOpenRef.current = true;
        setNotice(
          "Account view opened — sign in inside the provider page below. RelayDesk detects the sign-in automatically and releases queued messages.",
        );
        onChanged();
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        setViewOpen(false);
        setNotice(e instanceof Error ? e.message : String(e));
      });
    const el = placeholderRef.current;
    const observer = new ResizeObserver(() => {
      const next = measurePlaceholder();
      if (next) {
        setAccountViewBounds(worker.id, next).catch(() => undefined);
      }
    });
    if (el) observer.observe(el);
    return () => {
      cancelled = true;
      observer.disconnect();
    };
    // onChanged is a refresh callback; re-running on its identity
    // change would reopen the view, so it is deliberately excluded.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [viewOpen, worker.id, measurePlaceholder]);

  // Closing the drawer (X, Esc, switching worker) must not leave the
  // native webview floating over the app.
  useEffect(() => {
    return () => {
      if (viewOpenRef.current) {
        viewOpenRef.current = false;
        closeAccountView(worker.id).catch(() => undefined);
      }
    };
  }, [worker.id]);

  async function pickerRun(fn: () => Promise<PickerStatus | CustomSelectors | void>) {
    setPickerBusy(true);
    setPickerNotice(null);
    try {
      const result = await fn();
      if (result && typeof result === "object" && "active" in result) {
        setPicker(result as PickerStatus);
        setSavedSelectors((result as PickerStatus).saved);
      }
    } catch (e: unknown) {
      setPickerNotice(e instanceof Error ? e.message : String(e));
    } finally {
      setPickerBusy(false);
    }
  }

  const startCalibration = () =>
    pickerRun(async () => {
      const s = await startPicker(worker.id);
      setPickerNotice("Picker active — click the highlighted element in the provider page.");
      return s;
    });

  const skipStep = () => pickerRun(() => pickerSkip(worker.id));

  const stopCalibration = () =>
    pickerRun(async () => {
      await stopPicker(worker.id);
      const s = await pickerStatus(worker.id);
      setPickerNotice("Calibration stopped without saving.");
      return s;
    });

  const saveCalibration = () =>
    pickerRun(async () => {
      const saved = await savePickerSelectors(worker.id);
      setSavedSelectors(saved);
      setPickerNotice("Custom selectors saved for this worker.");
      const s = await pickerStatus(worker.id);
      return s;
    });

  const driver = drivers.find((d) => d.id === worker.driver_id);
  const workerQueue = queue.filter(
    (q) => q.account_id === worker.id && (q.status === "pending" || q.status === "running"),
  );

  async function run(fn: () => Promise<unknown>, ok: string) {
    setBusy(true);
    setNotice(null);
    try {
      await fn();
      setNotice(ok);
      onChanged();
    } catch (e: unknown) {
      setNotice(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  const closeView = () =>
    run(async () => {
      await closeAccountView(worker.id);
      viewOpenRef.current = false;
      setViewOpen(false);
    }, "Account view hidden — the worker keeps running in the background.");

  const closeDrawer = () => {
    if (viewOpenRef.current) {
      viewOpenRef.current = false;
      closeAccountView(worker.id).catch(() => undefined);
    }
    onClose();
  };

  const markSignedIn = () =>
    run(() => setWorkerStatus(worker.id, "idle"), "Marked as signed in — worker is Idle.");

  const toggleSleep = () =>
    run(
      () => setWorkerStatus(worker.id, worker.status === "sleeping" ? "idle" : "sleeping"),
      worker.status === "sleeping" ? "Worker woken." : "Worker put to sleep.",
    );

  return (
    <div
      className="absolute inset-y-0 right-0 z-20 flex w-[600px] max-w-full flex-col border-l border-border-subtle bg-surface shadow-lg"
      role="dialog"
      aria-label={`Account ${worker.alias}`}
    >
      <header className="flex items-center justify-between border-b border-border-subtle px-4 py-3">
        <div>
          <h2 className="font-mono text-[14px] font-semibold">@{worker.alias}</h2>
          <p className="text-[13px] text-text-secondary">{worker.display_name || `${worker.alias} (nama otomatis setelah masuk)`}</p>
        </div>
        <button
          type="button"
          aria-label="Close account drawer"
          onClick={closeDrawer}
          className="rounded-lg p-1.5 text-text-secondary hover:bg-elevated"
        >
          <X size={18} strokeWidth={1.5} />
        </button>
      </header>

      <div
        className={
          viewOpen
            ? "max-h-[45%] shrink-0 overflow-y-auto px-4 py-4"
            : "flex-1 overflow-y-auto px-4 py-4"
        }
      >
        <div className="flex flex-wrap items-center gap-2">
          <StatusPill status={worker.status} />
          <span className="rounded-full border border-border-subtle bg-elevated px-2 py-0.5 text-xs text-text-secondary">
            {worker.network_mode === "tunnel" ? "US Tunnel" : "Direct"}
          </span>
          {workerQueue.length > 0 && (
            <span className="rounded-full border border-border-subtle bg-elevated px-2 py-0.5 text-xs text-text-secondary">
              {workerQueue.length} queued
            </span>
          )}
          {worker.health_status === "needs_calibration" && (
            <span className="rounded-full border border-status-amber/50 bg-elevated px-2 py-0.5 text-xs font-semibold text-status-amber">
              Perlu kalibrasi
            </span>
          )}
          {worker.health_status === "ok" && (
            <span className="rounded-full border border-border-subtle bg-elevated px-2 py-0.5 text-xs text-status-emerald">
              Selector sehat
            </span>
          )}
        </div>

        <dl className="mt-4 space-y-2 text-[13px]">
          <div className="flex justify-between gap-4">
            <dt className="text-text-secondary">Provider</dt>
            <dd>{driver ? driver.name : worker.driver_id}</dd>
          </div>
          <div className="flex justify-between gap-4">
            <dt className="text-text-secondary">Provider URL</dt>
            <dd className="font-mono text-[12.5px]">{driver?.default_url ?? "—"}</dd>
          </div>
          <div className="flex justify-between gap-4">
            <dt className="text-text-secondary">Partition</dt>
            <dd className="font-mono text-[12.5px]">{worker.partition_dir}</dd>
          </div>
          <div className="flex justify-between gap-4">
            <dt className="text-text-secondary">Completion debounce</dt>
            <dd className="font-mono text-[12.5px]">
              {driver ? `${driver.stability_ms} ms` : "—"}
            </dd>
          </div>
        </dl>

        <div className="mt-5 space-y-2">
          <button
            type="button"
            disabled={busy}
            onClick={viewOpen ? closeView : () => setViewOpen(true)}
            className="flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-3 py-2 text-[14px] font-medium text-white disabled:opacity-60"
          >
            {viewOpen ? <EyeOff size={16} strokeWidth={1.5} /> : <Eye size={16} strokeWidth={1.5} />}
            {viewOpen ? "Hide account view" : "Open account view"}
          </button>
          <button
            type="button"
            disabled={busy || worker.status === "idle"}
            onClick={markSignedIn}
            className="w-full rounded-lg border border-border-subtle px-3 py-2 text-[14px] hover:bg-elevated disabled:opacity-60"
          >
            Mark as signed in
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={toggleSleep}
            className="flex w-full items-center justify-center gap-2 rounded-lg border border-border-subtle px-3 py-2 text-[14px] hover:bg-elevated disabled:opacity-60"
          >
            <Power size={16} strokeWidth={1.5} />
            {worker.status === "sleeping" ? "Wake worker" : "Sleep worker"}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              run(
                () => setWorkerStatus(worker.id, "login_required"),
                "Marked as login required.",
              )
            }
            className="flex w-full items-center justify-center gap-2 rounded-lg border border-border-subtle px-3 py-2 text-[14px] hover:bg-elevated disabled:opacity-60"
          >
            <Moon size={16} strokeWidth={1.5} />
            Mark login required
          </button>
        </div>

        {notice && (
          <p className="mt-3 rounded-lg bg-elevated px-3 py-2 text-[13px] text-text-secondary">
            {notice}
          </p>
        )}

        <div className="mt-5 rounded-lg border border-border-subtle p-3">
          <div className="flex items-center gap-2">
            <HeartPulse size={15} strokeWidth={1.5} />
            <h3 className="text-[13px] font-semibold">Kesehatan selector</h3>
          </div>
          <p className="mt-1.5 text-[13px] leading-relaxed text-text-secondary">
            {worker.health_status === "needs_calibration"
              ? "Kotak input tidak ditemukan pada pemeriksaan terakhir — halaman provider mungkin berubah. Kalibrasi ulang selector di bawah."
              : worker.health_detail
                ? worker.health_detail
                : "Belum diperiksa. Pemeriksaan berjalan otomatis saat account view terbuka."}
            {worker.health_checked_at
              ? ` Terakhir diperiksa ${new Date(worker.health_checked_at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}.`
              : ""}
          </p>
          <button type="button" disabled={busy}
            onClick={() => run(() => checkWorkerHealth(worker.id), "Pemeriksaan selector dimulai — hasilnya muncul di badge worker.")}
            className="mt-3 rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] hover:bg-elevated disabled:opacity-50">
            Periksa selector sekarang
          </button>
        </div>

        {/* M5 visual element picker (DESIGN.md §3.5) */}
        <div className="mt-5 rounded-lg border border-border-subtle p-3">
          <div className="flex items-center gap-2">
            <Crosshair size={15} strokeWidth={1.5} />
            <h3 className="text-[13px] font-semibold">Calibrate selectors</h3>
          </div>
          <p className="mt-1.5 text-[13px] leading-relaxed text-text-secondary">
            Click the provider page&apos;s chat input, send button, streaming
            indicator, and reply bubble to record custom selectors for this
            worker — no code editing. Calibration clicks only record the
            element; they never send a message. Requires the account view
            open. Tip: type a few characters first so the send button
            appears, then start calibration.
          </p>
          {picker?.active && picker.current_label && (
            <p className="mt-2 rounded-lg bg-accent/10 px-3 py-2 text-[13px] text-accent">
              Now pick: {picker.current_label}
              {picker.current_skippable ? " (optional — you can skip it)" : ""}
            </p>
          )}
          {picker && picker.picked.length > 0 && (
            <dl className="mt-2 space-y-1 text-[13px]">
              {picker.picked.map((p) => (
                <div key={p.step} className="flex justify-between gap-3">
                  <dt className="text-text-secondary">{p.label}</dt>
                  <dd className="font-mono text-[12.5px]">{p.selector}</dd>
                </div>
              ))}
            </dl>
          )}
          {pickerNotice && (
            <p className="mt-2 text-[13px] text-text-secondary">{pickerNotice}</p>
          )}
          <div className="mt-3 flex flex-wrap gap-2">
            {!picker?.active ? (
              <button
                type="button"
                disabled={pickerBusy || !viewOpen}
                onClick={startCalibration}
                className="rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white disabled:opacity-50"
              >
                Start calibration
              </button>
            ) : (
              <>
                {picker.current_skippable && (
                  <button
                    type="button"
                    disabled={pickerBusy}
                    onClick={skipStep}
                    className="rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] hover:bg-elevated disabled:opacity-50"
                  >
                    Skip this step
                  </button>
                )}
                <button
                  type="button"
                  disabled={pickerBusy || !picker.is_complete}
                  onClick={saveCalibration}
                  className="rounded-lg bg-accent px-3 py-1.5 text-[13px] font-medium text-white disabled:opacity-50"
                >
                  Save selectors
                </button>
                <button
                  type="button"
                  disabled={pickerBusy}
                  onClick={stopCalibration}
                  className="rounded-lg border border-border-subtle px-3 py-1.5 text-[13px] hover:bg-elevated disabled:opacity-50"
                >
                  Stop without saving
                </button>
              </>
            )}
          </div>
          {!viewOpen && (
            <p className="mt-2 text-[12px] text-text-secondary">
              Open the account view first — the picker needs the live provider page.
            </p>
          )}
          {savedSelectors && (
            <p className="mt-2 text-[12px] text-text-secondary">
              Saved selectors: input{" "}
              <span className="font-mono">{savedSelectors.input_selector}</span>
              {", reply "}
              <span className="font-mono">{savedSelectors.message_selector}</span>
            </p>
          )}
        </div>

        <p className="mt-4 text-[13px] leading-relaxed text-text-secondary">
          Sign in inside the provider page below, with your own account.
          RelayDesk never asks for or stores provider passwords, and it
          detects the sign-in automatically. Dispatch to this worker
          waits until the account is signed in and Idle.
        </p>

        {workerQueue.length > 0 && (
          <div className="mt-5">
            <h3 className="text-[13px] font-semibold">Queued for this worker</h3>
            {diag && (
              <p className="mt-2 rounded-lg border border-border-subtle px-3 py-2 font-mono text-[12.5px] text-text-secondary">
                Last dispatch: input {diag.input_found ? "found" : "NOT found"} ·{" "}
                {diag.submit_action} · composer{" "}
                {diag.composer_cleared ? "cleared" : "still holds the prompt"}
                {diag.detail ? ` · ${diag.detail}` : ""}
              </p>
            )}
            <ul className="mt-2 space-y-2">
              {workerQueue.map((q) => (
                <li
                  key={q.id}
                  className="flex items-start justify-between gap-3 rounded-lg border border-border-subtle px-3 py-2"
                >
                  <div className="min-w-0">
                    <p className="text-[13px]">{q.prompt_text}</p>
                    <p className="mt-0.5 font-mono text-[12.5px] text-text-secondary">
                      {q.status}
                      {(q.attempt_count ?? 0) > 0 ? " · percobaan ulang 1/1" : ""}
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      cancelQueueItem(q.id)
                        .then(() => onChanged())
                        .catch((e) => setNotice(String(e)));
                    }}
                    className="shrink-0 rounded-md border border-border-subtle px-2 py-1 text-[12.5px] text-text-secondary hover:text-text-primary"
                  >
                    Cancel
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>

      {diagHistory.length > 0 && (
        <div className="border-t border-border-subtle px-4 py-3">
          <h3 className="text-[13px] font-semibold">Riwayat diagnostik dispatch (20 terakhir)</h3>
          <ul className="mt-2 max-h-40 space-y-1 overflow-y-auto font-mono text-[12px] text-text-secondary">
            {diagHistory.map((d) => (
              <li key={d.id} className="truncate" title={d.detail}>
                {new Date(d.created_at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
                {" · input "}{d.input_found ? "found" : "NOT found"}{" · "}{d.submit_action}
                {" · composer "}{d.composer_cleared ? "cleared" : "holds prompt"}
                {d.detail ? ` · ${d.detail}` : ""}
              </li>
            ))}
          </ul>
        </div>
      )}

      {viewOpen && (
        <div
          ref={placeholderRef}
          className="min-h-[240px] flex-1 border-t border-border-subtle bg-elevated"
          aria-label="Provider account view"
        />
      )}
    </div>
  );
}
