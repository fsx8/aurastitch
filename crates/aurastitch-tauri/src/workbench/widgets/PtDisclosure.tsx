import React from "react";

/**
 * Accessible disclosure (the "AuraStitch extras" sections — ux-review a11y
 * finding): the previous `<details><summary>` markup rendered an
 * AXDisclosureTriangle with no AX actions in the macOS webview, so assistive
 * tech could not toggle the section. This renders a real `<button>` with
 * `aria-expanded` (Enter/Space operable, visible `:focus-visible` ring,
 * styling in `.pt-disclosure-toggle`) while keeping the extras visual
 * design: caret + title + optional hint header over the caller's wrapper and
 * body classes. Like `<details>`, the body unmounts while closed.
 */
export function PtDisclosure(props: {
  label: string;
  hint?: string;
  open: boolean;
  onToggle: (open: boolean) => void;
  /** Wrapper class, e.g. `pt-lens-extras` (border/padding frame). */
  className?: string;
  /** Body class, e.g. `pt-lens-extras-body`. */
  bodyClassName?: string;
  children: React.ReactNode;
}) {
  const { label, hint, open, onToggle, className, bodyClassName, children } = props;
  return (
    <div className={className} data-open={open ? "true" : "false"}>
      <button
        type="button"
        className="pt-disclosure-toggle"
        aria-expanded={open}
        onClick={() => onToggle(!open)}
      >
        <span className="pt-disclosure-caret" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
        <span className="pt-extras-title">{label}</span>
        {hint ? <span className="pt-extras-hint">{hint}</span> : null}
      </button>
      {open ? <div className={bodyClassName}>{children}</div> : null}
    </div>
  );
}
