import type { I18nVars } from "../../../i18n";
export type ExternalEditor = {
  id: string;
  name: string;
  executable: string;
  args: string[];
  approved?: boolean;
  approved_at?: string | null;
  last_verified_version?: string | null;
  executable_sha256?: string | null;
};

export type FinalHandoffPresetKind = {
  type: "final";
  format: string;
  compression?: string | null;
  bigtiff?: string | null;
  hdr_sample_format?: string | null;
  exr_compression?: string | null;
  handoff_manifest?: boolean;
};

export type LayersHandoffPresetKind = {
  type: "layers";
  downscale?: number;
  format: string;
  layers_mode?: string;
  include_masks?: boolean;
  include_seam?: boolean;
  compression?: string | null;
  bigtiff?: string | null;
  photoshop_bridge?: boolean;
};

export type HandoffPresetKind = FinalHandoffPresetKind | LayersHandoffPresetKind;

export type HandoffPreset = {
  id: string;
  name: string;
  editor_id?: string | null;
  out_dir: string;
  open: string;
  kind: HandoffPresetKind;
};

export type ExternalToolsConfig = {
  version: number;
  editors: ExternalEditor[];
  presets: HandoffPreset[];
};

export type ExternalToolsConfigResponse = {
  config_path: string;
  data: ExternalToolsConfig;
};

export type PhotoshopBridgeReport = {
  out?: string;
};

export type TrFn = (key: string, vars?: I18nVars) => string;
