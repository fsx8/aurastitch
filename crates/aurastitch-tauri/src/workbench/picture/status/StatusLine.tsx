import { useI18n, useTr } from "../../../i18n";
import { CheckIcon, WarnIcon } from "../icons";
import type { AlignmentStatus } from "./alignmentStatus";

/** What is known about the positions of the photos, at the end of the strip. */
export function StatusLine(props: {
  status: AlignmentStatus;
  busy: boolean;
  failure: string | null;
  onAlign: () => void;
  /** More about it: the points, or the card that helps. */
  onOpen: () => void;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { status, busy } = props;
  const left = status.photos - status.included;
  let good = false;
  let title = "";
  let detail = "";
  let action: string | null = null;

  if (busy) {
    // The card on the stage says what happens; here it would be said twice.
  } else if (status.included < 2) {
    title = status.included === 1 ? tr("One photo") : tr("No photo in use");
    detail = tr("A panorama needs at least two");
  } else if (props.failure !== null && !status.current) {
    title = tr("The photos could not be lined up");
    detail = tr("See why and what to do");
    action = tr("Try again");
  } else if (status.stale) {
    title = tr("Positions are out of date");
    detail = tr("Photos or points changed since then");
    action = tr("Align again");
  } else if (!status.current) {
    title = tr("Not lined up yet");
    detail = tr("{count} photos", { count: status.included });
    action = tr("Line up");
  } else {
    const error =
      status.errorPx === null
        ? ""
        : tr("{error} px average error", {
            error: status.errorPx.toLocaleString(locale === "pseudo" ? "en" : locale, {
              minimumFractionDigits: 1,
              maximumFractionDigits: 1,
            }),
          });
    if (status.unplaced.length > 0) {
      title = tr("{count} of {total} photos connected", {
        count: status.placed,
        total: status.placed + status.unplaced.length,
      });
      detail =
        status.unplaced.length === 1
          ? tr("Photo {number} needs a hand", { number: status.unplaced[0].number })
          : tr("{count} photos need a hand", { count: status.unplaced.length });
    } else {
      good = true;
      title =
        left > 0
          ? tr("{count} photos connected, {left} left out", { count: status.included, left })
          : tr("All {count} photos connected", { count: status.included });
      detail = error;
    }
  }

  return (
    <div className="pw-status">
      <div role="status" className="pw-status-live">
        {title ? (
          <button type="button" className="pw-status-text" onClick={props.onOpen}>
            <span className="pw-tick" data-warn={good ? undefined : ""}>
              {good ? <CheckIcon /> : <WarnIcon />}
            </span>
            <span>
              {title}
              {detail ? <small>{detail}</small> : null}
            </span>
          </button>
        ) : null}
      </div>
      {action ? (
        <button type="button" className="pw-btn" onClick={props.onAlign}>
          {action}
        </button>
      ) : null}
    </div>
  );
}
