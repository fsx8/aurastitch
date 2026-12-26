import type { LensProfileStatusV1, LensProfileV1, LensProfilesStatusResponse } from "../../../app/types";
import type { TrFn } from "./types";

type LensProfilesInspectSectionProps = {
  tr: TrFn;
  selectedProfile: LensProfileV1 | null;
  status: LensProfilesStatusResponse | null;
  statusProfileById: Map<string, LensProfileStatusV1>;
  sourceLabel: (source?: string | null) => string;
  onRename: () => void;
  onExportAuraExchange: () => void;
  onExportOpenCv: () => void;
};

export function LensProfilesInspectSection(props: LensProfilesInspectSectionProps) {
  const selected = props.selectedProfile;

  return (
    <section className="rounded-box border border-base-300 bg-base-100 p-4 shadow-sm">
      <div className="mb-2 font-semibold text-base-content">Inspect</div>
      {!selected ? (
        <div className="text-sm text-base-content/50">(select a profile)</div>
      ) : (
        <div className="text-sm text-base-content">
          <div className="text-base font-semibold">{String(selected.name ?? selected.id)}</div>
          <div className="font-mono text-xs text-base-content/60">{String(selected.id)}</div>
          <div className="mt-2 flex flex-wrap gap-1.5">
            <span className="badge badge-info badge-outline badge-sm">
              {props.sourceLabel(props.statusProfileById.get(String(selected.id))?.source ?? null)}
            </span>
            <span className="badge badge-warning badge-outline badge-sm">{props.tr("Project scope")}</span>
          </div>
          <div className="mt-3 grid gap-3 md:grid-cols-2">
            <div className="rounded-box border border-base-300 p-3">
              <div className="mb-2 text-xs text-base-content/60">Intrinsics</div>
              <div className="font-mono text-xs">
                fx={String(selected?.params?.fx ?? "")} fy={String(selected?.params?.fy ?? "")}
                <br />
                cx={String(selected?.params?.cx ?? "")} cy={String(selected?.params?.cy ?? "")}
              </div>
            </div>
            <div className="rounded-box border border-base-300 p-3">
              <div className="mb-2 text-xs text-base-content/60">Distortion</div>
              <div className="font-mono text-xs">
                k1={String(selected?.params?.k1 ?? "")} k2={String(selected?.params?.k2 ?? "")} k3={String(selected?.params?.k3 ?? "")}
                <br />
                p1={String(selected?.params?.p1 ?? "")} p2={String(selected?.params?.p2 ?? "")}
              </div>
            </div>
          </div>
          <div className="mt-3 text-xs text-base-content/60">
            Payload hash: <span className="font-mono">{props.status?.profiles?.find((profile) => profile.id === String(selected.id))?.payload_hash ?? ""}</span>
          </div>
          <div className="mt-3 flex flex-wrap gap-2">
            <button className="btn btn-sm" onClick={props.onRename}>
              Rename
            </button>
            <button className="btn btn-sm" onClick={props.onExportAuraExchange}>
              Export Aura Exchange
            </button>
            <button className="btn btn-sm" onClick={props.onExportOpenCv}>
              Export OpenCV
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
