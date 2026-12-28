import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { usePictureState } from "../pictureState";
import { pairKey } from "./pointList";
import { usePointsState } from "./pointsState";
import { usePointActions } from "./usePointActions";
import { usePoints } from "./usePoints";

/** What the window needs for the Points mode: its points, the commands, and
 * which of the panorama, two photos and the table is on the stage. */
export function usePointsMode(args: {
  projectState: ProjectStateResponse | null;
  /** The Points mode is on screen. */
  active: boolean;
  busy: boolean;
  commits: EditorCommits;
  align: () => Promise<boolean>;
  /** Changes when the menu asks for the table of all points. */
  tableToggle: boolean;
}) {
  const { projectState, active, busy, commits, align, tableToggle } = args;
  const list = usePoints(projectState, active);
  const actions = usePointActions(commits, align);
  const open = usePointsState((state) => state.pair);
  const wantsTable = usePointsState((state) => state.table);
  const images = projectState?.project.images;
  const pair = open && open.every((id) => images?.some((photo) => photo.id === id)) ? open : null;

  const toggleSeen = React.useRef(tableToggle);
  React.useEffect(() => {
    if (toggleSeen.current === tableToggle) return;
    toggleSeen.current = tableToggle;
    const shown = usePointsState.getState().table && usePictureState.getState().mode === "points";
    usePictureState.getState().setMode("points");
    usePointsState.setState({ table: !shown, pair: null, point: null, half: false });
  }, [tableToggle]);

  // Another mode or project begins with the panorama again.
  const path = projectState?.project_path ?? null;
  React.useEffect(
    () =>
      usePictureState.subscribe((state, before) => {
        if (before.mode === "points" && state.mode !== "points") closeAll();
      }),
    [],
  );
  React.useEffect(() => closeAll, [path]);

  // Focus goes into what opens, and back to what opened it.
  const opener = React.useRef<string | null>(null);
  React.useEffect(
    () =>
      usePointsState.subscribe((state, before) => {
        const inner = (now: typeof state) => now.pair !== null || now.table;
        if (!inner(state) || inner(before)) return;
        const from = document.activeElement;
        opener.current = from?.matches(".pw-linkstop")
          ? ".pw-linkstop"
          : from instanceof HTMLElement && from.dataset.pair
            ? `[data-pair="${from.dataset.pair}"]`
            : state.pair
              ? `[data-pair="${pairKey(...state.pair)}"]`
              : '[data-pair="table"]';
      }),
    [],
  );
  const key = pair && pairKey(...pair);
  const table = wantsTable && !pair;
  const last = React.useRef({ key, table, busy });
  React.useEffect(() => {
    const before = last.current;
    last.current = { key, table, busy };
    if (!active || busy) return;
    const home = () => document.querySelector<HTMLElement>(".pw-column [data-home]")?.focus();
    if (before.busy) {
      // The column was away while the photos were lined up.
      if (document.activeElement === document.body) home();
    } else if (key && !before.key) home();
    else if (!key && !table && (before.key || before.table)) {
      const target = opener.current && document.querySelector<HTMLElement>(opener.current);
      if (target) target.focus();
      else home();
      opener.current = null;
    }
  }, [active, busy, key, table]);

  return { list, actions, pair: active ? pair : null, table: active && table };
}

function closeAll(): void {
  usePointsState.setState({
    pair: null,
    point: null,
    half: false,
    table: false,
    hoverPair: null,
    hoverPoint: null,
  });
}
