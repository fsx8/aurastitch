import React, { useEffect, useMemo, useRef, useState } from "react";
import type { Command } from "../commands/types";
import { useTr } from "../i18n";
import type { DefaultShortcutConflict } from "../shortcuts/keymap";
import { eventToKeyCombo, formatKeyCombo, type KeyCombo } from "../shortcuts/keys";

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
          [
            c.title,
            c.category,
            c.id,
            ...(c.keywords ?? []),
            ...shortcuts.map((s) => formatKeyCombo(s)),
          ].join(" "),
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
      className="bg-neutral/60 fixed inset-0 z-[10000] flex items-start justify-center px-3 pt-[8vh] pb-3 backdrop-blur-sm"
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
      <div className="border-base-300 bg-base-100 w-full max-w-[980px] overflow-hidden rounded-[1rem] border shadow-2xl">
        <div className="border-base-300 flex flex-wrap items-center gap-3 border-b p-3">
          <div className="text-sm font-semibold">{tr("Keyboard Shortcuts")}</div>
          <div className="flex-1" />
          <button
            onClick={onResetAll}
            className="btn btn-ghost btn-sm"
            aria-label={tr("Reset all shortcuts")}
          >
            {tr("Reset")}
          </button>
          <button
            onClick={onClose}
            className="btn btn-ghost btn-sm"
            aria-label={tr("Close shortcuts dialog")}
          >
            {tr("Close")}
          </button>
        </div>

        {defaultConflicts.length > 0 && (
          <div className="border-base-300 bg-warning/10 border-b p-3">
            <div className="text-sm font-semibold">{tr("Shortcut conflicts detected")}</div>
            <div className="text-base-content/60 mt-1 text-xs">
              {tr("The following default shortcuts have conflicts. The first command listed wins:")}
            </div>
            <ul className="text-warning-content mt-2 list-disc pl-5 text-xs">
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

        <div className="border-base-300 border-b p-3">
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tr("Search commands or shortcuts...")}
            aria-label={tr("Shortcuts search")}
            className="input input-bordered w-full"
          />
          {captureForCommandId && (
            <div className="text-base-content/60 mt-2 text-sm">
              {tr("Press a key combination to bind... (Esc to cancel)")}
            </div>
          )}
        </div>

        <div className="max-h-[60vh] overflow-auto">
          <table className="table-zebra table">
            <thead>
              <tr className="text-base-content/60 text-xs">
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
                    <div className="text-base-content/60 text-xs">{c.category}</div>
                  </td>
                  <td>
                    <div className="flex flex-wrap gap-1.5">
                      {shortcuts.length === 0 ? (
                        <span className="text-base-content/45 text-xs">{tr("(none)")}</span>
                      ) : (
                        shortcuts.map((sc) => (
                          <span
                            key={sc}
                            className="border-base-300 bg-base-100 text-base-content/60 inline-flex items-center gap-1.5 rounded-md border px-1.5 py-1 font-mono text-[10px]"
                          >
                            {formatKeyCombo(sc)}
                            <button
                              onClick={() => onUnbind(sc)}
                              aria-label={tr("Unbind {combo} from {command}", {
                                combo: formatKeyCombo(sc),
                                command: c.title,
                              })}
                              className="text-error cursor-pointer border-0 bg-transparent p-0 text-sm leading-none"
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
