import React from "react";
import { cn } from "../../lib/ui";

/** dropdown backed by a native select (keyboard operable). */
export function PtDropdown(props: {
  label?: string;
  value: string;
  options: Array<{ value: string; label: string }>;
  onChange: (value: string) => void;
  disabled?: boolean;
  title?: string;
  id?: string;
  className?: string;
  /** Accessible name when the visual label sits outside the dropdown. */
  ariaLabel?: string;
}) {
  const autoId = React.useId();
  const inputId = props.id ?? (props.label ? autoId : undefined);
  return (
    <div className="flex flex-col">
      {props.label ? (
        <label className="pt-field-label" htmlFor={inputId}>
          {props.label}
        </label>
      ) : null}
      <select
        id={inputId}
        className={cn("pt-input", props.className)}
        value={props.value}
        disabled={props.disabled}
        title={props.title}
        aria-label={props.ariaLabel}
        onChange={(event) => props.onChange(event.target.value)}
      >
        {props.options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </select>
    </div>
  );
}
