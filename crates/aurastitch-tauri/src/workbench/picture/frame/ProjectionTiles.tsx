import React from "react";
import { useTr } from "../../../i18n";
import type { ProjectionId } from "../../renderer/math/projections";
import type { PeEngine } from "../../renderer/PeEngine";
import { moveChoice } from "../controls/Segmented";
import { drawMiniatures } from "../stage/miniatures";
import type { StageIdle } from "../stage/StageIdle";
import { MAIN_PROJECTIONS, OTHER_PROJECTIONS } from "./projections";

const TILE_WIDTH = 252;
const TILE_HEIGHT = 112;

/** The usual projections as small pictures of this panorama, the others in a
 * list. */
export function ProjectionTiles(props: {
  projection: ProjectionId;
  idle: StageIdle;
  disabled: boolean;
  onChange: (projection: ProjectionId) => void;
}) {
  const tr = useTr();
  const { projection, idle, onChange } = props;
  const listRef = React.useRef<HTMLDivElement | null>(null);
  const chosen = MAIN_PROJECTIONS.findIndex((entry) => entry.id === projection);

  React.useEffect(
    () =>
      idle.subscribe((engine: PeEngine) => {
        // Without WebGL there are only the names.
        listRef.current?.toggleAttribute("data-plain", !engine.renderer);
        const targets = [...(listRef.current?.querySelectorAll("canvas") ?? [])];
        drawMiniatures(
          engine,
          targets.map((target, index) => ({ target, projection: MAIN_PROJECTIONS[index].id })),
        );
      }),
    [idle],
  );

  return (
    <>
      <div
        ref={listRef}
        role="radiogroup"
        tabIndex={-1}
        aria-label={tr("Projection")}
        className="pw-tiles"
        onKeyDown={(event) => {
          const next = moveChoice(event, MAIN_PROJECTIONS.length, chosen);
          if (next === null) return;
          onChange(MAIN_PROJECTIONS[next].id);
          listRef.current?.querySelectorAll<HTMLElement>("[role=radio]")[next]?.focus();
        }}
      >
        {MAIN_PROJECTIONS.map((entry, index) => (
          <button
            key={entry.id}
            type="button"
            role="radio"
            aria-checked={entry.id === projection}
            tabIndex={index === Math.max(0, chosen) ? 0 : -1}
            disabled={props.disabled}
            onClick={() => onChange(entry.id)}
          >
            <canvas width={TILE_WIDTH} height={TILE_HEIGHT} aria-hidden="true" />
            <span>{tr(entry.label)}</span>
          </button>
        ))}
      </div>
      <select
        className="pw-select"
        aria-label={tr("Other projections")}
        value={chosen < 0 ? projection : ""}
        data-on={chosen < 0 ? "" : undefined}
        disabled={props.disabled}
        onChange={(event) => onChange(event.currentTarget.value as ProjectionId)}
      >
        <option value="" disabled>
          {tr("Other projections")}
        </option>
        {OTHER_PROJECTIONS.map((entry) => (
          <option key={entry.id} value={entry.id}>
            {tr(entry.label)}
          </option>
        ))}
      </select>
    </>
  );
}
