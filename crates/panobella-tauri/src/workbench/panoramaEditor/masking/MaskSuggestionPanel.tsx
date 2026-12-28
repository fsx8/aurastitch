export function MaskSuggestionPanel(props: {
  selectedId: number | null;
  suggestKind: "deghost_exclude" | "semantic";
  setSuggestKind: (value: "deghost_exclude" | "semantic") => void;
  semanticPluginIds: string[];
  semanticPluginId: string;
  setSemanticPluginId: (value: string) => void;
  suggestApplyMode: "merge_max" | "replace";
  setSuggestApplyMode: (value: "merge_max" | "replace") => void;
  ghostThreshold: number;
  setGhostThreshold: (value: number) => void;
  devRatio: number;
  setDevRatio: (value: number) => void;
  suggestOverlayUrl: string | null;
  suggestMaskPresent: boolean;
  showSuggestion: boolean;
  setShowSuggestion: (value: boolean) => void;
  onPreviewSuggestion: () => Promise<void>;
  onApplyToSelected: () => Promise<void>;
  onApplyToLensGroup: () => Promise<void>;
  onApplyToAllEnabled: () => Promise<void>;
}) {
  return (
    <div className="rounded-box border-base-300 bg-base-100 mb-3 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">Smart Mask Suggestions</div>
      <div className="flex flex-wrap items-center gap-3">
        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">Type</span>
          <select
            className="select select-bordered select-sm mt-1"
            value={props.suggestKind}
            onChange={(event) => {
              props.setShowSuggestion(false);
              props.setSuggestKind(event.target.value as "deghost_exclude" | "semantic");
            }}
          >
            <option value="deghost_exclude">Heuristic (Deghost Exclude)</option>
            <option value="semantic">Semantic (Plugin)</option>
          </select>
        </label>

        {props.suggestKind === "semantic" ? (
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Plugin</span>
            <select
              className="select select-bordered select-sm mt-1"
              value={props.semanticPluginId}
              onChange={(event) => {
                props.setShowSuggestion(false);
                props.setSemanticPluginId(event.target.value);
              }}
            >
              {props.semanticPluginIds.length === 0 ? (
                <option value={props.semanticPluginId}>{props.semanticPluginId}</option>
              ) : (
                props.semanticPluginIds.map((id) => (
                  <option key={id} value={id}>
                    {id}
                  </option>
                ))
              )}
            </select>
          </label>
        ) : (
          <>
            <label className="text-base-content/70 flex items-center gap-2 text-xs">
              <span>Ghost Threshold</span>
              <input
                type="number"
                className="input input-bordered input-sm w-20"
                step="0.01"
                min="0"
                max="1"
                value={props.ghostThreshold}
                onChange={(event) => props.setGhostThreshold(Number(event.target.value))}
              />
            </label>
            <label className="text-base-content/70 flex items-center gap-2 text-xs">
              <span>Deviation Ratio</span>
              <input
                type="number"
                className="input input-bordered input-sm w-20"
                step="0.01"
                min="0"
                max="1"
                value={props.devRatio}
                onChange={(event) => props.setDevRatio(Number(event.target.value))}
              />
            </label>
          </>
        )}

        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">Apply</span>
          <select
            className="select select-bordered select-sm mt-1"
            value={props.suggestApplyMode}
            onChange={(event) =>
              props.setSuggestApplyMode(event.target.value as "merge_max" | "replace")
            }
          >
            <option value="merge_max">Merge (Max)</option>
            <option value="replace">Replace</option>
          </select>
        </label>

        <button
          className="btn btn-sm"
          disabled={props.selectedId === null}
          onClick={() => void props.onPreviewSuggestion()}
        >
          Preview suggestion
        </button>
        <button
          className="btn btn-sm"
          disabled={props.selectedId === null}
          onClick={() => void props.onApplyToSelected()}
        >
          Apply to selected
        </button>
        <button
          className="btn btn-sm"
          disabled={props.selectedId === null}
          onClick={() => void props.onApplyToLensGroup()}
        >
          Apply to lens group
        </button>
        <button className="btn btn-sm" onClick={() => void props.onApplyToAllEnabled()}>
          Apply to all enabled
        </button>

        <label className="label cursor-pointer gap-2">
          <input
            type="checkbox"
            className="checkbox checkbox-sm"
            checked={props.showSuggestion}
            onChange={(event) => props.setShowSuggestion(event.target.checked)}
            disabled={!props.suggestOverlayUrl}
          />
          <span className="label-text text-base-content/70 text-xs">Show suggestion overlay</span>
        </label>

        {props.suggestOverlayUrl ? (
          <span
            className={
              props.suggestMaskPresent ? "text-success text-xs" : "text-base-content/50 text-xs"
            }
          >
            {props.suggestMaskPresent ? "suggestion available" : "no suggestion"}
          </span>
        ) : null}
      </div>
      <div className="text-base-content/60 mt-2 text-xs">
        Heuristic suggestions are deterministic and reversible (Undo). Semantic suggestions require
        an offline plugin.
      </div>
    </div>
  );
}
