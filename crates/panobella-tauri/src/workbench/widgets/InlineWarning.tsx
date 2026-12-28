import React from "react";
import { cn } from "../../lib/ui";

export function InlineWarning(props: {
  message: string;
  tone?: "warning" | "blocked";
  className?: string;
}) {
  return (
    <div
      role="alert"
      className={cn(
        "as-inline-warning",
        props.tone === "blocked" ? "as-inline-warning-blocked" : "as-inline-warning-warning",
        props.className,
      )}
    >
      {props.message}
    </div>
  );
}
