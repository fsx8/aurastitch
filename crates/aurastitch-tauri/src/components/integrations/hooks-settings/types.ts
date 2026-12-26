export type HooksPreferences = {
  enabled: boolean;
  acknowledged_risks: boolean;
  allow_user_config: boolean;
  allow_project_config: boolean;
};

export type HooksStatusResponse = {
  runtime_enabled: boolean;
  acknowledged_risks: boolean;
  allow_user_config: boolean;
  allow_project_config: boolean;
  user: HooksConfigFileStatusResponse;
  project?: HooksConfigFileStatusResponse | null;
};

export type HooksConfigFileStatusResponse = {
  path: string;
  exists: boolean;
  enabled?: boolean | null;
  pre_hooks?: number | null;
  post_hooks?: number | null;
  error?: string | null;
};

export type HooksPreviewReport = unknown;
export type HooksValidationReport = unknown;
