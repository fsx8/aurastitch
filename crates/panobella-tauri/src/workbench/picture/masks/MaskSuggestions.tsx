/** Masks that the program proposes: moving things, or what a plugin finds. */

import React from "react";
import { useAppStore } from "../../../app/store";
import { useTr } from "../../../i18n";
import { errorMessage } from "../../../lib/errors";
import { appInvoke, appPreviewImage, revokePreviewUrl } from "../../../runtime";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { LiveSlider } from "../controls/LiveSlider";
import { useMaskState } from "./maskState";

const MOVING = "moving";

export function MaskSuggestions(props: { photo: number; commits: EditorCommits }) {
  const tr = useTr();
  const { photo, commits } = props;
  const setError = useAppStore((state) => state.setError);
  const suggestion = useMaskState((state) => state.suggestion);
  const { set } = useMaskState.getState();
  const [plugins, setPlugins] = React.useState<string[]>([]);
  const [source, setSource] = React.useState(MOVING);
  const [ghost, setGhost] = React.useState(0.7);
  const [deviation, setDeviation] = React.useState(0.5);
  const [replace, setReplace] = React.useState(false);
  const [scope, setScope] = React.useState("photo");
  const [busy, setBusy] = React.useState(false);
  const [none, setNone] = React.useState(false);
  const request = React.useRef(0);

  React.useEffect(() => {
    let active = true;
    appInvoke<string[]>("mask_suggest_semantic_plugin_ids")
      .then((ids) => {
        if (active) setPlugins(ids);
      })
      .catch(() => {
        // Without plugins there are still the moving things.
      });
    return () => {
      active = false;
    };
  }, []);

  const forget = React.useCallback(() => {
    request.current += 1;
    setBusy(false);
    setNone(false);
    const shown = useMaskState.getState().suggestion;
    if (!shown) return;
    useMaskState.getState().set({ suggestion: null });
    revokePreviewUrl(shown.url);
  }, []);
  // A suggestion belongs to one photo.
  React.useEffect(() => forget, [forget, photo]);

  const moving = source === MOVING;
  const look = async () => {
    forget();
    request.current += 1;
    const mine = request.current;
    setBusy(true);
    set({ result: false });
    try {
      const found = moving
        ? await appPreviewImage<{ mask_present?: boolean }>(
            "mask_suggest_deghost_exclude_get_overlay",
            {
              image_id: photo,
              opacity: 0.8,
              ghost_threshold: ghost,
              dev_threshold_ratio: deviation,
            },
          )
        : await appPreviewImage<{ mask_present?: boolean }>("mask_suggest_semantic_get_overlay", {
            image_id: photo,
            plugin_id: source,
            opacity: 0.8,
          });
      if (mine !== request.current) {
        revokePreviewUrl(found.url);
        return;
      }
      if (found.mask_present) set({ suggestion: { photo, url: found.url } });
      else {
        revokePreviewUrl(found.url);
        setNone(true);
      }
    } catch (error) {
      if (mine === request.current) setError(errorMessage(error));
    } finally {
      if (mine === request.current) setBusy(false);
    }
  };
  const use = async () => {
    const command = {
      photo: "mask_suggest_apply",
      lens: "mask_suggest_apply_lens_group",
      all: "mask_suggest_apply_all",
    }[scope]!;
    setBusy(true);
    await commits.run(command, {
      ...(scope === "all" ? {} : { image_id: photo }),
      kind: moving ? "deghost_exclude" : "semantic",
      plugin_id: moving ? null : source,
      apply_mode: replace ? "replace" : "merge_max",
      ghost_threshold: moving ? ghost : null,
      dev_threshold_ratio: moving ? deviation : null,
    });
    forget();
  };

  return (
    <>
      {plugins.length > 0 ? (
        <label className="pw-stacked">
          <span>{tr("Look for")}</span>
          <select
            className="pw-select"
            value={source}
            onChange={(event) => {
              forget();
              setSource(event.currentTarget.value);
            }}
          >
            <option value={MOVING}>{tr("Things that moved")}</option>
            {plugins.map((id) => (
              <option key={id} value={id}>
                {id}
              </option>
            ))}
          </select>
        </label>
      ) : (
        <p>{tr("Hides things that moved between the photos.")}</p>
      )}
      {moving ? (
        <>
          <LiveSlider
            label={tr("Difference between the photos")}
            unit=" %"
            value={ghost}
            min={0}
            max={1}
            step={0.01}
            scale={100}
            onLive={() => {}}
            onCommit={(next) => {
              forget();
              setGhost(next);
            }}
          />
          <LiveSlider
            label={tr("Difference in this photo")}
            unit=" %"
            value={deviation}
            min={0}
            max={1}
            step={0.01}
            scale={100}
            onLive={() => {}}
            onCommit={(next) => {
              forget();
              setDeviation(next);
            }}
          />
        </>
      ) : null}
      <label className="pw-stacked">
        <span>{tr("Use it for")}</span>
        <select
          className="pw-select"
          value={scope}
          onChange={(event) => setScope(event.currentTarget.value)}
        >
          <option value="photo">{tr("This photo")}</option>
          <option value="lens">{tr("Photos with the same lens")}</option>
          <option value="all">{tr("All photos")}</option>
        </select>
      </label>
      <label className="pw-tickbox">
        <input
          type="checkbox"
          checked={replace}
          onChange={(event) => setReplace(event.currentTarget.checked)}
        />
        <span>{tr("Replace what is painted")}</span>
      </label>
      <div className="pw-pair">
        <button
          type="button"
          className="pw-btn"
          disabled={busy}
          onClick={() => (suggestion ? forget() : void look())}
        >
          {suggestion ? tr("Hide again") : tr("Show")}
        </button>
        <button type="button" className="pw-btn" disabled={busy} onClick={() => void use()}>
          {tr("Use")}
        </button>
      </div>
      <p className="pw-suggest-state" role="status">
        {busy ? (
          <>
            <i className="pw-spin" />
            {tr("Comparing the photos…")}
          </>
        ) : none ? (
          tr("Nothing was found in this photo.")
        ) : null}
      </p>
    </>
  );
}
