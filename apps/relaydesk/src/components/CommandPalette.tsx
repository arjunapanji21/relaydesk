// Command palette (DESIGN.md §5.6: Ctrl/Cmd + K). A filterable list
// of navigation and focus actions — no fuzzy search library, just a
// substring match over the action labels. Emoji-free; Lucide icons at
// 1.5px stroke. DESIGN.md tokens only.
import { useMemo, useState } from "react";
import { Command, X } from "lucide-react";

export interface PaletteAction {
  id: string;
  label: string;
  hint: string;
  run: () => void;
}

interface Props {
  actions: PaletteAction[];
  onClose: () => void;
}

export default function CommandPalette({ actions, onClose }: Props) {
  const [query, setQuery] = useState("");
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return actions;
    return actions.filter((a) => a.label.toLowerCase().includes(q));
  }, [actions, query]);

  return (
    <div
      className="fixed inset-0 z-40 flex items-start justify-center bg-black/40 px-4 pt-24"
      role="dialog"
      aria-label="Command palette"
      onClick={onClose}
    >
      <div
        className="w-full max-w-md overflow-hidden rounded-lg border border-border-subtle bg-surface shadow-lg"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2 border-b border-border-subtle px-3 py-2">
          <Command size={16} strokeWidth={1.5} className="text-text-secondary" />
          <input
            type="text"
            autoFocus
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && filtered.length > 0) {
                e.preventDefault();
                filtered[0].run();
                onClose();
              }
              if (e.key === "Escape") {
                e.preventDefault();
                onClose();
              }
            }}
            placeholder="Type a command…"
            aria-label="Command palette"
            className="min-w-0 flex-1 bg-transparent text-[14px] outline-none placeholder:text-text-secondary"
          />
          <button
            type="button"
            aria-label="Close command palette"
            onClick={onClose}
            className="rounded-lg p-1 text-text-secondary hover:bg-elevated"
          >
            <X size={16} strokeWidth={1.5} />
          </button>
        </div>
        <ul className="max-h-80 overflow-y-auto py-1">
          {filtered.length === 0 ? (
            <li className="px-3 py-2 text-[13px] text-text-secondary">
              No matching command.
            </li>
          ) : (
            filtered.map((a) => (
              <li key={a.id}>
                <button
                  type="button"
                  onClick={() => {
                    a.run();
                    onClose();
                  }}
                  className="flex w-full items-center justify-between gap-3 px-3 py-2 text-left text-[14px] hover:bg-elevated"
                >
                  <span>{a.label}</span>
                  <span className="text-[12px] text-text-secondary">{a.hint}</span>
                </button>
              </li>
            ))
          )}
        </ul>
      </div>
    </div>
  );
}
