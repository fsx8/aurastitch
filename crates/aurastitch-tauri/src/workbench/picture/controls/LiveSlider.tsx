import React from "react";
import { useI18n } from "../../../i18n";

const KEY_COMMIT_MS = 400;

/**
 * A slider with its number, for values that change the picture at once. While
 * it moves, `onLive` runs for every step and nothing renders in React; the
 * value is stored with `onCommit` when the pointer lets go, or shortly after
 * the last key. `follow` reports values that change elsewhere, such as a drag
 * on the picture.
 */
export function LiveSlider(props: {
  label: string;
  unit: string;
  value: number;
  min: number;
  max: number;
  /** Limits of the number field, where they are wider than the slider. */
  numberMin?: number;
  numberMax?: number;
  step: number;
  /** Shown value for one unit of the slider, such as 100 for percent. */
  scale?: number;
  disabled?: boolean;
  onLive: (value: number) => void;
  onCommit: (value: number) => void;
  onHold?: (held: boolean) => void;
  follow?: (show: (value: number) => void) => () => void;
}) {
  const { locale } = useI18n();
  const id = React.useId();
  const rangeRef = React.useRef<HTMLInputElement | null>(null);
  const numberRef = React.useRef<HTMLInputElement | null>(null);
  const { value, step, unit, follow } = props;
  const scale = props.scale ?? 1;
  const digits = Math.max(0, Math.round(-Math.log10(step * scale)));
  const latest = React.useRef(props);
  React.useEffect(() => {
    latest.current = props;
  });

  const write = React.useCallback(
    (next: number): string => {
      const rounded = Number((next * scale).toFixed(digits)) || 0;
      const language = locale === "pseudo" ? "en" : locale;
      const text = rounded.toLocaleString(language, {
        minimumFractionDigits: digits,
        maximumFractionDigits: digits,
      });
      return `${text.replace("-", "\u2212")}${unit}`;
    },
    [digits, locale, scale, unit],
  );
  const show = React.useCallback(
    (next: number) => {
      const range = rangeRef.current;
      const number = numberRef.current;
      if (range) {
        range.value = String(next);
        range.setAttribute("aria-valuetext", write(next));
      }
      if (number && document.activeElement !== number) number.value = write(next);
    },
    [write],
  );

  React.useEffect(() => show(value), [show, value]);
  React.useEffect(() => follow?.(show), [follow, show]);

  React.useEffect(() => {
    const range = rangeRef.current;
    if (!range) return;
    let timer: number | null = null;
    let byKey = false;
    let moved = false;
    const store = () => {
      if (timer !== null) window.clearTimeout(timer);
      timer = null;
      if (!moved) return;
      moved = false;
      latest.current.onHold?.(false);
      latest.current.onCommit(Number(range.value));
    };
    const live = () => {
      if (!moved) latest.current.onHold?.(true);
      moved = true;
      const next = Number(range.value);
      const number = numberRef.current;
      if (number) number.value = write(next);
      range.setAttribute("aria-valuetext", write(next));
      latest.current.onLive(next);
    };
    const changed = () => {
      if (!byKey) {
        store();
        return;
      }
      if (timer !== null) window.clearTimeout(timer);
      timer = window.setTimeout(store, KEY_COMMIT_MS);
    };
    const key = () => (byKey = true);
    const pointer = () => (byKey = false);
    range.addEventListener("keydown", key);
    range.addEventListener("pointerdown", pointer);
    range.addEventListener("input", live);
    range.addEventListener("change", changed);
    range.addEventListener("blur", store);
    return () => {
      store();
      range.removeEventListener("keydown", key);
      range.removeEventListener("pointerdown", pointer);
      range.removeEventListener("input", live);
      range.removeEventListener("change", changed);
      range.removeEventListener("blur", store);
    };
  }, [write]);

  const takeNumber = (field: HTMLInputElement) => {
    const typed = readNumber(field.value);
    const low = props.numberMin ?? props.min;
    const high = props.numberMax ?? props.max;
    const next = typed === null ? null : Math.min(high, Math.max(low, typed / scale));
    if (next === null || Math.abs(next - value) < step / 2) field.value = write(value);
    else {
      field.value = write(next);
      props.onLive(next);
      props.onCommit(next);
    }
  };

  return (
    <div className="pw-slider">
      <label htmlFor={id}>{props.label}</label>
      <input
        ref={numberRef}
        type="text"
        inputMode="decimal"
        className="pw-number"
        aria-label={props.label}
        defaultValue={write(value)}
        disabled={props.disabled}
        onFocus={(event) => event.currentTarget.select()}
        onBlur={(event) => takeNumber(event.currentTarget)}
        onKeyDown={(event) => {
          if (event.key === "Enter") event.currentTarget.blur();
          if (event.key === "Escape") {
            event.stopPropagation();
            event.currentTarget.value = write(value);
            event.currentTarget.blur();
          }
        }}
      />
      <input
        ref={rangeRef}
        id={id}
        type="range"
        min={props.min}
        max={props.max}
        step={step}
        defaultValue={value}
        disabled={props.disabled}
      />
    </div>
  );
}

/** A number as people type it: comma or point, any minus sign, a unit. */
export function readNumber(text: string): number | null {
  const plain = text.replace(/[\u2212\u2013]/g, "-").replace(",", ".");
  const match = /-?\d*\.?\d+/.exec(plain);
  const value = match ? Number(match[0]) : Number.NaN;
  return Number.isFinite(value) ? value : null;
}
