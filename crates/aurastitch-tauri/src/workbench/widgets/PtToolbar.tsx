import React from "react";
import { cn } from "../../lib/ui";
import type { PtIconProps } from "../icons";

/**
 * Main-window toolbar: one compact ~28px row of 20px glyph buttons
 * separated by hairlines. `PtToolbarButton` renders one glyph affordance with
 * a short aria-label plus a `title` tooltip; disabled buttons carry
 * the reason in `title`.
 */
export function PtToolbar(props: { children: React.ReactNode; className?: string }) {
  return <div className={cn("pt-toolbar", props.className)}>{props.children}</div>;
}

export function PtToolbarSeparator() {
  return <div className="pt-toolbar-separator" aria-hidden="true" />;
}

export function PtToolbarSpacer() {
  return <div className="pt-toolbar-spacer" aria-hidden="true" />;
}

export function PtToolbarButton(props: {
  glyph: React.ComponentType<PtIconProps>;
  label: string;
  /** Reason when disabled, or an explanatory tooltip. */
  title?: string;
  onClick?: () => void;
  disabled?: boolean;
  /** Toggle-style active state (white glyph on the accent pill). */
  active?: boolean;
  /** Text suffix after the glyph (e.g. the Jobs count). */
  children?: React.ReactNode;
}) {
  const Glyph = props.glyph;
  return (
    <button
      type="button"
      className={cn(
        "pt-tool-btn",
        props.children != null && "pt-tool-label-btn",
        props.active && "pt-tool-btn-toggle-active",
      )}
      aria-label={props.label}
      aria-pressed={props.active === undefined ? undefined : props.active}
      title={props.title ?? props.label}
      onClick={props.onClick}
      disabled={props.disabled}
    >
      <Glyph size={20} />
      {props.children != null ? <span className="ml-1 text-[11px]">{props.children}</span> : null}
    </button>
  );
}
