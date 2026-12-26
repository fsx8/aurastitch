import React from "react";
import type { ProjectImageV1 } from "../../../app/types";
import type { I18nVars } from "../../../i18n";

/**
 * `<details>/<summary>` exposes an AXDisclosureTriangle with
 * no press action on macOS WebKit, leaving these menus unreachable through
 * accessibility. A real button with `aria-expanded` + outside-click close is
 * operable everywhere; the menu also closes when an item is activated or
 * Escape is pressed. Visuals match the daisyUI `<details class="dropdown">`
 * this replaces.
 */
function ToolbarDropdown(props: { label: string; end?: boolean; children: React.ReactNode }) {
  const [open, setOpen] = React.useState(false);
  const rootRef = React.useRef<HTMLDivElement | null>(null);
  React.useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent): void => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);
  return (
    <div ref={rootRef} className={props.end ? "dropdown dropdown-end" : "dropdown"}>
      <button
        type="button"
        className="btn btn-outline btn-sm"
        aria-expanded={open}
        aria-haspopup="menu"
        onClick={() => setOpen((current) => !current)}
      >
        {props.label}
      </button>
      {open ? (
        <div
          className="menu dropdown-content rounded-box border-base-300 bg-base-100 z-[10] mt-2 w-72 border p-2 shadow-xl"
          onClick={() => setOpen(false)}
        >
          {props.children}
        </div>
      ) : null}
    </div>
  );
}

export function SourceImagesToolbar(props: {
  tr: (key: string, vars?: I18nVars) => string;
  simpleMode: boolean;
  images: ProjectImageV1[];
  selectedCount: number;
  singleImage: ProjectImageV1 | null;
  selectedLensGroupId: string | null;
  lensGroupOverrideActive: boolean;
  lensDbDecisionActive: boolean;
  anySelectedImageOverride: boolean;
  onRemove: () => void;
  onMoveUp: () => void;
  onMoveDown: () => void;
  onSort: () => void;
  onOpenFile: () => void;
  onLinkExposure: () => void;
  onUnlinkExposure: () => void;
  onLinkWb: () => void;
  onUnlinkWb: () => void;
  onSetWbOffset: () => void;
  onResetWbOffset: () => void;
  onToggleViewpoint: () => void;
  onSetImageOverride: () => void;
  onClearImageOverride: () => void;
  onSetLensGroupOverride: () => void;
  onClearLensGroupOverride: () => void;
  onAutoMatchLensDb: () => void;
  onSaveLensGroupToLensDb: () => void;
  onClearLensDbDecision: () => void;
  onReapplyCameraMetadata: () => void;
}) {
  return (
    <div className="as-workspace-body-header">
      <div className="as-action-group">
        <button
          className="btn btn-sm"
          disabled={props.selectedCount === 0}
          onClick={props.onRemove}
        >
          {props.tr("Remove")}
        </button>
        <button
          className="btn btn-ghost btn-sm"
          disabled={props.selectedCount !== 1}
          onClick={props.onMoveUp}
        >
          {props.tr("Move up")}
        </button>
        <button
          className="btn btn-ghost btn-sm"
          disabled={props.selectedCount !== 1}
          onClick={props.onMoveDown}
        >
          {props.tr("Move down")}
        </button>
        <button
          className="btn btn-ghost btn-sm"
          disabled={props.images.length < 2}
          onClick={props.onSort}
        >
          {props.tr("Sort A-Z")}
        </button>
        <button
          className="btn btn-ghost btn-sm"
          disabled={!props.singleImage}
          onClick={props.onOpenFile}
        >
          {props.tr("Open file")}
        </button>
      </div>

      <div className="as-action-group">
        {!props.simpleMode ? (
          <>
            <ToolbarDropdown label={props.tr("Adjust selected")}>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onLinkExposure}
              >
                {props.tr("Link Exposure")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onUnlinkExposure}
              >
                {props.tr("Unlink Exposure")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onLinkWb}
              >
                {props.tr("Link WB")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onUnlinkWb}
              >
                {props.tr("Unlink WB")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onSetWbOffset}
              >
                {props.tr("Set WB Offset")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onResetWbOffset}
              >
                {props.tr("Reset WB Offset")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onToggleViewpoint}
              >
                {props.tr("Toggle Viewpoint")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0}
                onClick={props.onSetImageOverride}
              >
                {props.selectedCount > 1
                  ? props.tr("Selected overrides...")
                  : props.tr("Image override...")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.selectedCount === 0 || !props.anySelectedImageOverride}
                onClick={props.onClearImageOverride}
              >
                {props.selectedCount > 1
                  ? props.tr("Clear selected overrides")
                  : props.tr("Clear image override")}
              </button>
            </ToolbarDropdown>

            <ToolbarDropdown label={props.tr("Lens & metadata")} end>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={!props.selectedLensGroupId}
                onClick={props.onSetLensGroupOverride}
              >
                {props.tr("Lens group override...")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={!props.lensGroupOverrideActive || !props.selectedLensGroupId}
                onClick={props.onClearLensGroupOverride}
              >
                {props.tr("Clear lens group override")}
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={!props.selectedLensGroupId}
                onClick={props.onAutoMatchLensDb}
              >
                Lens DB auto-match…
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={!props.selectedLensGroupId}
                onClick={props.onSaveLensGroupToLensDb}
              >
                Save lens DB entry…
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={!props.lensDbDecisionActive || !props.selectedLensGroupId}
                onClick={props.onClearLensDbDecision}
              >
                Clear lens DB decision
              </button>
              <button
                className="btn btn-ghost btn-sm justify-start"
                disabled={props.images.length === 0}
                onClick={props.onReapplyCameraMetadata}
              >
                Re-apply camera DB
              </button>
            </ToolbarDropdown>
          </>
        ) : null}

        <div className="as-toolbar-summary">
          {props.tr("Selected: {selected} / {total}", {
            selected: props.selectedCount,
            total: props.images.length,
          })}
        </div>
      </div>
    </div>
  );
}
