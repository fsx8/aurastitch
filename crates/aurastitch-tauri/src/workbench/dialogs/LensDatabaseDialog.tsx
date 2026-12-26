import React from "react";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { TrashIcon } from "../icons";
import { PtButton } from "../widgets/PtButton";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * Lens Database dialog: a simple list of the user
 * lens-DB entries with + / trash at the bottom. Backed by the existing user
 * lens-DB store: `lens_db_list` reads it, `lens_db_add_entry` appends a
 * placeholder entry, `lens_db_delete` removes the selected entry (every
 * variant backed up first, mirroring the save path's discipline).
 *
 * The window is a flat lens list; our store entries carry variants, so
 * the row label is the display name with the variant count in parentheses
 * when > 1. Entry refinement (calibration, save) flows through the Lens
 * Settings panel's AuraStitch extras.
 */

type LensDbEntrySummary = {
  stable_id: string;
  display_name: string;
  camera_make: string | null;
  camera_model: string;
  lens_model: string;
  variants: unknown[];
  /** "factory" for the bundled read-only factory entries; absent for user entries. */
  provenance?: string | null;
};

type LensDbListResponse = {
  global_db_path: string;
  entries: LensDbEntrySummary[];
  backups: number;
};

export function LensDatabaseDialog(props: {
  frame: PtWindowProps["frame"];
  topZ: number;
  onFocus: () => void;
  onClose: () => void;
  onMove: (x: number, y: number) => void;
  onResize: (width: number, height: number) => void;
}) {
  const tr = useTr();
  const [entries, setEntries] = React.useState<LensDbEntrySummary[]>([]);
  const [dbPath, setDbPath] = React.useState<string | null>(null);
  const [selectedId, setSelectedId] = React.useState<string | null>(null);
  const [error, setError] = React.useState<string | null>(null);

  const reload = React.useCallback(async () => {
    try {
      const response = await appInvoke<LensDbListResponse>("lens_db_list");
      setEntries(response.entries);
      setDbPath(response.global_db_path);
      setError(null);
    } catch (err) {
      setError(String(err));
    }
  }, []);

  React.useEffect(() => {
    void reload();
  }, [reload]);

  React.useEffect(() => {
    if (selectedId && !entries.some((entry) => entry.stable_id === selectedId)) {
      setSelectedId(entries[0]?.stable_id ?? null);
    } else if (!selectedId && entries.length > 0) {
      setSelectedId(entries[0].stable_id);
    }
  }, [entries, selectedId]);

  const addEntry = async () => {
    try {
      await appInvoke("lens_db_add_entry");
      await reload();
    } catch (err) {
      setError(String(err));
    }
  };

  const deleteSelected = async () => {
    if (!selectedId) return;
    const selected = entries.find((entry) => entry.stable_id === selectedId);
    if (selected?.provenance === "factory") return;
    try {
      await appInvoke("lens_db_delete", { entry_stable_id: selectedId });
      setSelectedId(null);
      await reload();
    } catch (err) {
      setError(String(err));
    }
  };

  return (
    <PtWindow
      id="lens_database"
      title={tr("Lens Database")}
      frame={props.frame}
      topZ={props.topZ}
      onFocus={props.onFocus}
      onClose={props.onClose}
      onMove={props.onMove}
      onResize={props.onResize}
    >
      <div className="pt-lensdb" data-testid="lens-database-dialog">
        <div className="pt-lensdb-list" role="listbox" aria-label={tr("Lens Database")}>
          {entries.map((entry) => (
            <button
              key={entry.stable_id}
              type="button"
              role="option"
              aria-selected={selectedId === entry.stable_id}
              className={
                selectedId === entry.stable_id
                  ? "pt-lensdb-row pt-lensdb-row-selected"
                  : "pt-lensdb-row"
              }
              onClick={() => setSelectedId(entry.stable_id)}
              title={`${entry.lens_model} — ${entry.camera_model}`}
            >
              {entry.display_name}
              {entry.variants.length > 1 ? ` (${entry.variants.length})` : ""}
              {entry.provenance === "factory" ? (
                <span
                  className="pt-lensdb-row-source"
                  data-testid={`lens-db-row-source-${entry.stable_id}`}
                >
                  {" "}
                  · {tr("Factory")}
                </span>
              ) : null}
            </button>
          ))}
          {entries.length === 0 ? (
            <div className="pt-lensdb-empty">{tr("The lens database is empty.")}</div>
          ) : null}
        </div>
        {error ? <div className="pt-lensdb-error">{error}</div> : null}
        <div className="pt-lensdb-actions">
          <PtButton
            ariaLabel={tr("Add lens entry")}
            title={tr("Add lens entry")}
            onClick={() => void addEntry()}
          >
            +
          </PtButton>
          <PtButton
            ariaLabel={tr("Delete selected lens entry")}
            title={
              selectedId
                ? entries.find((entry) => entry.stable_id === selectedId)?.provenance === "factory"
                  ? tr("Factory entries are read-only; add a user entry to override them.")
                  : tr(
                      "Delete the selected entry (a backup is kept; restore it with project_lens_db_restore_backup).",
                    )
                : tr("Select an entry to delete.")
            }
            disabled={
              !selectedId ||
              entries.find((entry) => entry.stable_id === selectedId)?.provenance === "factory"
            }
            onClick={() => void deleteSelected()}
          >
            <TrashIcon size={14} />
          </PtButton>
          {dbPath ? <div className="pt-lensdb-path">{dbPath}</div> : null}
        </div>
      </div>
    </PtWindow>
  );
}
