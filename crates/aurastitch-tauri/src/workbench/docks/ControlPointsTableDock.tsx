import React from "react";
import { useAppStore } from "../../app/store";
import type { CpListEntry, CpListResponse } from "../../app/types";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { cpColorIndex, cpPairNumbering } from "../cpColors";
import { PtButton } from "../widgets/PtButton";
import { PtDropdown } from "../widgets/PtDropdown";

/**
 * Control Points table dock, the
 * collapsible bottom dock of the main window: "Images:
 * [Any][Any]" + "Type:" filters, the `Image | Image | Num | Type | Distance`
 * columns with Distance descending as the default sort
 * (worst pairs first), live with CP edits, and a Help button.
 *
 * Distances are the `cp_list` on-demand residuals; the dock
 * refetches whenever the project state changes (CP edits, optimizer runs).
 * `Num` is the per-pair numbering (it restarts for every
 * image pair).
 */

type SortColumn = "image_i" | "num" | "distance";

export type DockRow = {
  index: number;
  image_i: number;
  image_j: number;
  num: number;
  kind: string;
  error_px: number | null;
};

/** Pure row builder (tests cover sorting/filtering against this). */
export function buildDockRows(points: CpListEntry[]): DockRow[] {
  const nums = cpPairNumbering(points.map((p) => ({ image_i: p.image_i, image_j: p.image_j })));
  return points.map((point, position) => ({
    index: point.index,
    image_i: point.image_i,
    image_j: point.image_j,
    num: nums[position],
    kind: point.kind,
    error_px: point.error_px,
  }));
}

export function sortDockRows(rows: DockRow[], column: SortColumn, desc: boolean): DockRow[] {
  const sorted = [...rows].sort((a, b) => {
    if (column === "num") return a.num - b.num;
    if (column === "image_i") return a.image_i - b.image_i || a.image_j - b.image_j;
    const av = a.error_px ?? Number.POSITIVE_INFINITY;
    const bv = b.error_px ?? Number.POSITIVE_INFINITY;
    return av - bv;
  });
  return desc ? sorted.reverse() : sorted;
}

export function ControlPointsTableDock(props: { onOpenHelp: () => void }) {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const [rows, setRows] = React.useState<DockRow[]>([]);
  const [solutionAvailable, setSolutionAvailable] = React.useState(false);
  const [filterI, setFilterI] = React.useState("any");
  const [filterJ, setFilterJ] = React.useState("any");
  const [filterType, setFilterType] = React.useState("all");
  const [sortColumn, setSortColumn] = React.useState<SortColumn>("distance");
  const [sortDesc, setSortDesc] = React.useState(true);

  const images = projectState?.project.images ?? [];

  React.useEffect(() => {
    let canceled = false;
    appInvoke<CpListResponse>("cp_list", {})
      .then((response) => {
        if (canceled) return;
        setRows(buildDockRows(response.points));
        setSolutionAvailable(response.solution_available);
      })
      .catch(() => {
        if (!canceled) {
          setRows([]);
          setSolutionAvailable(false);
        }
      });
    return () => {
      canceled = true;
    };
  }, [projectState]);

  const filtered = rows.filter((row) => {
    const matchI =
      filterI === "any" || row.image_i === Number(filterI) || row.image_j === Number(filterI);
    const matchJ =
      filterJ === "any" || row.image_i === Number(filterJ) || row.image_j === Number(filterJ);
    const matchType = filterType === "all" || row.kind === filterType;
    return matchI && matchJ && matchType;
  });
  const sorted = sortDockRows(filtered, sortColumn, sortDesc);

  const formatDist = (errorPx: number | null) => (errorPx == null ? "—" : errorPx.toFixed(1));
  const imageNumber = (imageId: number) => images.findIndex((img) => img.id === imageId) + 1;

  const sortHeader = (column: SortColumn, label: string) => (
    <button
      type="button"
      className="pt-cpd-sort"
      onClick={() => {
        if (sortColumn === column) setSortDesc(!sortDesc);
        else {
          setSortColumn(column);
          setSortDesc(true);
        }
      }}
    >
      {label}
      {sortColumn === column ? (sortDesc ? " ▼" : " ▲") : ""}
    </button>
  );

  return (
    <div className="pt-cpd" data-testid="cp-table">
      <div className="pt-cpd-filters">
        <span className="pt-lens-label">{tr("Images:")}</span>
        <PtDropdown
          value={filterI}
          options={[
            { value: "any", label: tr("Any") },
            ...images.map((image, index) => ({
              value: String(image.id),
              label: String(index + 1),
            })),
          ]}
          onChange={setFilterI}
          title={tr("Filter by image")}
        />
        <PtDropdown
          value={filterJ}
          options={[
            { value: "any", label: tr("Any") },
            ...images.map((image, index) => ({
              value: String(image.id),
              label: String(index + 1),
            })),
          ]}
          onChange={setFilterJ}
          title={tr("Filter by image")}
        />
        <span className="pt-lens-label pt-cpd-type-label">{tr("Type:")}</span>
        <PtDropdown
          value={filterType}
          options={[
            { value: "all", label: tr("(all)") },
            { value: "normal", label: tr("Normal") },
          ]}
          onChange={setFilterType}
          title={tr("Filter by control point type")}
        />
        {!solutionAvailable ? (
          <span className="pt-cp-nosolution">{tr("Distances: align first")}</span>
        ) : null}
        <div className="pt-cpd-spacer" />
        <PtButton onClick={props.onOpenHelp} title={tr("Help for the control points table")}>
          {tr("Help")}
        </PtButton>
      </div>

      <div className="pt-cpd-body">
        <table className="pt-cpd-table" data-testid="cp-table-rows">
          <thead>
            <tr>
              <th>{sortHeader("image_i", tr("Image"))}</th>
              <th>{tr("Image")}</th>
              <th>{sortHeader("num", tr("Num"))}</th>
              <th>{tr("Type")}</th>
              <th>{sortHeader("distance", tr("Distance"))}</th>
            </tr>
          </thead>
          <tbody>
            {sorted.length === 0 ? (
              <tr>
                <td colSpan={5} className="pt-cpd-empty">
                  {tr("No control points match the current filters.")}
                </td>
              </tr>
            ) : (
              sorted.map((row) => (
                <tr key={row.index} data-testid={`cp-table-row-${row.index}`}>
                  <td>{imageNumber(row.image_i) || row.image_i}</td>
                  <td>{imageNumber(row.image_j) || row.image_j}</td>
                  <td>
                    <span
                      className="pt-cp-chip"
                      data-cp-idx={cpColorIndex(
                        Math.min(row.image_i, row.image_j),
                        Math.max(row.image_i, row.image_j),
                        row.num,
                      )}
                    >
                      {row.num}
                    </span>
                  </td>
                  <td>{row.kind === "normal" ? tr("Normal") : row.kind}</td>
                  <td>{formatDist(row.error_px)}</td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
