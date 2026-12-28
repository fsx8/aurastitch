/** The small parts that the settings of all groups are made of. */

import React from "react";
import { useTr } from "../../../i18n";

/** One of several values. Long names stand above the list. */
export function Choice<T extends string>(props: {
  label: string;
  value: T;
  options: Array<[value: T, label: string]>;
  onChange: (value: T) => void;
  title?: string;
  disabled?: boolean;
  stacked?: boolean;
}) {
  return (
    <label className={props.stacked ? "pw-stacked" : "pw-field"} title={props.title}>
      <span>{props.label}</span>
      <select
        className="pw-select"
        value={props.value}
        disabled={props.disabled}
        onChange={(event) => props.onChange(event.currentTarget.value as T)}
      >
        {props.options.map(([value, label]) => (
          <option key={value} value={value}>
            {label}
          </option>
        ))}
      </select>
    </label>
  );
}

export function Tick(props: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  title?: string;
  disabled?: boolean;
}) {
  return (
    <label className="pw-tickbox" title={props.title}>
      <input
        type="checkbox"
        checked={props.checked}
        disabled={props.disabled}
        onChange={(event) => props.onChange(event.currentTarget.checked)}
      />
      <span>{props.label}</span>
    </label>
  );
}

/** What few people need. It starts open when something in it was changed. */
export function More(props: { label?: string; open?: boolean; children: React.ReactNode }) {
  const tr = useTr();
  const [start] = React.useState(props.open ?? false);
  const ref = React.useRef<HTMLDetailsElement | null>(null);
  React.useEffect(() => {
    if (start && ref.current) ref.current.open = true;
  }, [start]);
  return (
    <details ref={ref} className="pw-more">
      <summary>{props.label ?? tr("More")}</summary>
      {props.children}
    </details>
  );
}

/** A choice of photos by their numbers. */
export function PhotoTicks(props: {
  label: string;
  photos: ReadonlyArray<{ id: number }>;
  chosen: ReadonlySet<number>;
  disabled?: (id: number) => boolean;
  onChange: (chosen: number[]) => void;
}) {
  const tr = useTr();
  const toggle = (id: number) => {
    const next = new Set(props.chosen);
    if (!next.delete(id)) next.add(id);
    props.onChange([...next].sort((a, b) => a - b));
  };
  return (
    <fieldset className="pw-numbers">
      <legend>{props.label}</legend>
      <div>
        {props.photos.map(({ id }, index) => (
          <label key={id}>
            <input
              type="checkbox"
              checked={props.chosen.has(id)}
              disabled={props.disabled?.(id)}
              aria-label={tr("Photo {number}", { number: index + 1 })}
              onChange={() => toggle(id)}
            />
            <span aria-hidden="true">{index + 1}</span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}

/** A value that is worked out, not chosen. */
export function Fact(props: { label: string; value: string; title?: string }) {
  return (
    <div className="pw-fact" title={props.title}>
      <span>{props.label}</span>
      <span>{props.value}</span>
    </div>
  );
}
