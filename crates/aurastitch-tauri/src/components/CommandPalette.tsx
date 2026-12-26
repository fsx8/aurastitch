import React, { useEffect, useMemo, useRef, useState } from "react";
import type { Command } from "../commands/types";
import { formatKeyCombo, type KeyCombo } from "../shortcuts/keys";
import { useTr } from "../i18n";

function normalizeForSearch(s: string): string {
  return s.toLowerCase().replace(/\s+/g, " ").trim();
}

function commandSearchText(cmd: Command, shortcuts: KeyCombo[]): string {
  const parts: string[] = [];
  parts.push(cmd.title);
  parts.push(cmd.category);
  parts.push(cmd.id);
  if (cmd.keywords?.length) parts.push(cmd.keywords.join(" "));
  for (const sc of shortcuts) {
    parts.push(sc);
    parts.push(formatKeyCombo(sc));
  }
  return normalizeForSearch(parts.join(" "));
}

export function CommandPalette(props: {
  open: boolean;
  commands: Command[];
  enabledById: Record<string, boolean>;
  shortcutsByCommandId: Record<string, KeyCombo[]>;
  onRun: (commandId: string) => void;
  onClose: () => void;
}) {
  const tr = useTr();
  const [query, setQuery] = useState("");
  const [selectedIdx, setSelectedIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const lastActiveRef = useRef<HTMLElement | null>(null);

  const items = useMemo(() => {
    const q = normalizeForSearch(query);
    const tokens = q ? q.split(" ") : [];

    const filtered = props.commands
      .map((cmd) => {
        const shortcuts = props.shortcutsByCommandId[cmd.id] ?? [];
        return { cmd, shortcuts, search: commandSearchText(cmd, shortcuts) };
      })
      .filter(({ search }) => tokens.every((t) => search.includes(t)));

    // Prefer enabled commands first.
    filtered.sort((a, b) => {
      const ae = props.enabledById[a.cmd.id] ? 0 : 1;
      const be = props.enabledById[b.cmd.id] ? 0 : 1;
      if (ae !== be) return ae - be;
      return `${a.cmd.category}:${a.cmd.title}`.localeCompare(`${b.cmd.category}:${b.cmd.title}`);
    });

    return filtered;
  }, [props.commands, props.enabledById, props.shortcutsByCommandId, query]);

  useEffect(() => {
    if (!props.open) return;
    lastActiveRef.current = document.activeElement as HTMLElement | null;
    setQuery("");
    setSelectedIdx(0);
    // Next tick so the element exists.
    queueMicrotask(() => inputRef.current?.focus());
  }, [props.open]);

  useEffect(() => {
    if (props.open) return;
    try {
      lastActiveRef.current?.focus();
    } catch {
      // ignore
    }
  }, [props.open]);

  useEffect(() => {
    if (!props.open) return;
    setSelectedIdx((i) => Math.max(0, Math.min(items.length - 1, i)));
  }, [items.length, props.open]);

  if (!props.open) return null;

  const selected = items[selectedIdx]?.cmd ?? null;
  const selectedEnabled = selected ? !!props.enabledById[selected.id] : false;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={tr("Command palette")}
      className="fixed inset-0 z-[9999] flex items-start justify-center bg-neutral/60 px-3 pb-3 pt-[10vh] backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) props.onClose();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          props.onClose();
          return;
        }
        if (e.key === "ArrowDown") {
          e.preventDefault();
          if (items.length === 0) return;
          setSelectedIdx((i) => Math.min(items.length - 1, i + 1));
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          if (items.length === 0) return;
          setSelectedIdx((i) => Math.max(0, i - 1));
          return;
        }
        if (e.key === "Enter") {
          if (!selected || !selectedEnabled) return;
          e.preventDefault();
          props.onRun(selected.id);
          props.onClose();
        }
      }}
    >
      <div
        className="w-full max-w-[860px] overflow-hidden rounded-[1rem] border border-base-300 bg-base-100 shadow-2xl"
      >
        <div className="border-b border-base-300 p-3">
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tr("Type a command or shortcut...")}
            aria-label={tr("Command search")}
            className="input input-bordered w-full"
          />
        </div>

        <div className="max-h-[52vh] overflow-auto">
          {items.length === 0 ? (
            <div className="p-4 text-sm text-base-content/60">{tr("(no matches)")}</div>
          ) : (
            <div role="listbox" aria-label={tr("Commands")}>
              {items.map(({ cmd, shortcuts }, idx) => {
                const enabled = !!props.enabledById[cmd.id];
                const isSelected = idx === selectedIdx;
                return (
                  <div
                    key={cmd.id}
                    role="option"
                    aria-selected={isSelected}
                    onMouseMove={() => setSelectedIdx(idx)}
                    onMouseDown={(e) => {
                      // Prevent outer onMouseDown from closing.
                      e.preventDefault();
                    }}
                    onClick={() => {
                      if (!enabled) return;
                      props.onRun(cmd.id);
                      props.onClose();
                    }}
                    className={`flex items-center gap-3 border-l-4 px-3 py-2.5 ${enabled ? "cursor-pointer" : "cursor-not-allowed opacity-50"} ${isSelected ? "border-primary bg-primary/10" : "border-transparent"}`}
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-sm font-semibold">{cmd.title}</div>
                    </div>
                    <div className="shrink-0 text-xs text-base-content/50">{cmd.category}</div>
                    <div className="flex flex-wrap justify-end gap-1.5">
                      {shortcuts.slice(0, 3).map((sc) => (
                        <span
                          key={sc}
                          className="rounded-md border border-base-300 bg-base-100 px-1.5 py-1 font-mono text-[10px] text-base-content/60"
                        >
                          {formatKeyCombo(sc)}
                        </span>
                      ))}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
