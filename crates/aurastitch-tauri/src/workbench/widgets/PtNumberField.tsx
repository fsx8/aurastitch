import React from "react";
import { cn } from "../../lib/ui";

/**
 * numeric field with full-precision editing:
 *
 * - While editing, the draft text is shown verbatim — no rounding, no
 *   reformatting, no clamping. What the user typed is what the field shows.
 * - Enter or blur commits: the draft is parsed with `Number()` and handed to
 *   `onCommit` at full precision; an unparseable draft reverts.
 * - Escape reverts to the last committed value without committing.
 * - ArrowUp/ArrowDown step from the parsed draft (or the committed value) by
 *   `step` and commit immediately.
 * - The not-focused display formats through `Intl.NumberFormat` (user locale).
 */

const DISPLAY_FORMAT = new Intl.NumberFormat(undefined, { maximumFractionDigits: 6 });

export function formatPtNumber(value: number): string {
  if (!Number.isFinite(value)) return "";
  return DISPLAY_FORMAT.format(value);
}

export function PtNumberField(props: {
  label?: string;
  value: number;
  onCommit: (value: number) => void;
  step?: number;
  min?: number;
  max?: number;
  disabled?: boolean;
  title?: string;
  id?: string;
  className?: string;
  /** Accessible name for the input when no visible `label` is rendered
   * (row labels live outside the field). */
  ariaLabel?: string;
}) {
  const step = props.step ?? 1;
  const autoId = React.useId();
  const inputId = props.id ?? (props.label ? autoId : undefined);
  const [draft, setDraft] = React.useState<string | null>(null);
  const inputRef = React.useRef<HTMLInputElement | null>(null);
  const edited = React.useRef(false);
  const focused = React.useRef(false);

  React.useEffect(() => {
    if (!edited.current) setDraft(focused.current ? String(props.value) : null);
  }, [props.value]);

  const clamp = (value: number): number => {
    let next = value;
    if (props.min !== undefined) next = Math.max(props.min, next);
    if (props.max !== undefined) next = Math.min(props.max, next);
    return next;
  };

  const commitDraft = (): void => {
    if (draft === null) return;
    const parsed = Number(draft.trim());
    if (edited.current && draft.trim().length > 0 && Number.isFinite(parsed)) {
      const next = clamp(parsed);
      if (next !== props.value) props.onCommit(next);
    }
    edited.current = false;
    setDraft(null);
  };

  const revert = (): void => {
    edited.current = false;
    setDraft(null);
  };

  const stepBy = (direction: 1 | -1): void => {
    const base = draft !== null ? Number(draft.trim()) : props.value;
    const from = Number.isFinite(base) ? base : props.value;
    const next = clamp(from + direction * step);
    if (next !== props.value) props.onCommit(next);
    edited.current = false;
    setDraft(String(next));
  };

  return (
    <div className="flex flex-col">
      {props.label ? (
        <label className="pt-field-label" htmlFor={inputId}>
          {props.label}
        </label>
      ) : null}
      <input
        id={inputId}
        ref={inputRef}
        type="text"
        inputMode="decimal"
        className={cn("pt-input", props.className)}
        value={draft ?? formatPtNumber(props.value)}
        disabled={props.disabled}
        title={props.title}
        aria-label={props.ariaLabel}
        onFocus={() => {
          focused.current = true;
          edited.current = false;
          setDraft(String(props.value));
        }}
        onChange={(event) => {
          edited.current = true;
          setDraft(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            commitDraft();
            return;
          }
          if (event.key === "Escape") {
            event.preventDefault();
            revert();
            return;
          }
          if (event.key === "ArrowUp") {
            event.preventDefault();
            stepBy(1);
            return;
          }
          if (event.key === "ArrowDown") {
            event.preventDefault();
            stepBy(-1);
          }
        }}
        onBlur={() => {
          focused.current = false;
          commitDraft();
        }}
      />
    </div>
  );
}
