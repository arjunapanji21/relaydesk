// Keyboard shortcuts reference (DESIGN.md §5.6 + M4 browser tab
// shortcuts). Rendered from the Settings view and from the "?" key.
// Emoji-free; Lucide icons at 1.5px stroke. DESIGN.md tokens only.
import { Keyboard, X } from "lucide-react";

export interface ShortcutRow {
  keys: string;
  action: string;
}

export const SHORTCUTS: ShortcutRow[] = [
  { keys: "Ctrl / Cmd + 1", action: "Switch to Relay Chat" },
  { keys: "Ctrl / Cmd + 2", action: "Switch to Built-in Browser" },
  { keys: "Ctrl / Cmd + 3", action: "Switch to Tunnel Manager" },
  { keys: "Ctrl / Cmd + 4", action: "Switch to Mobile Pairing" },
  { keys: "Ctrl / Cmd + K", action: "Open command palette" },
  { keys: "Ctrl / Cmd + ,", action: "Buka Pengaturan" },
  { keys: "/", action: "Focus the chat composer" },
  { keys: "?", action: "Show this shortcuts list" },
  { keys: "Esc", action: "Close drawer, palette, or this list" },
  { keys: "Ctrl / Cmd + T", action: "Open a new browser tab (Browser view)" },
  { keys: "Ctrl / Cmd + W", action: "Close the active browser tab (Browser view)" },
  { keys: "Ctrl / Cmd + Shift + U", action: "Cycle the active tab network mode (Browser view)" },
  { keys: "Enter", action: "Send prompt (composer)" },
  { keys: "Shift + Enter", action: "Insert newline (composer)" },
];

interface Props {
  onClose: () => void;
}

export default function ShortcutsModal({ onClose }: Props) {
  return (
    <div
      className="fixed inset-0 z-40 flex items-start justify-center bg-black/40 px-4 pt-24"
      role="dialog"
      aria-label="Keyboard shortcuts"
      onClick={onClose}
    >
      <div
        className="w-full max-w-md rounded-lg border border-border-subtle bg-surface p-5 shadow-lg"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Keyboard size={16} strokeWidth={1.5} />
            <h2 className="text-[15px] font-semibold">Keyboard shortcuts</h2>
          </div>
          <button
            type="button"
            aria-label="Close shortcuts"
            onClick={onClose}
            className="rounded-lg p-1.5 text-text-secondary hover:bg-elevated"
          >
            <X size={16} strokeWidth={1.5} />
          </button>
        </div>
        <dl className="mt-4 space-y-2">
          {SHORTCUTS.map((s) => (
            <div key={s.keys + s.action} className="flex items-center justify-between gap-4">
              <dt className="text-[13px] text-text-secondary">{s.action}</dt>
              <dd className="shrink-0 rounded border border-border-subtle bg-elevated px-2 py-0.5 font-mono text-[12px]">
                {s.keys}
              </dd>
            </div>
          ))}
        </dl>
        <p className="mt-4 text-[12px] text-text-secondary">
          On macOS use Cmd; on Windows and Linux use Ctrl. Tab shortcuts
          only apply while the Built-in Browser view is open.
        </p>
      </div>
    </div>
  );
}
