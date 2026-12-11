// Slide-over account drawer (DESIGN.md §5.4: 520–640px right overlay).
// Shows one worker's live state and its isolated partition, and opens the
// native provider view for sign-in. The provider page renders in a native
// child webview positioned over this drawer (worker_host.rs); the drawer
// itself never pretends to be the provider page, and it never asks for
// provider credentials — sign-in happens natively inside the webview.
import { useState } from "react";
import { Eye, EyeOff, Moon, Power, X } from "lucide-react";
import {
  closeAccountView,
  openAccountView,
  setWorkerStatus,
  type QueueItem,
  type SiteDriver,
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

  const openView = () =>
    run(async () => {
      const result = await openAccountView(worker.id);
      setViewOpen(true);
      return result;
    }, "Account view opened — sign in inside the provider page on the right.");

  const closeView = () =>
    run(async () => {
      await closeAccountView(worker.id);
      setViewOpen(false);
    }, "Account view closed.");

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
          <p className="text-[13px] text-text-secondary">{worker.display_name}</p>
        </div>
        <button
          type="button"
          aria-label="Close account drawer"
          onClick={onClose}
          className="rounded-lg p-1.5 text-text-secondary hover:bg-elevated"
        >
          <X size={18} strokeWidth={1.5} />
        </button>
      </header>

      <div className="flex-1 overflow-y-auto px-4 py-4">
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
            onClick={viewOpen ? closeView : openView}
            className="flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-3 py-2 text-[14px] font-medium text-white disabled:opacity-60"
          >
            {viewOpen ? <EyeOff size={16} strokeWidth={1.5} /> : <Eye size={16} strokeWidth={1.5} />}
            {viewOpen ? "Close account view" : "Open account view"}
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

        <p className="mt-4 text-[13px] leading-relaxed text-text-secondary">
          Sign in inside the provider page that opens on the right, with your own account.
          RelayDesk never asks for or stores provider passwords. Dispatch to this worker
          waits until the account is signed in and Idle.
        </p>

        {workerQueue.length > 0 && (
          <div className="mt-5">
            <h3 className="text-[13px] font-semibold">Queued for this worker</h3>
            <ul className="mt-2 space-y-2">
              {workerQueue.map((q) => (
                <li
                  key={q.id}
                  className="rounded-lg border border-border-subtle px-3 py-2"
                >
                  <p className="text-[13px]">{q.prompt_text}</p>
                  <p className="mt-0.5 font-mono text-[12.5px] text-text-secondary">
                    {q.status}
                  </p>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>
    </div>
  );
}
