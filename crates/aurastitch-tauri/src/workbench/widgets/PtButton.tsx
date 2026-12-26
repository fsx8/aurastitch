import React from "react";
import { cn } from "../../lib/ui";

/** Push button (13px density, 22px control height). */
export function PtButton(props: {
  children: React.ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  variant?: "default" | "primary";
  /** Short functional label; explanatory copy belongs in `title`. */
  title?: string;
  ariaLabel?: string;
  type?: "button" | "submit";
  className?: string;
}) {
  return (
    <button
      type={props.type ?? "button"}
      className={cn("pt-btn", props.variant === "primary" && "pt-btn-primary", props.className)}
      onClick={props.onClick}
      disabled={props.disabled}
      title={props.title}
      aria-label={props.ariaLabel}
    >
      {props.children}
    </button>
  );
}
