import React from "react";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { TrashIcon } from "../icons";
import { PtButton } from "../widgets/PtButton";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * Camera Database dialog: a "Camera | Sensor
 * Diagonal" table with + / trash at the bottom. Backed by the versioned
 * `CameraSensorDbV1` JSON store beside the settings file through
 * the new `camera_db_list/add/remove` commands. The sensor diagonal is the
 * single number the dialog shows; it is stored as the width/height pair at the
 * standard 3:2 aspect. Entries persist across restarts.
 */

type CameraDbEntry = {
  stable_id: string;
  make: string;
  model: string;
  sensor_diagonal_mm: number;
  /** Entry origin: "user" (editable store) or "factory" (bundled, read-only). */
  origin: "user" | "factory";
  /** Public source reference for factory entries; null for user entries. */
  source: string | null;
};

type CameraDbListResponse = {
  global_db_path: string;
  entries: CameraDbEntry[];
};

function fmtDiagonal(value: number): string {
  return new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }).format(value);
}

export function CameraDatabaseDialog(props: {
  frame: PtWindowProps["frame"];
  topZ: number;
  onFocus: () => void;
  onClose: () => void;
  onMove: (x: number, y: number) => void;
  onResize: (width: number, height: number) => void;
}) {
  const tr = useTr();
  const [entries, setEntries] = React.useState<CameraDbEntry[]>([]);
  const [dbPath, setDbPath] = React.useState<string | null>(null);
  const [selectedId, setSelectedId] = React.useState<string | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [adding, setAdding] = React.useState(false);
  const [make, setMake] = React.useState("");
  const [model, setModel] = React.useState("");
  const [diagonal, setDiagonal] = React.useState("43.3");

  const apply = React.useCallback((response: CameraDbListResponse) => {
    setEntries(response.entries);
    setDbPath(response.global_db_path);
  }, []);

  const reload = React.useCallback(async () => {
    try {
      apply(await appInvoke<CameraDbListResponse>("camera_db_list"));
      setError(null);
    } catch (err) {
      setError(String(err));
    }
  }, [apply]);

  React.useEffect(() => {
    void reload();
  }, [reload]);

  React.useEffect(() => {
    if (selectedId && !entries.some((entry) => entry.stable_id === selectedId)) {
      setSelectedId(entries[0]?.stable_id ?? null);
    }
  }, [entries, selectedId]);

  const addEntry = async () => {
    setError(null);
    const diagonalValue = Number(diagonal.trim().replace(",", "."));
    if (!make.trim() || !model.trim()) {
      setError(tr("Camera make and model are required."));
      return;
    }
    if (!Number.isFinite(diagonalValue) || diagonalValue <= 0) {
      setError(tr("Sensor diagonal must be a positive number (mm)."));
      return;
    }
    try {
      const response = await appInvoke<CameraDbListResponse>("camera_db_add", {
        make: make.trim(),
        model: model.trim(),
        sensor_diagonal_mm: diagonalValue,
      });
      apply(response);
      setAdding(false);
      setMake("");
      setModel("");
      setDiagonal("43.3");
    } catch (err) {
      setError(String(err));
    }
  };

  const deleteSelected = async () => {
    if (!selectedId) return;
    const selected = entries.find((entry) => entry.stable_id === selectedId);
    if (selected?.origin === "factory") return;
    setError(null);
    try {
      const response = await appInvoke<CameraDbListResponse>("camera_db_remove", {
        stable_id: selectedId,
      });
      apply(response);
      setSelectedId(null);
    } catch (err) {
      setError(String(err));
    }
  };

  return (
    <PtWindow
      id="camera_database"
      title={tr("Camera Database")}
      frame={props.frame}
      topZ={props.topZ}
      onFocus={props.onFocus}
      onClose={props.onClose}
      onMove={props.onMove}
      onResize={props.onResize}
    >
      <div className="pt-cameradb" data-testid="camera-database-dialog">
        <table className="pt-cameradb-table" aria-label={tr("Camera Database")}>
          <thead>
            <tr>
              <th>{tr("Camera")}</th>
              <th>{tr("Sensor Diagonal")}</th>
              <th>{tr("Source")}</th>
            </tr>
          </thead>
          <tbody>
            {entries.map((entry) => (
              <tr
                key={entry.stable_id}
                className={
                  selectedId === entry.stable_id ? "pt-cameradb-row-selected" : undefined
                }
                onClick={() => setSelectedId(entry.stable_id)}
                data-testid={`camera-db-row-${entry.stable_id}`}
              >
                <td>
                  {entry.make} / {entry.model}
                </td>
                <td>{fmtDiagonal(entry.sensor_diagonal_mm)} mm</td>
                <td
                  title={entry.source ?? undefined}
                  data-testid={`camera-db-row-source-${entry.stable_id}`}
                >
                  {entry.origin === "factory"
                    ? `${tr("Factory")}${entry.source ? ` — ${entry.source}` : ""}`
                    : tr("User")}
                </td>
              </tr>
            ))}
            {entries.length === 0 ? (
              <tr>
                <td colSpan={3} className="pt-cameradb-empty">
                  {tr("The camera database is empty.")}
                </td>
              </tr>
            ) : null}
          </tbody>
        </table>

        {adding ? (
          <form
            className="pt-cameradb-add"
            data-testid="camera-db-add-form"
            onSubmit={(event) => {
              event.preventDefault();
              void addEntry();
            }}
          >
            <input
              className="pt-input"
              value={make}
              placeholder={tr("Make")}
              aria-label={tr("Make")}
              onChange={(event) => setMake(event.target.value)}
            />
            <input
              className="pt-input"
              value={model}
              placeholder={tr("Model")}
              aria-label={tr("Model")}
              onChange={(event) => setModel(event.target.value)}
            />
            <input
              className="pt-input pt-cameradb-diagonal"
              value={diagonal}
              inputMode="decimal"
              aria-label={tr("Sensor diagonal (mm)")}
              title={tr("Stored at the standard 3:2 sensor aspect.")}
              onChange={(event) => setDiagonal(event.target.value)}
            />
            <span>mm</span>
            <PtButton type="submit" variant="default">
              {tr("Add")}
            </PtButton>
            <PtButton onClick={() => setAdding(false)}>{tr("Cancel")}</PtButton>
          </form>
        ) : null}

        {error ? <div className="pt-cameradb-error">{error}</div> : null}
        <div className="pt-cameradb-actions">
          <PtButton
            ariaLabel={tr("Add camera entry")}
            title={tr("Adds a camera with its sensor diagonal to the database.")}
            onClick={() => setAdding(true)}
          >
            +
          </PtButton>
          <PtButton
            ariaLabel={tr("Delete selected camera entry")}
            title={
              selectedId
                ? entries.find((entry) => entry.stable_id === selectedId)?.origin === "factory"
                  ? tr("Factory entries are read-only; add a user entry to override them.")
                  : tr("Removes the selected camera from the database.")
                : tr("Select an entry to delete.")
            }
            disabled={
              !selectedId ||
              entries.find((entry) => entry.stable_id === selectedId)?.origin === "factory"
            }
            onClick={() => void deleteSelected()}
          >
            <TrashIcon size={14} />
          </PtButton>
          {dbPath ? <div className="pt-cameradb-path">{dbPath}</div> : null}
        </div>
      </div>
    </PtWindow>
  );
}
