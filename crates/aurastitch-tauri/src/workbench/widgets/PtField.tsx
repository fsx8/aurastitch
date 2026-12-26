import React from "react";
import { cn } from "../../lib/ui";

/** labeled text field (inset field surface, 22px height). */
export function PtField(props: {
  label?: string;
  value: string;
  onChange?: (value: string) => void;
  onCommit?: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  title?: string;
  id?: string;
  type?: "text" | "password";
  multiline?: boolean;
  className?: string;
}) {
  const autoId = React.useId();
  const inputId = props.id ?? (props.label ? autoId : undefined);
  const inputClass = cn("pt-input", props.className);
  return (
    <div className="flex flex-col">
      {props.label ? (
        <label className="pt-field-label" htmlFor={inputId}>
          {props.label}
        </label>
      ) : null}
      {props.multiline ? (
        <textarea
          id={inputId}
          className={inputClass}
          value={props.value}
          placeholder={props.placeholder}
          disabled={props.disabled}
          title={props.title}
          onChange={(event) => props.onChange?.(event.target.value)}
          onBlur={() => props.onCommit?.(props.value)}
        />
      ) : (
        <input
          id={inputId}
          type={props.type ?? "text"}
          className={inputClass}
          value={props.value}
          placeholder={props.placeholder}
          disabled={props.disabled}
          title={props.title}
          onChange={(event) => props.onChange?.(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") props.onCommit?.(props.value);
          }}
          onBlur={() => props.onCommit?.(props.value)}
        />
      )}
    </div>
  );
}
