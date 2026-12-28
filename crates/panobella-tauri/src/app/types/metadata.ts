export type ProjectMetadataGpsV1 = {
  lat_deg: number;
  lon_deg: number;
  alt_m?: number | null;
};

export type ProjectMetadataV1 = {
  gps?: ProjectMetadataGpsV1 | null;
  heading_deg?: number | null;
  pitch_deg?: number | null;
  roll_deg?: number | null;
  /** Metadata panel: embed GPS/location data in outputs (null = default embed-when-present). */
  use_source_gps?: boolean | null;
  /** Metadata panel: embed heading/pitch/roll in outputs (null = default embed-when-present). */
  use_source_orientation?: boolean | null;
  /** Metadata panel: output resolution in ppi (informational). */
  resolution_ppi?: number | null;
};

export type MetadataFixGpsResponse = {
  lat_deg: number;
  lon_deg: number;
  alt_m?: number | null;
};

export type MetadataFixSummaryResponse = {
  format: string;
  image_width?: number | null;
  image_height?: number | null;
  photosphere_equirect: boolean;
  gps?: MetadataFixGpsResponse | null;
  heading_deg?: number | null;
  pitch_deg?: number | null;
  roll_deg?: number | null;
};

export type MetadataFixPreviewResponse = {
  current: MetadataFixSummaryResponse;
  target: MetadataFixSummaryResponse;
  backup_path: string;
};

export type MetadataValueSource = "missing" | "exif" | "xmp" | "raw" | "database" | "override";

export type CameraMetadataOverrideV1 = {
  camera_make?: string | null;
  camera_model?: string | null;
  lens_name?: string | null;
  sensor_width_mm?: number | null;
  sensor_height_mm?: number | null;
};

export type ExifSummaryV1 = {
  lens_model?: string | null;
  make_name?: string | null;
  model_name?: string | null;
  focal_length_mm?: number | null;
  focal_length_35mm?: number | null;
  sensor_width_mm?: number | null;
  sensor_height_mm?: number | null;
  /** Exposure time in seconds (Image Parameters Exposure column, read-only). */
  exposure_time?: number | null;
  /** F-number (Image Parameters Aperture column, read-only). */
  f_number?: number | null;
  /** ISO speed (Image Parameters ISO column, read-only). */
  iso?: number | null;
  orientation?: number | null;
  capture_time?: string | null;
  pano?: {
    projection_type?: string | null;
    full_width_pixels?: number | null;
    full_height_pixels?: number | null;
  } | null;
  capture_pose?: {
    yaw_deg?: number | null;
    pitch_deg?: number | null;
    roll_deg?: number | null;
    confidence: number;
    source_kind: "drone" | "phone_imu" | "pano_xmp" | "compass" | "generic";
    tags_used: string[];
  } | null;
  matched_camera_sensor_db?: { stable_id: string; payload_hash: string } | null;
  provenance?: {
    lens_model?: MetadataValueSource;
    make_name?: MetadataValueSource;
    model_name?: MetadataValueSource;
    focal_length_mm?: MetadataValueSource;
    focal_length_35mm?: MetadataValueSource;
    sensor_width_mm?: MetadataValueSource;
    sensor_height_mm?: MetadataValueSource;
    orientation?: MetadataValueSource;
    capture_time?: MetadataValueSource;
    pano?: MetadataValueSource;
    capture_pose?: MetadataValueSource;
  } | null;
  issues?: { path: string; field: string; source: MetadataValueSource; message: string }[];
};

export type MetadataPlacementModeV1 = "auto" | "on" | "off";

export type MetadataPlacementPriorV1 = {
  image_idx: number;
  yaw_deg?: number | null;
  pitch_deg?: number | null;
  roll_deg?: number | null;
  confidence: number;
  source_kind: "drone" | "phone_imu" | "pano_xmp" | "compass" | "generic";
  tags_used: string[];
};

export type MetadataPlacementImageV1 = {
  enabled: boolean;
  prior?: MetadataPlacementPriorV1 | null;
  warning?: string | null;
};

export type MetadataPlacementSettingsV1 = {
  enabled: boolean;
  already_positioned_mode: MetadataPlacementModeV1;
  detected_already_positioned: boolean;
  detection_reason?: string | null;
  /**
   * Gravity-consistent auto-level opt-out (ADR-0017; serde default true).
   * Part of the camera-solution inputs fingerprint: toggling it invalidates
   * the stored solution so the next align/render re-solves.
   */
  auto_level?: boolean;
  /** Opt-in fallback for fresh solves without usable orientation metadata. */
  level_from_lines?: boolean;
  images: Record<string, MetadataPlacementImageV1>;
};
