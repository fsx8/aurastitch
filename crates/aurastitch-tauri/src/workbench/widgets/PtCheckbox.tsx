import React from "react";
import { cn } from "../../lib/ui";

/** Checkbox row. */
export function PtCheckbox(props: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  title?: string;
  id?: string;
  className?: string;
}) {
  const autoId = React.useId();
  const inputId = props.id ?? autoId;
  return (
    <label className={cn("pt-checkbox-row", props.className)} title={props.title}>
      <input
        id={inputId}
        type="checkbox"
        checked={props.checked}
        disabled={props.disabled}
        onChange={(event) => props.onChange(event.target.checked)}
      />
      <span>{props.label}</span>
    </label>
  );
}
