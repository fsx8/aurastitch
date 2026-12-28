import type { AccentPref } from "../../app/types/preferences";
import { useTr } from "../../i18n";
import { moveChoice } from "../picture/controls/Segmented";

/** The accent color as three swatches: one stop in the tab order, the arrow
 * keys go through them. */
export function AccentChoice(props: { value: AccentPref; onChange: (accent: AccentPref) => void }) {
  const tr = useTr();
  const choices: Array<{ value: AccentPref; label: string }> = [
    { value: "blue", label: tr("Blue") },
    { value: "pink", label: tr("Pink") },
    { value: "orange", label: tr("Orange") },
  ];
  const chosen = choices.findIndex((choice) => choice.value === props.value);
  return (
    <div
      role="radiogroup"
      tabIndex={-1}
      aria-label={tr("Accent color")}
      className="pt-accents"
      onKeyDown={(event) => {
        const next = moveChoice(event, choices.length, chosen);
        if (next === null) return;
        props.onChange(choices[next].value);
        event.currentTarget.querySelectorAll<HTMLElement>("[role=radio]")[next]?.focus();
      }}
    >
      {choices.map((choice, index) => (
        <button
          key={choice.value}
          type="button"
          role="radio"
          aria-checked={index === chosen}
          tabIndex={index === chosen ? 0 : -1}
          className="pt-accent"
          onClick={() => props.onChange(choice.value)}
        >
          <span className="pt-accent-swatch" data-swatch={choice.value} aria-hidden="true" />
          {choice.label}
        </button>
      ))}
    </div>
  );
}
