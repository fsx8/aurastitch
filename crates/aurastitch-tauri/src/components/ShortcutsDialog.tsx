import React, { useEffect, useMemo, useRef, useState } from "react";
import type { Command } from "../commands/types";
import { eventToKeyCombo, formatKeyCombo, type KeyCombo } from "../shortcuts/keys";
import type { DefaultShortcutConflict } from "../shortcuts/keymap";
import { useTr } from "../i18n";

function normalizeForSearch(s: string): string {
  return s.toLowerCase().replace(/\s+/g, " ").trim();
}

export function ShortcutsDialog(props: {
  open: boolean;
  commands: Command[];
  shortcutsByCommandId: Record<string, KeyCombo[]>;
  defaultConflicts: DefaultShortcutConflict[];
  onBind: (combo: KeyCombo, commandId: string) => void;
  onUnbind: (combo: KeyCombo) => void;
  onResetAll: () => void;
  onClose: () => void;
}) {
  const {
    open,
    commands,
    shortcutsByCommandId,
    defaultConflicts,
    onBind,
    onUnbind,
    onResetAll,
    onClose,
  } = props;
  const tr = useTr();
  const [query, setQuery] = useState("");
  const [captureForCommandId, setCaptureForCommandId] = useState<string | null>(null);
  const lastActiveRef = useRef<HTMLElement | null>(null);

  const rows = useMemo(() => {
    const q = normalizeForSearch(query);
    const tokens = q ? q.split(" ") : [];
    return commands
      .map((c) => {
        const shortcuts = shortcutsByCommandId[c.id] ?? [];
        const search = normalizeForSearch(
          [c.title, c.category, c.id, ...(c.keywords ?? []), ...shortcuts.map((s) => formatKeyCombo(s))].join(" ")
        );
        return { c, shortcuts, search };
      })
      .filter((r) => tokens.every((t) => r.search.includes(t)))
      .sort((a, b) => `${a.c.category}:${a.c.title}`.localeCompare(`${b.c.category}:${b.c.title}`));
  }, [commands, query, shortcutsByCommandId]);

  useEffect(() => {
    if (!open) return;
    lastActiveRef.current = document.activeElement as HTMLElement | null;
    setQuery("");
    setCaptureForCommandId(null);
  }, [open]);

  useEffect(() => {
    if (open) return;
    try {
      lastActiveRef.current?.focus();
    } catch {
      // ignore
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    if (!captureForCommandId) return;

    function onKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape") {
        // Escape cancels capture (do not bind Escape).
        e.preventDefault();
        e.stopPropagation();
        setCaptureForCommandId(null);
        return;
      }
      const combo = eventToKeyCombo(e);
      if (!combo || !captureForCommandId) return;
      e.preventDefault();
      e.stopPropagation();
      onBind(combo, captureForCommandId);
      setCaptureForCommandId(null);
    }

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open, captureForCommandId, onBind]);

  if (!open) return null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={tr("Keyboard shortcuts")}
      className="fixed inset-0 z-[10000] flex items-start justify-center bg-neutral/60 px-3 pb-3 pt-[8vh] backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          if (captureForCommandId) setCaptureForCommandId(null);
          else onClose();
        }
      }}
    >
      <div
        className="w-full max-w-[980px] overflow-hidden rounded-[1rem] border border-base-300 bg-base-100 shadow-2xl"
      >
        <div className="flex flex-wrap items-center gap-3 border-b border-base-300 p-3">
          <div className="text-sm font-semibold">{tr("Keyboard Shortcuts")}</div>
          <div className="flex-1" />
          <button onClick={onResetAll} className="btn btn-ghost btn-sm" aria-label={tr("Reset all shortcuts")}>
            {tr("Reset")}
          </button>
          <button onClick={onClose} className="btn btn-ghost btn-sm" aria-label={tr("Close shortcuts dialog")}>
            {tr("Close")}
          </button>
        </div>

        {defaultConflicts.length > 0 && (
          <div className="border-b border-base-300 bg-warning/10 p-3">
            <div className="text-sm font-semibold">{tr("Shortcut conflicts detected")}</div>
            <div className="mt-1 text-xs text-base-content/60">
              {tr("The following default shortcuts have conflicts. The first command listed wins:")}
            </div>
            <ul className="mt-2 list-disc pl-5 text-xs text-warning-content">
              {defaultConflicts.map((c) => (
                <li key={c.combo}>
                  <span className="font-mono font-semibold">{formatKeyCombo(c.combo)}</span>:{" "}
                  {c.commandIds
                    .map((id) => {
                      const found = commands.find((cmd) => cmd.id === id);
                      return found ? found.title : id;
                    })
                    .join(", ")}
                </li>
              ))}
            </ul>
          </div>
        )}

        <div className="border-b border-base-300 p-3">
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tr("Search commands or shortcuts...")}
            aria-label={tr("Shortcuts search")}
            className="input input-bordered w-full"
          />
          {captureForCommandId && (
            <div className="mt-2 text-sm text-base-content/60">
              {tr("Press a key combination to bind... (Esc to cancel)")}
            </div>
          )}
        </div>

        <div className="max-h-[60vh] overflow-auto">
          <table className="table table-zebra">
            <thead>
              <tr className="text-xs text-base-content/60">
                <th>{tr("Command")}</th>
                <th>{tr("Shortcuts")}</th>
                <th className="w-[120px]" />
              </tr>
            </thead>
            <tbody>
              {rows.map(({ c, shortcuts }) => (
                <tr key={c.id}>
                  <td>
                    <div className="text-sm font-semibold">{c.title}</div>
                    <div className="text-xs text-base-content/60">{c.category}</div>
                  </td>
                  <td>
                    <div className="flex flex-wrap gap-1.5">
                      {shortcuts.length === 0 ? (
                        <span className="text-xs text-base-content/45">{tr("(none)")}</span>
                      ) : (
                        shortcuts.map((sc) => (
                          <span
                            key={sc}
                            className="inline-flex items-center gap-1.5 rounded-md border border-base-300 bg-base-100 px-1.5 py-1 font-mono text-[10px] text-base-content/60"
                          >
                            {formatKeyCombo(sc)}
                            <button
                              onClick={() => onUnbind(sc)}
                              aria-label={tr("Unbind {combo} from {command}", { combo: formatKeyCombo(sc), command: c.title })}
                              className="cursor-pointer border-0 bg-transparent p-0 text-sm leading-none text-error"
                            >
                              {tr("x")}
                            </button>
                          </span>
                        ))
                      )}
                    </div>
                  </td>
                  <td>
                    <button
                      onClick={() => setCaptureForCommandId(c.id)}
                      aria-label={tr("Add shortcut for {command}", { command: c.title })}
                      className="btn btn-outline btn-sm"
                    >
                      {captureForCommandId === c.id ? tr("Listening...") : tr("Add")}
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}
