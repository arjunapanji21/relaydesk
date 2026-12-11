// Worker status bottom sheet (M5, DESIGN.md §5.5, PRD FR-MOBILE-03).
// Lists every desktop AI account with its live status, network route,
// and queue depth, from the latest `sync.snapshot` / `worker.status`
// events. A worker that needs desktop login shows an honest alert
// banner — the phone cannot sign the account in.
import { TriangleAlert, X } from "lucide-react";
import type { WorkerStatusView } from "../../../../packages/shared/src/protocol";
import StatusPill from "./StatusPill";

interface Props {
  workers: WorkerStatusView[];
  onClose: () => void;
}

export default function WorkerSheet({ workers, onClose }: Props) {
  const needsLogin = workers.filter((w) => w.status === "login_required");
  const ready = workers.filter((w) => w.status === "idle").length;
  const busy = workers.filter((w) => w.status === "busy").length;

  return (
    <div
      className="fixed inset-0 z-40 flex items-end justify-center bg-black/40"
      role="dialog"
      aria-label="Worker status"
      onClick={onClose}
    >
      <div
        className="max-h-[75%] w-full max-w-md overflow-y-auto rounded-t-2xl border border-border-subtle bg-surface p-4"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between">
          <h2 className="text-[15px] font-semibold">
            Workers — {ready} Ready, {busy} Busy
          </h2>
          <button
            type="button"
            aria-label="Close worker status"
            onClick={onClose}
            className="rounded-lg p-1.5 text-text-secondary hover:bg-elevated"
          >
            <X size={16} strokeWidth={1.5} />
          </button>
        </div>

        {needsLogin.length > 0 && (
          <p className="mt-3 flex items-start gap-2 rounded-lg bg-status-rose/10 px-3 py-2 text-[13px] text-status-rose">
            <TriangleAlert size={15} strokeWidth={1.5} className="mt-0.5 shrink-0" />
            {needsLogin.map((w) => `@${w.alias}`).join(", ")} need{needsLogin.length > 1 ? "" : "s"}{" "}
            desktop login — open the account view on RelayDesk and sign in.
          </p>
        )}

        {workers.length === 0 ? (
          <p className="mt-3 text-[13px] text-text-secondary">
            No workers reported by the desktop yet. Add an account in
            RelayDesk — the sheet updates when the next snapshot arrives.
          </p>
        ) : (
          <ul className="mt-3 space-y-2">
            {workers.map((w) => (
              <li
                key={w.alias}
                className="flex items-center justify-between gap-3 rounded-lg border border-border-subtle px-3 py-2.5"
              >
                <div className="min-w-0">
                  <p className="font-mono text-[13px] font-medium">@{w.alias}</p>
                  <p className="text-[12px] text-text-secondary">
                    {w.queueLength > 0
                      ? `Queue depth ${w.queueLength}`
                      : "Queue empty"}
                  </p>
                </div>
                <StatusPill status={w.status} />
              </li>
            ))}
          </ul>
        )}
        <p className="mt-3 text-[12px] text-text-secondary">
          Live from the desktop bridge. Network route (Direct / US Tunnel)
          is shown per worker in the desktop Workers Pool.
        </p>
      </div>
    </div>
  );
}
