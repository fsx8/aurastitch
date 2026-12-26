import type {
  AuraProjectV1,
  ProjectStateResponse,
} from "../../../app/types";

export type ToolPin = {
  executable: string;
  pinned_version?: string | null;
  version_args: string[];
};

export type AdaptersConfig = {
  version: number;
  allow_nondeterministic: boolean;
  tools: Record<string, ToolPin>;
};

export type PluginToolStatus = {
  tool_id: string;
  configured: boolean;
  executable?: string | null;
  executable_exists: boolean;
  pinned_version?: string | null;
  version_args: string[];
  reported_version?: string | null;
  verified: boolean;
  message?: string | null;
};

export type PluginInventoryItem = {
  kind: string;
  id: string;
  available: boolean;
  status: string;
  message?: string | null;
  deterministic_ready: boolean;
  selected_by_project: boolean;
  capabilities: string[];
  tool_ids: string[];
  tool_statuses: PluginToolStatus[];
};

export type AdaptersStatusResponse = {
  user_config_path: string;
  project_config_path?: string | null;
  project_config: AdaptersConfig;
  effective_config: AdaptersConfig;
};

export type ProjectSelection = Pick<AuraProjectV1, "photometric" | "control_point_assistant">;
export type ProjectStateUpdate = (state: ProjectStateResponse) => void;
