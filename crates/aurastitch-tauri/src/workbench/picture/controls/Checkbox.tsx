import React from "react";

/** A check mark with its label; `null` stands for "some of them". */
export function Checkbox(props: {
  checked: boolean | null;
  label: string;
  /** Only for screen readers, where the text stands beside it already. */
  hideLabel?: boolean;
  title?: string;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  const ref = React.useRef<HTMLInputElement | null>(null);
  const { checked } = props;
  React.useEffect(() => {
    if (ref.current) ref.current.indeterminate = checked === null;
  }, [checked]);
  return (
    <label className="pw-check" title={props.title}>
      <input
        ref={ref}
        type="checkbox"
        aria-label={props.hideLabel ? props.label : undefined}
        checked={checked ?? false}
        disabled={props.disabled}
        onChange={(event) => props.onChange(event.currentTarget.checked)}
      />
      {props.hideLabel ? null : <span>{props.label}</span>}
    </label>
  );
}
