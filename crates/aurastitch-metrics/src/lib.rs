#![forbid(unsafe_code)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Current UTC time as an RFC 3339 string, or `None` if formatting fails.
///
/// Canonical helper for report/timestamp fields where the schema keeps the
/// value optional.
pub fn now_rfc3339_utc() -> Option<String> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// Current UTC time as an RFC 3339 string.
///
/// For call sites that require a `String`: the astronomically unlikely
/// formatting failure falls back to the Unix epoch rather than panicking.
pub fn now_rfc3339_utc_or_epoch() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct StageTimingsMs {
    pub stages: BTreeMap<String, u64>,
}

impl StageTimingsMs {
    pub fn set(&mut self, stage: &str, ms: u64) {
        self.stages.insert(stage.to_string(), ms);
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct CacheCounters {
    pub hits: BTreeMap<String, u64>,
    pub misses: BTreeMap<String, u64>,
    pub stores: BTreeMap<String, u64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct IoCounters {
    pub read_bytes: BTreeMap<String, u64>,
    pub write_bytes: BTreeMap<String, u64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct MemoryEstimateBytes {
    pub decoded_inputs: u64,
    pub output_buffers: u64,
    pub estimated_peak_working_set: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsCollection {
    pub enabled: bool,
}

impl Default for MetricsCollection {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct GpuWarpVramDecisionReport {
    #[serde(default)]
    pub cap_bytes: Option<u64>,
    #[serde(default)]
    pub overhead_bytes: u64,
    #[serde(default)]
    pub residency: String,
    #[serde(default)]
    pub within_budget: bool,
    #[serde(default)]
    pub max_dispatch_pixels: u32,
    #[serde(default)]
    pub effective_dispatch_pixels: u32,
    #[serde(default)]
    pub estimated_peak_bytes: u64,

    // Inputs/buffers used in planning.
    #[serde(default)]
    pub cached_inputs_bytes: u64,
    #[serde(default)]
    pub worst_streaming_input_bytes: u64,
    #[serde(default)]
    pub per_dispatch_fixed_bytes: u64,
    #[serde(default)]
    pub per_pixel_bytes: u64,
    #[serde(default)]
    pub requested_pixels: u32,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct GpuWarpParityReport {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub tripped: bool,
    #[serde(default)]
    pub samples: u32,
    #[serde(default)]
    pub max_abs: f64,
    #[serde(default)]
    pub mean_abs: f64,
    #[serde(default)]
    pub tolerance_max_abs: f64,
    #[serde(default)]
    pub tolerance_mean_abs: f64,
    /// Reserved for compatibility; non-opaque inputs use the CPU warp.
    #[serde(default)]
    pub rgb_alpha_edge_skips: u32,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct GpuWarpSamplingReport {
    #[serde(default)]
    pub requested: bool,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub used: bool,
    #[serde(default)]
    pub vram_cap_bytes: Option<u64>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_decision: Option<GpuWarpVramDecisionReport>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parity: Option<GpuWarpParityReport>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_device_id: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_device_id: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_device_name: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_backend: Option<String>,
}

/// Per-stage GPU telemetry for the non-warp quality-render stages (ADR-0029):
/// multiband blend (`gpu.blend`), hole-fill diffusion (`gpu.fill`), tonemap
/// (`gpu.tonemap`), ordered-Bayer dither (`gpu.dither`) and the fused
/// tonemap+encode+dither kernel (`gpu.fused`, ADR-0031). Same
/// requested/supported/enabled/used contract as [`GpuWarpSamplingReport`]
/// (ADR-0027) plus the per-render tile split. Additive schema evolution
/// (schema_version stays 1): every field is serde-defaulted on read and
/// absent stages are omitted on write (`Option` +
/// `skip_serializing_if`), so reports from renders that never recorded a
/// stage stay byte-compatible with older readers and old reports load into
/// new readers with the new fields absent.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct GpuStageReport {
    #[serde(default)]
    pub requested: bool,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub used: bool,
    /// The stage's work ran inside the fused tonemap+encode+dither kernel
    /// (ADR-0031) for the counted tiles, instead of this stage's separable
    /// kernel. On the dedicated `fused` slot (see [`GpuRunReport`]) the flag
    /// is definitionally true whenever the stage is enabled — that slot
    /// exists only for the fused kernel itself. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fused: bool,
    /// Tiles of this stage's work dispatched on the GPU vs run on the CPU
    /// after a per-stage fallback within this render (0 when the stage was
    /// inapplicable by configuration — that case carries `fallback_reason`).
    #[serde(default)]
    pub tiles_gpu: u64,
    #[serde(default)]
    pub tiles_cpu: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_backend: Option<String>,
    /// Multiband level count the blend stage ran with (`gpu.blend` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiband_levels: Option<u32>,
    /// True when the blend stage ran the pinned multi-res fusion operator
    /// (`aurastitch_gpu::fusion_multires`, fixed 3 bands) instead of the
    /// seam-multiband kernels — default fusion-recipe renders (`gpu.blend`
    /// only). Additive schema evolution (schema_version stays 1): serde-
    /// defaulted on read, omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fusion_multires: bool,
    /// Max work tile (tile_size + 2*halo, clamped) the blend GPU buffers were
    /// prepared for (`gpu.blend` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_work_tile: Option<(u32, u32)>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct GpuRunReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warp_sampling: Option<GpuWarpSamplingReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<GpuStageReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<GpuStageReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tonemap: Option<GpuStageReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dither: Option<GpuStageReport>,
    /// The fused tonemap+encode+dither kernel as its own stage (ADR-0031).
    /// The dedicated slot mirrors `QualityRenderDiagnostics.gpu_fused`: the
    /// default render (no tonemap, dither Off) fuses only the encode, so no
    /// separable tonemap/dither stage is applicable and this slot is the
    /// only telemetry for the fused GPU crop-out stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fused: Option<GpuStageReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostProcessRunReport {
    pub white_balance_kelvin: u32,
    pub white_balance_tint: f32,
    pub hdr_workflow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr_exposure_ev: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone_curve_strength: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saturation: Option<f32>,
}

// ---
// Plugin/adapters run manifests

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginRunKind {
    SeamFinder,
    SemanticMask,
    BlendAdapter,
    ControlPointGenerator,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolVersionRecordV1 {
    pub tool_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginRunRecordV1 {
    pub kind: PluginRunKind,
    pub plugin_id: String,
    pub negotiated_api_major: u32,
    pub output_version: u32,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_versions: Vec<ToolVersionRecordV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_digest_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_digest_sha256: Option<String>,

    #[serde(default)]
    pub deterministic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_determinism_reason: Option<String>,
}

impl PluginRunRecordV1 {
    pub fn new(
        kind: PluginRunKind,
        plugin_id: impl Into<String>,
        negotiated_api_major: u32,
        output_version: u32,
    ) -> Self {
        Self {
            kind,
            plugin_id: plugin_id.into(),
            negotiated_api_major,
            output_version,
            cache_signature: None,
            capabilities: Vec::new(),
            tool_versions: Vec::new(),
            args: Vec::new(),
            input_digest_sha256: None,
            output_digest_sha256: None,
            deterministic: true,
            non_determinism_reason: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunReport {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub collection: MetricsCollection,
    #[serde(default)]
    pub cache: CacheCounters,
    #[serde(default)]
    pub cache_hit_rate: BTreeMap<String, f64>,
    #[serde(default)]
    pub io: IoCounters,
    #[serde(default)]
    pub memory_estimate_bytes: MemoryEstimateBytes,
    #[serde(default)]
    pub pipeline: BTreeMap<String, u64>,
    #[serde(default)]
    pub timings_ms: StageTimingsMs,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuRunReport>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_process: Option<PostProcessRunReport>,

    /// Machine-readable plugin/adapters run manifests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugin_runs: Vec<PluginRunRecordV1>,

    /// Non-fatal warnings collected during the run (e.g. a failed straightening
    /// solve that was skipped instead of aborting the render).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn default_schema_version() -> u32 {
    1
}

impl RunReport {
    pub fn new() -> Self {
        Self {
            schema_version: 1,
            ..Default::default()
        }
    }

    pub fn refresh_cache_hit_rate(&mut self) {
        let mut keys: Vec<String> = self
            .cache
            .hits
            .keys()
            .chain(self.cache.misses.keys())
            .cloned()
            .collect();
        keys.sort();
        keys.dedup();

        self.cache_hit_rate.clear();
        for ns in keys {
            let hits = self.cache.hits.get(&ns).copied().unwrap_or(0);
            let misses = self.cache.misses.get(&ns).copied().unwrap_or(0);
            let total = hits.saturating_add(misses);
            let rate = if total == 0 {
                0.0
            } else {
                (hits as f64) / (total as f64)
            };
            self.cache_hit_rate.insert(ns, rate);
        }
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

impl Default for RunReport {
    fn default() -> Self {
        Self {
            schema_version: 1,
            started_at: None,
            finished_at: None,
            collection: MetricsCollection::default(),
            cache: CacheCounters::default(),
            cache_hit_rate: BTreeMap::new(),
            io: IoCounters::default(),
            memory_estimate_bytes: MemoryEstimateBytes::default(),
            pipeline: BTreeMap::new(),
            timings_ms: StageTimingsMs::default(),
            gpu: None,
            post_process: None,
            plugin_runs: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;

    #[test]
    fn plugin_run_record_roundtrips_and_is_deterministic_json() {
        let mut r = RunReport::new();
        r.plugin_runs.push({
            let mut pr = PluginRunRecordV1::new(PluginRunKind::BlendAdapter, "blend:mock-v1", 1, 7);
            pr.cache_signature = Some("blend:mock-v1;api_major=1;out_v=7".to_string());
            pr.capabilities = vec!["deterministic".to_string()];
            pr.tool_versions.push(ToolVersionRecordV1 {
                tool_id: "enblend".to_string(),
                executable: Some("/usr/bin/enblend".to_string()),
                reported_version: Some("enblend 4.2".to_string()),
                pinned_version: Some("4.2".to_string()),
                verified: true,
            });
            pr.args = vec!["--version".to_string()];
            pr.input_digest_sha256 = Some("deadbeef".to_string());
            pr.output_digest_sha256 = Some("cafebabe".to_string());
            pr
        });

        let s1 = serde_json::to_string_pretty(&r).unwrap();
        let rt: RunReport = serde_json::from_str(&s1).unwrap();
        assert_eq!(rt.plugin_runs.len(), 1);
        let s2 = serde_json::to_string_pretty(&rt).unwrap();
        assert_eq!(s1, s2);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunComparison {
    pub baseline_total_ms: u64,
    pub candidate_total_ms: u64,
    pub delta_total_ms: i64,
    pub stage_delta_ms: BTreeMap<String, i64>,
    pub cache_hit_rate_delta: BTreeMap<String, f64>,
    pub io_read_bytes_delta: BTreeMap<String, i64>,
    pub io_write_bytes_delta: BTreeMap<String, i64>,
    pub memory_delta_bytes: MemoryEstimateDeltaBytes,
}

// ---
// Sequence drift reporting

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SequencePoseDeltaV1 {
    pub image_idx: u32,
    /// Rotation delta in degrees (geodesic angle).
    pub rotation_angle_deg: f64,
    /// Optional translation delta (Euclidean norm) when both translations are present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_delta: Option<f64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SequencePairsDeltaV1 {
    #[serde(default)]
    pub reference_pairs: u32,
    #[serde(default)]
    pub current_pairs: u32,
    #[serde(default)]
    pub missing_pairs: u32,
    #[serde(default)]
    pub new_pairs: u32,
    /// Deterministically sorted sample list of missing pairs.
    #[serde(default)]
    pub missing_pairs_sample: Vec<(u32, u32)>,
    /// Deterministically sorted sample list of new pairs.
    #[serde(default)]
    pub new_pairs_sample: Vec<(u32, u32)>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SequenceDriftReportV1 {
    #[serde(default = "default_sequence_drift_report_version")]
    pub version: u32,
    #[serde(default)]
    pub created_at: Option<String>,

    #[serde(default)]
    pub num_images: u32,

    #[serde(default)]
    pub mean_reprojection_error_px: f64,

    /// Optional reference reprojection error captured when the alignment lock was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_mean_reprojection_error_px: Option<f64>,

    /// Optional delta vs reference reprojection error (current - reference).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_mean_reprojection_error_px: Option<f64>,
    #[serde(default)]
    pub converged: bool,
    #[serde(default)]
    pub iterations: u32,

    #[serde(default)]
    pub pose_deltas: Vec<SequencePoseDeltaV1>,
    #[serde(default)]
    pub max_rotation_angle_deg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_translation_delta: Option<f64>,

    #[serde(default)]
    pub pairs: SequencePairsDeltaV1,
}

fn default_sequence_drift_report_version() -> u32 {
    1
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct MemoryEstimateDeltaBytes {
    pub decoded_inputs: i64,
    pub output_buffers: i64,
    pub estimated_peak_working_set: i64,
}

fn map_i64_delta(a: &BTreeMap<String, u64>, b: &BTreeMap<String, u64>) -> BTreeMap<String, i64> {
    let mut keys: Vec<String> = a.keys().chain(b.keys()).cloned().collect();
    keys.sort();
    keys.dedup();

    let mut out = BTreeMap::new();
    for k in keys {
        let av = a.get(&k).copied().unwrap_or(0) as i128;
        let bv = b.get(&k).copied().unwrap_or(0) as i128;
        let d = bv - av;
        if d != 0 {
            out.insert(k, d as i64);
        }
    }
    out
}

fn map_f64_delta(a: &BTreeMap<String, f64>, b: &BTreeMap<String, f64>) -> BTreeMap<String, f64> {
    let mut keys: Vec<String> = a.keys().chain(b.keys()).cloned().collect();
    keys.sort();
    keys.dedup();

    let mut out = BTreeMap::new();
    for k in keys {
        let av = a.get(&k).copied().unwrap_or(0.0);
        let bv = b.get(&k).copied().unwrap_or(0.0);
        let d = bv - av;
        if d.abs() > f64::EPSILON {
            out.insert(k, d);
        }
    }
    out
}

pub fn compare_runs(baseline: &RunReport, candidate: &RunReport) -> RunComparison {
    let baseline_total_ms = baseline
        .timings_ms
        .stages
        .get("total_ms")
        .copied()
        .unwrap_or(0);
    let candidate_total_ms = candidate
        .timings_ms
        .stages
        .get("total_ms")
        .copied()
        .unwrap_or(0);
    RunComparison {
        baseline_total_ms,
        candidate_total_ms,
        delta_total_ms: candidate_total_ms as i64 - baseline_total_ms as i64,
        stage_delta_ms: map_i64_delta(&baseline.timings_ms.stages, &candidate.timings_ms.stages),
        cache_hit_rate_delta: map_f64_delta(&baseline.cache_hit_rate, &candidate.cache_hit_rate),
        io_read_bytes_delta: map_i64_delta(&baseline.io.read_bytes, &candidate.io.read_bytes),
        io_write_bytes_delta: map_i64_delta(&baseline.io.write_bytes, &candidate.io.write_bytes),
        memory_delta_bytes: MemoryEstimateDeltaBytes {
            decoded_inputs: candidate.memory_estimate_bytes.decoded_inputs as i64
                - baseline.memory_estimate_bytes.decoded_inputs as i64,
            output_buffers: candidate.memory_estimate_bytes.output_buffers as i64
                - baseline.memory_estimate_bytes.output_buffers as i64,
            estimated_peak_working_set: candidate.memory_estimate_bytes.estimated_peak_working_set
                as i64
                - baseline.memory_estimate_bytes.estimated_peak_working_set as i64,
        },
    }
}

#[derive(Debug)]
pub enum RunStoreError {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for RunStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::Json(e) => write!(f, "json error: {e}"),
        }
    }
}

impl std::error::Error for RunStoreError {}

impl From<std::io::Error> for RunStoreError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for RunStoreError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

#[derive(Debug, Clone)]
pub struct RunReportStore {
    root: PathBuf,
    tmp_counter: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl RunReportStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            tmp_counter: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn report_path(&self, run_id: &str) -> PathBuf {
        self.root.join(format!("{run_id}.json"))
    }

    pub fn save(&self, run_id: &str, report: &RunReport) -> Result<PathBuf, RunStoreError> {
        use std::io::Write as _;
        std::fs::create_dir_all(&self.root)?;
        let path = self.report_path(run_id);
        // Write-temp-then-rename so a crash mid-write can never leave a
        // truncated report.json behind.
        let tmp = path.with_extension(format!(
            "json.{}.{}.tmp",
            std::process::id(),
            self.tmp_counter
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(serde_json::to_vec_pretty(report)?.as_slice())?;
            f.sync_all().ok();
        }
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    pub fn load(&self, run_id: &str) -> Result<RunReport, RunStoreError> {
        let path = self.report_path(run_id);
        let bytes = std::fs::read(path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn compare(
        &self,
        baseline_run_id: &str,
        candidate_run_id: &str,
    ) -> Result<RunComparison, RunStoreError> {
        let baseline = self.load(baseline_run_id)?;
        let candidate = self.load(candidate_run_id)?;
        Ok(compare_runs(&baseline, &candidate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hit_rate_is_derived_deterministically() {
        let mut report = RunReport::new();
        report.cache.hits.insert("obs".into(), 3);
        report.cache.misses.insert("obs".into(), 1);
        report.cache.hits.insert("seam".into(), 1);
        report.cache.misses.insert("seam".into(), 3);
        report.refresh_cache_hit_rate();
        assert_eq!(report.cache_hit_rate.get("obs").copied(), Some(0.75));
        assert_eq!(report.cache_hit_rate.get("seam").copied(), Some(0.25));
    }

    #[test]
    fn compare_runs_reports_stage_and_memory_deltas() {
        let mut a = RunReport::new();
        let mut b = RunReport::new();
        a.timings_ms.set("total_ms", 100);
        b.timings_ms.set("total_ms", 80);
        a.timings_ms.set("render_preview_ms", 40);
        b.timings_ms.set("render_preview_ms", 20);
        a.cache_hit_rate.insert("preview".into(), 0.4);
        b.cache_hit_rate.insert("preview".into(), 0.7);
        a.memory_estimate_bytes.estimated_peak_working_set = 1000;
        b.memory_estimate_bytes.estimated_peak_working_set = 700;

        let cmp = compare_runs(&a, &b);
        assert_eq!(cmp.delta_total_ms, -20);
        assert_eq!(
            cmp.stage_delta_ms.get("render_preview_ms").copied(),
            Some(-20)
        );
        let delta = cmp
            .cache_hit_rate_delta
            .get("preview")
            .copied()
            .unwrap_or(0.0);
        assert!((delta - 0.3).abs() < 1e-9, "delta={delta}");
        assert_eq!(cmp.memory_delta_bytes.estimated_peak_working_set, -300);
    }

    #[test]
    fn run_report_store_roundtrips_and_compares() {
        let dir = tempfile::tempdir().unwrap();
        let store = RunReportStore::new(dir.path().to_path_buf());
        let mut a = RunReport::new();
        a.timings_ms.set("total_ms", 10);
        let mut b = RunReport::new();
        b.timings_ms.set("total_ms", 12);

        store.save("a", &a).unwrap();
        store.save("b", &b).unwrap();
        let loaded = store.load("a").unwrap();
        assert_eq!(loaded.timings_ms.stages.get("total_ms").copied(), Some(10));

        let cmp = store.compare("a", "b").unwrap();
        assert_eq!(cmp.delta_total_ms, 2);
    }

    #[test]
    fn run_report_schema_snapshot_is_stable() {
        let mut report = RunReport::new();
        report.started_at = Some("2026-01-01T00:00:00Z".into());
        report.finished_at = Some("2026-01-01T00:00:02Z".into());
        report.cache.hits.insert("obs".into(), 1);
        report.cache.misses.insert("obs".into(), 1);
        report.cache.stores.insert("preview".into(), 1);
        report.refresh_cache_hit_rate();
        report.io.read_bytes.insert("obs".into(), 4096);
        report.io.write_bytes.insert("preview".into(), 8192);
        report.memory_estimate_bytes.decoded_inputs = 16384;
        report.memory_estimate_bytes.output_buffers = 4096;
        report.memory_estimate_bytes.estimated_peak_working_set = 20480;
        report.pipeline.insert("computed:ba:v2".into(), 1);
        report.timings_ms.set("total_ms", 2);

        let got = report.to_json_pretty().unwrap();
        let expected = r#"{
  "schema_version": 1,
  "started_at": "2026-01-01T00:00:00Z",
  "finished_at": "2026-01-01T00:00:02Z",
  "collection": {
    "enabled": true
  },
  "cache": {
    "hits": {
      "obs": 1
    },
    "misses": {
      "obs": 1
    },
    "stores": {
      "preview": 1
    }
  },
  "cache_hit_rate": {
    "obs": 0.5
  },
  "io": {
    "read_bytes": {
      "obs": 4096
    },
    "write_bytes": {
      "preview": 8192
    }
  },
  "memory_estimate_bytes": {
    "decoded_inputs": 16384,
    "output_buffers": 4096,
    "estimated_peak_working_set": 20480
  },
  "pipeline": {
    "computed:ba:v2": 1
  },
  "timings_ms": {
    "stages": {
      "total_ms": 2
    }
  }
}"#;
        assert_eq!(got, expected);
    }

    #[test]
    fn gpu_stage_reports_are_additive_and_omit_absent_stages() {
        // A report that only ever carried warp telemetry (the pre-ADR-0029
        // shape) must serialize without the new stage keys, and a report
        // with stage telemetry must round-trip through the same type.
        let mut warp_only = RunReport::new();
        warp_only.gpu = Some(GpuRunReport {
            warp_sampling: Some(GpuWarpSamplingReport {
                requested: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        let json = warp_only.to_json_pretty().unwrap();
        assert!(json.contains("warp_sampling"));
        assert!(!json.contains("\"blend\""));
        assert!(!json.contains("\"fill\""));
        assert!(!json.contains("\"tonemap\""));
        assert!(!json.contains("\"dither\""));
        assert!(!json.contains("\"fused\""));

        // Old readers (pre-stage fields) load new reports: serde ignores the
        // unknown keys, and the reverse direction defaults them to None.
        let rt: RunReport = serde_json::from_str(&json).unwrap();
        let gpu = rt.gpu.as_ref().unwrap();
        assert!(gpu.warp_sampling.as_ref().unwrap().requested);
        assert!(gpu.blend.is_none());

        let mut staged = RunReport::new();
        staged.gpu = Some(GpuRunReport {
            blend: Some(GpuStageReport {
                requested: true,
                supported: true,
                enabled: true,
                used: true,
                tiles_gpu: 12,
                tiles_cpu: 1,
                fallback_reason: None,
                multiband_levels: Some(5),
                max_work_tile: Some((64, 32)),
                ..Default::default()
            }),
            dither: Some(GpuStageReport {
                requested: true,
                supported: false,
                used: false,
                fallback_reason: Some(
                    "gpu dither unsupported: dither mode is not OrderedBayer8".to_string(),
                ),
                ..Default::default()
            }),
            ..Default::default()
        });
        let json = staged.to_json_pretty().unwrap();
        assert!(json.contains("\"blend\""));
        assert!(json.contains("\"dither\""));
        assert!(json.contains("multiband_levels"));
        assert!(!json.contains("\"fill\""));
        assert!(!json.contains("\"tonemap\""));
        // fused=false on both stages is omitted (skip_serializing_if), and
        // the fused slot is absent — the JSON carries no fused key at all.
        assert!(!json.contains("\"fused\""));
        let rt: RunReport = serde_json::from_str(&json).unwrap();
        let gpu = rt.gpu.as_ref().unwrap();
        let blend = gpu.blend.as_ref().unwrap();
        assert!(blend.used);
        assert_eq!(blend.tiles_gpu, 12);
        assert_eq!(blend.multiband_levels, Some(5));
        assert_eq!(blend.max_work_tile, Some((64, 32)));
        let dither = gpu.dither.as_ref().unwrap();
        assert!(!dither.used);
        assert!(dither.fallback_reason.is_some());
        assert!(gpu.fill.is_none());
    }

    #[test]
    fn fused_stage_slot_roundtrips_and_pre_fused_reports_load_clean() {
        // ADR-0031 (addendum 2026-10-15): the dedicated fused slot — the
        // default render's encode stage, where no separable tonemap/dither
        // stage exists to carry the marker. The slot serializes when
        // present and round-trips through the same type.
        let mut fused = RunReport::new();
        fused.gpu = Some(GpuRunReport {
            fused: Some(GpuStageReport {
                requested: true,
                supported: true,
                enabled: true,
                used: true,
                fused: true,
                tiles_gpu: 4,
                tiles_cpu: 0,
                ..Default::default()
            }),
            ..Default::default()
        });
        let json = fused.to_json_pretty().unwrap();
        assert!(json.contains("\"fused\""));
        let rt: RunReport = serde_json::from_str(&json).unwrap();
        let gpu = rt.gpu.as_ref().unwrap();
        let slot = gpu.fused.as_ref().expect("fused slot survives round-trip");
        assert!(slot.requested);
        assert!(slot.used);
        assert!(slot.fused, "the dedicated slot is definitionally fused");
        assert_eq!(slot.tiles_gpu, 4);
        assert!(gpu.warp_sampling.is_none());

        // A pre-fused report (written before the ADR-0031 addendum landed
        // the slot) loads clean: the slot defaults to None and the
        // per-stage marker defaults to false.
        let pre_fused = r#"{
  "gpu": {
    "warp_sampling": { "requested": true, "used": true },
    "dither": {
      "requested": true,
      "supported": true,
      "enabled": true,
      "used": true,
      "tiles_gpu": 3
    }
  }
}"#;
        let rt: RunReport = serde_json::from_str(pre_fused).unwrap();
        let gpu = rt.gpu.as_ref().unwrap();
        assert!(gpu.warp_sampling.as_ref().unwrap().used);
        assert!(gpu.fused.is_none());
        let dither = gpu.dither.as_ref().unwrap();
        assert!(dither.used);
        assert!(!dither.fused);

        // The per-stage `fused` marker rides along on a separable slot when
        // the diagnostics recorded it (that stage's work ran inside the
        // fused kernel instead of its own separable kernel).
        let marked = r#"{
  "gpu": {
    "tonemap": {
      "requested": true,
      "supported": true,
      "enabled": true,
      "used": true,
      "tiles_gpu": 9,
      "fused": true
    }
  }
}"#;
        let rt: RunReport = serde_json::from_str(marked).unwrap();
        let tonemap = rt
            .gpu
            .as_ref()
            .unwrap()
            .tonemap
            .as_ref()
            .expect("tonemap slot survives round-trip");
        assert!(tonemap.used);
        assert!(tonemap.fused);
        assert_eq!(tonemap.tiles_gpu, 9);
    }
}
