import React from "react";

export type Choice<T extends string> = {
  value: T;
  label: string;
  title?: string;
  icon?: React.ReactNode;
};

/** A few choices of which one holds. One stop in the tab order; the arrow keys
 * go through the choices. */
export function Segmented<T extends string>(props: {
  label: string;
  choices: Array<Choice<T>>;
  value: T | null;
  onChange: (value: T) => void;
  disabled?: boolean;
  className?: string;
}) {
  const { choices, value, onChange } = props;
  const chosen = choices.findIndex((choice) => choice.value === value);
  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const next = moveChoice(event, choices.length, chosen);
    if (next === null) return;
    onChange(choices[next].value);
    event.currentTarget.querySelectorAll<HTMLElement>("[role=radio]")[next]?.focus();
  };
  return (
    <div
      role="radiogroup"
      tabIndex={-1}
      aria-label={props.label}
      className={`pw-seg ${props.className ?? ""}`}
      onKeyDown={onKeyDown}
    >
      {choices.map((choice, index) => (
        <button
          key={choice.value}
          type="button"
          role="radio"
          aria-checked={index === chosen}
          tabIndex={index === Math.max(0, chosen) ? 0 : -1}
          title={choice.title}
          disabled={props.disabled}
          onClick={() => onChange(choice.value)}
        >
          {choice.icon}
          <span>{choice.label}</span>
        </button>
      ))}
    </div>
  );
}

/** Arrow keys, Home and End in a radio group; null for any other key. */
export function moveChoice(
  event: React.KeyboardEvent,
  count: number,
  current: number,
): number | null {
  if (event.altKey || event.ctrlKey || event.metaKey || count === 0) return null;
  const from = Math.max(0, current);
  let next: number;
  if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (from + 1) % count;
  else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (from + count - 1) % count;
  else if (event.key === "Home") next = 0;
  else if (event.key === "End") next = count - 1;
  else return null;
  event.preventDefault();
  event.stopPropagation();
  return next;
}
