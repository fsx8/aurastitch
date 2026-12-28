use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReprojectionStats {
    pub mean_px: f64,
    pub median_px: f64,
    pub points: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationError {
    pub image_id: u32,
    pub observed_px: [f64; 2],
    pub reprojected_px: [f64; 2],
    pub error_px: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackDiagnostics {
    pub track_id: u32,
    pub mean_error_px: f64,
    pub max_error_px: f64,
    pub points: u32,
    pub observation_errors: Vec<ObservationError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchGraphSummary {
    pub num_images: usize,
    pub num_tracks: usize,
    pub connectivity: f64, // 0.0 to 1.0 (actual edges / possible edges)
    pub components: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizerReport {
    pub summary: MatchGraphSummary,
    pub residual_histogram: Vec<u32>, // buckets of 0.5px: [0-0.5, 0.5-1.0, ...]
    pub worst_tracks: Vec<TrackDiagnostics>,
    pub likely_causes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StitchTimings {
    pub exif_ms: u64,
    pub decode_ms: u64,
    pub stitch_ms: u64,
    pub total_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StitchMetrics {
    pub backend: String,
    pub detector: String,
    pub projection: String,
    pub input_images: usize,
    pub warnings: Vec<String>,
    pub lens: Vec<crate::exif::LensHeuristics>,
    pub exif: Vec<Option<crate::exif::ExifSummary>>,
    pub reprojection: ReprojectionStats,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracks: Option<Vec<TrackDiagnostics>>,
    pub optimizer_report: Option<OptimizerReport>,
    pub timings: StitchTimings,
}
