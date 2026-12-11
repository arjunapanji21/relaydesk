// Status pill for RelayClient — same statuses and tokens as the
// desktop shell (DESIGN.md §5.1). Emoji-free.
interface Props {
  status: string;
}

const LABELS: Record<string, string> = {
  idle: "Ready",
  busy: "Busy",
  sleeping: "Sleeping",
  login_required: "Login required",
  tunnel_offline: "Tunnel offline",
};

const COLORS: Record<string, string> = {
  idle: "bg-status-emerald/15 text-status-emerald",
  busy: "bg-status-amber/15 text-status-amber",
  sleeping: "bg-elevated text-text-secondary",
  login_required: "bg-status-rose/15 text-status-rose",
  tunnel_offline: "bg-status-rose/15 text-status-rose",
};

export default function StatusPill({ status }: Props) {
  const label = LABELS[status] ?? status;
  const color = COLORS[status] ?? "bg-elevated text-text-secondary";
  return (
    <span
      className={`inline-flex shrink-0 items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium ${color}`}
    >
      <span className="h-1.5 w-1.5 rounded-full bg-current" />
      {label}
    </span>
  );
}
