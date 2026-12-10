// Status pill colors from docs/DESIGN.md §5.1.
// idle -> emerald, busy -> amber, login_required / tunnel_offline -> rose.
// sleeping has no color in the spec, so it uses neutral secondary text.
const STATUS_STYLE: Record<string, { dot: string; label: string }> = {
  idle: { dot: "bg-status-emerald", label: "Idle" },
  busy: { dot: "bg-status-amber", label: "Busy" },
  sleeping: { dot: "bg-text-secondary", label: "Sleeping" },
  login_required: { dot: "bg-status-rose", label: "Login required" },
  tunnel_offline: { dot: "bg-status-rose", label: "Tunnel offline" },
};

export default function StatusPill({ status }: { status: string }) {
  const style = STATUS_STYLE[status] ?? {
    dot: "bg-text-secondary",
    label: status,
  };
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full border border-border-subtle bg-elevated px-2 py-0.5 text-xs text-text-secondary">
      <span className={`h-1.5 w-1.5 rounded-full ${style.dot}`} aria-hidden />
      {style.label}
    </span>
  );
}
