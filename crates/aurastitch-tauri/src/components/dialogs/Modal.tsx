import React, { useEffect, useMemo, useRef } from "react";
import { cn } from "../../lib/ui";

function firstFocusable(container: HTMLElement | null): HTMLElement | null {
  if (!container) return null;
  const sel = [
    "button:not([disabled])",
    "[href]",
    "input:not([disabled])",
    "select:not([disabled])",
    "textarea:not([disabled])",
    "[tabindex]:not([tabindex='-1'])",
  ].join(",");
  return (container.querySelector(sel) as HTMLElement | null) ?? null;
}

export function Modal(props: {
  open: boolean;
  title: string;
  description?: string | null;
  width?: number | string;
  children: React.ReactNode;
  footer?: React.ReactNode;
  onClose: () => void;
  initialFocus?: "auto" | "panel";
  initialFocusRef?: React.RefObject<HTMLElement | null>;
  ariaLabel?: string;
}) {
  const lastActiveRef = useRef<HTMLElement | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const width = useMemo(() => props.width ?? "min(720px, 100%)", [props.width]);
  const widthClass = useMemo(() => {
    if (typeof width === "number") return "w-full max-w-[720px]";
    switch (width) {
      case "min(820px, 100%)":
        return "w-full max-w-[820px]";
      case "min(920px, 100%)":
        return "w-full max-w-[920px]";
      case "min(980px, 100%)":
        return "w-full max-w-[980px]";
      case "min(720px, 100%)":
      default:
        return "w-full max-w-[720px]";
    }
  }, [width]);

  useEffect(() => {
    if (!props.open) return;
    lastActiveRef.current = document.activeElement as HTMLElement | null;
    queueMicrotask(() => {
      if (!props.open) return;
      const explicit = props.initialFocusRef?.current ?? null;
      if (explicit) {
        explicit.focus();
        return;
      }
      const panel = panelRef.current;
      if (!panel) return;
      if (props.initialFocus === "panel") {
        panel.focus();
        return;
      }
      const el = firstFocusable(contentRef.current) ?? firstFocusable(panel);
      (el ?? panel).focus();
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
    return () => {
      try {
        lastActiveRef.current?.focus();
      } catch {
        // ignore
      }
    };
  }, []);

  if (!props.open) return null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={props.ariaLabel ?? props.title}
      className="bg-neutral/60 fixed inset-0 z-[10000] flex items-start justify-center px-3 pt-[10vh] pb-3 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) props.onClose();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          props.onClose();
        }
      }}
    >
      <div
        ref={panelRef}
        tabIndex={-1}
        className={cn(
          "overflow-hidden rounded-xl border border-base-300/50 bg-base-200 shadow-2xl outline-none",
          widthClass,
        )}
      >
        <div className="border-base-300/40 flex flex-wrap items-center gap-3 border-b px-4 py-3">
          <div className="text-sm font-semibold">{props.title}</div>
          <div className="flex-1" />
          <button
            onClick={props.onClose}
            className="btn btn-ghost btn-sm"
            aria-label="Close dialog"
          >
            Close
          </button>
        </div>
        {props.description ? (
          <div className="text-base-content/70 px-4 pt-3 text-sm">{props.description}</div>
        ) : null}
        <div ref={contentRef}>
          <div className="p-4">{props.children}</div>
          {props.footer ? (
            <div className={cn("flex flex-wrap justify-end gap-2 border-t border-base-300/40 p-4")}>
              {props.footer}
            </div>
          ) : null}
        </div>
      </div>
    </div>
  );
}
