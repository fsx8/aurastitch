//! HDR (High Dynamic Range) image merging and exposure fusion support.

use anyhow::Context as _;
use image::{DynamicImage, GenericImageView, ImageBuffer, Rgb};
use nalgebra::{DMatrix, DVector};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use std::path::PathBuf;

use crate::color::InputDecodePolicy;

/// Supported HDR workflows.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HdrWorkflow {
    #[default]
    None,
    /// Merge bracketed exposures into a high-bit-depth radiance map (float).
    MergeToHdr,
    /// Blend bracketed LDR exposures directly into a natural-looking result.
    ExposureFusion,
}

/// How HDR blend planes are combined into the merged output
/// (the blend-then-merge workflow).
///
/// In our shape this is an additive output mode on the blend-planes feature
/// (`photometric.hdr_merge_using`, `Option`-wrapped in the project schema):
/// `None` keeps planes as output-only artifacts, `Some(_)` activates the
/// blend-then-merge main-output consumption.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HdrMergeUsing {
    /// True HDR: per-pixel radiance-weighted merge of the planes into a
    /// scene-linear radiance map ([`merge_planes_to_radiance`]); tone
    /// mapping applies as the view transform at output time.
    #[default]
    TrueHdr,
    /// Mertens exposure fusion across the planes (directly LDR).
    ExposureFusion,
}

pub const RESPONSE_CURVE_VERSION: u32 = 1;
pub const RESPONSE_CURVE_SAMPLE_COUNT: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResponseCurveSelectionV1 {
    Linear,
    #[default]
    Auto,
    Explicit {
        asset_id: String,
    },
}

impl ResponseCurveSelectionV1 {
    pub fn explicit_asset_id(&self) -> Option<&str> {
        match self {
            Self::Explicit { asset_id } if !asset_id.trim().is_empty() => Some(asset_id.as_str()),
            _ => None,
        }
    }

    pub fn is_explicit(&self) -> bool {
        self.explicit_asset_id().is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResponseCurveSourceKindV1 {
    #[default]
    Manual,
    EstimatedBracketSet,
    TemplateImport,
    /// Fitted jointly from overlapping images by the EMoR photometric
    /// solve (`photometric.response = "emor"`).
    FittedEmor,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ResponseCurveProvenanceV1 {
    #[serde(default)]
    pub source_kind: ResponseCurveSourceKindV1,
    #[serde(default)]
    pub source_label: Option<String>,
    #[serde(default)]
    pub tool_version: String,
    #[serde(default)]
    pub content_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "channels", rename_all = "snake_case")]
pub enum ResponseCurveChannelsV1 {
    Mono {
        samples: Vec<f32>,
    },
    Rgb {
        red: Vec<f32>,
        green: Vec<f32>,
        blue: Vec<f32>,
    },
}

impl Default for ResponseCurveChannelsV1 {
    fn default() -> Self {
        Self::Mono {
            samples: identity_response_curve_samples(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponseCurveAssetV1 {
    pub version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub camera_model_key: Option<String>,
    #[serde(default)]
    pub channels: ResponseCurveChannelsV1,
    #[serde(default)]
    pub provenance: ResponseCurveProvenanceV1,
}

impl ResponseCurveAssetV1 {
    pub fn identity(id: impl Into<String>, name: impl Into<String>) -> Self {
        let mut asset = Self {
            version: RESPONSE_CURVE_VERSION,
            id: id.into(),
            name: name.into(),
            camera_model_key: None,
            channels: ResponseCurveChannelsV1::default(),
            provenance: ResponseCurveProvenanceV1::default(),
        };
        asset.refresh_content_hash();
        asset
    }

    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != RESPONSE_CURVE_VERSION {
            anyhow::bail!(
                "unsupported response curve version {} (expected {})",
                self.version,
                RESPONSE_CURVE_VERSION
            );
        }
        if self.id.trim().is_empty() {
            anyhow::bail!("response curve id must be non-empty");
        }
        if self.name.trim().is_empty() {
            anyhow::bail!("response curve name must be non-empty");
        }
        match &self.channels {
            ResponseCurveChannelsV1::Mono { samples } => {
                validate_response_curve_samples(samples, "channels.mono")?
            }
            ResponseCurveChannelsV1::Rgb { red, green, blue } => {
                validate_response_curve_samples(red, "channels.rgb.red")?;
                validate_response_curve_samples(green, "channels.rgb.green")?;
                validate_response_curve_samples(blue, "channels.rgb.blue")?;
            }
        }
        let expected_hash = self.payload_hash()?;
        if !self.provenance.content_hash.is_empty() && self.provenance.content_hash != expected_hash
        {
            anyhow::bail!("response curve provenance.content_hash does not match payload hash");
        }
        Ok(())
    }

    pub fn payload_hash(&self) -> anyhow::Result<String> {
        #[derive(Serialize)]
        struct Payload<'a> {
            camera_model_key: &'a Option<String>,
            channels: &'a ResponseCurveChannelsV1,
        }

        let payload = Payload {
            camera_model_key: &self.camera_model_key,
            channels: &self.channels,
        };
        let bytes = serde_json::to_vec(&payload).context("serialize response curve payload")?;
        let mut hash = sha2::Sha256::new();
        hash.update(&bytes);
        Ok(hex::encode(hash.finalize()))
    }

    pub fn refresh_content_hash(&mut self) {
        if let Ok(hash) = self.payload_hash() {
            self.provenance.content_hash = hash;
        }
    }

    pub fn evaluate_rgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        [
            self.evaluate_channel(0, rgb[0]),
            self.evaluate_channel(1, rgb[1]),
            self.evaluate_channel(2, rgb[2]),
        ]
    }

    pub fn evaluate_channel(&self, channel: usize, sample: f32) -> f32 {
        let samples = match &self.channels {
            ResponseCurveChannelsV1::Mono { samples } => samples.as_slice(),
            ResponseCurveChannelsV1::Rgb { red, green, blue } => match channel {
                0 => red.as_slice(),
                1 => green.as_slice(),
                _ => blue.as_slice(),
            },
        };
        sample_response_curve(samples, sample)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponseCurveQualityMetricsV1 {
    pub coverage: f32,
    pub residual_mean: f32,
    pub residual_p95: f32,
    pub sample_count: u32,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponseCurveEstimateV1 {
    pub asset: ResponseCurveAssetV1,
    pub metrics: ResponseCurveQualityMetricsV1,
}

fn identity_response_curve_samples() -> Vec<f32> {
    (0..RESPONSE_CURVE_SAMPLE_COUNT)
        .map(|idx| idx as f32 / (RESPONSE_CURVE_SAMPLE_COUNT as f32 - 1.0))
        .collect()
}

fn validate_response_curve_samples(samples: &[f32], label: &str) -> anyhow::Result<()> {
    if samples.len() != RESPONSE_CURVE_SAMPLE_COUNT {
        anyhow::bail!(
            "{label} must contain exactly {} samples",
            RESPONSE_CURVE_SAMPLE_COUNT
        );
    }
    let mut prev = -1.0f32;
    for (idx, &sample) in samples.iter().enumerate() {
        if !sample.is_finite() {
            anyhow::bail!("{label}[{idx}] must be finite");
        }
        if !(0.0..=1.0).contains(&sample) {
            anyhow::bail!("{label}[{idx}] must be within [0,1]");
        }
        if sample + 1e-6 < prev {
            anyhow::bail!("{label} must be monotonic non-decreasing");
        }
        prev = sample;
    }
    if samples[0].abs() > 1e-6 {
        anyhow::bail!("{label}[0] must equal 0");
    }
    if (samples[samples.len() - 1] - 1.0).abs() > 1e-4 {
        anyhow::bail!("{label}[last] must equal 1");
    }
    Ok(())
}

fn sample_response_curve(samples: &[f32], sample: f32) -> f32 {
    let t = sample.clamp(0.0, 1.0) * (samples.len() as f32 - 1.0);
    let lo = t.floor() as usize;
    let hi = t.ceil() as usize;
    if lo == hi {
        return samples[lo];
    }
    let frac = t - lo as f32;
    samples[lo] * (1.0 - frac) + samples[hi] * frac
}

fn raw_u16_to_unit(v: u16) -> f32 {
    v as f32 / 65535.0
}

fn decode_u16_with_curve(
    v: u16,
    channel: usize,
    decode: InputDecodePolicy,
    response_curve: Option<&ResponseCurveAssetV1>,
) -> f32 {
    if let Some(curve) = response_curve {
        curve.evaluate_channel(channel, raw_u16_to_unit(v))
    } else {
        decode_u16_to_linear(v, decode)
    }
}

fn decode_f32_with_curve(
    v: f32,
    channel: usize,
    response_curve: Option<&ResponseCurveAssetV1>,
) -> f32 {
    if let Some(curve) = response_curve {
        curve.evaluate_channel(channel, v)
    } else {
        v
    }
}

fn observed_luma_buffers(images: &[DynamicImage]) -> Vec<Vec<f32>> {
    images
        .iter()
        .map(|img| match img {
            DynamicImage::ImageRgb32F(rgb32f) => rgb32f
                .pixels()
                .map(|p| ((p[0] + p[1] + p[2]) / 3.0).clamp(0.0, 1.0))
                .collect(),
            DynamicImage::ImageRgba32F(rgba32f) => rgba32f
                .pixels()
                .map(|p| ((p[0] + p[1] + p[2]) / 3.0).clamp(0.0, 1.0))
                .collect(),
            _ => img
                .to_rgb16()
                .pixels()
                .map(|p| raw_u16_to_unit(((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as u16))
                .collect(),
        })
        .collect()
}

fn response_curve_weight(z: usize) -> f64 {
    let z = z as f64 / (RESPONSE_CURVE_SAMPLE_COUNT as f64 - 1.0);
    let w = 1.0 - 2.0 * (z - 0.5).abs();
    w.max(0.0)
}

fn identity_response_curve_asset_for_estimate(
    camera_model_key: Option<&str>,
    source_label: Option<&str>,
    tool_version: &str,
    warnings: Vec<String>,
    coverage: f32,
    sample_count: u32,
) -> ResponseCurveEstimateV1 {
    let mut asset = ResponseCurveAssetV1::identity(
        format!(
            "response-curve::{}::identity",
            camera_model_key.unwrap_or("unknown")
        ),
        format!(
            "{} response curve (identity)",
            camera_model_key.unwrap_or("Unknown camera")
        ),
    );
    asset.camera_model_key = camera_model_key.map(|s| s.to_string());
    asset.provenance.source_kind = ResponseCurveSourceKindV1::EstimatedBracketSet;
    asset.provenance.source_label = source_label.map(|s| s.to_string());
    asset.provenance.tool_version = tool_version.to_string();
    asset.refresh_content_hash();
    ResponseCurveEstimateV1 {
        asset,
        metrics: ResponseCurveQualityMetricsV1 {
            coverage,
            residual_mean: 0.0,
            residual_p95: 0.0,
            sample_count,
            warnings,
        },
    }
}

pub fn estimate_response_curve_from_bracketed_set(
    images: &[DynamicImage],
    exposure_values: &[f32],
    camera_model_key: Option<&str>,
    source_label: Option<&str>,
    tool_version: &str,
) -> Result<ResponseCurveEstimateV1, crate::Error> {
    if images.is_empty() {
        return Err(crate::Error::InvalidHdrBracket {
            message: "no images".to_string(),
        });
    }
    if images.len() != exposure_values.len() {
        return Err(crate::Error::InvalidHdrBracket {
            message: format!(
                "exposure_values len {} does not match images len {}",
                exposure_values.len(),
                images.len()
            ),
        });
    }
    let (w, h) = images[0].dimensions();
    for (idx, img) in images.iter().enumerate() {
        let (iw, ih) = img.dimensions();
        if iw != w || ih != h {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!(
                    "image dimensions mismatch at index {idx}: {iw}x{ih} expected {w}x{h}"
                ),
            });
        }
    }
    for (i, &ev) in exposure_values.iter().enumerate() {
        if !ev.is_finite() || ev <= 0.0 {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!("invalid exposure_values[{i}]={ev} (must be finite and > 0)"),
            });
        }
    }

    let exposure_span = exposure_values
        .iter()
        .copied()
        .fold((f32::INFINITY, 0.0f32), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        });
    let mut warnings = Vec::new();
    if exposure_span.1 / exposure_span.0.max(1e-6) < 1.5 {
        warnings.push("exposure span is too small for a reliable curve estimate".to_string());
    }

    let observed = observed_luma_buffers(images);
    let pixel_count = (w as usize) * (h as usize);
    let target_samples = pixel_count.clamp(1, 512);
    let step = pixel_count.div_ceil(target_samples).max(1);
    let sample_indices: Vec<usize> = (0..pixel_count)
        .step_by(step)
        .take(target_samples)
        .collect();
    let sample_count = sample_indices.len() as u32;

    let bins = RESPONSE_CURVE_SAMPLE_COUNT;
    let cols = bins + sample_indices.len();
    let max_rows = sample_indices.len() * images.len() + (bins - 2) + 1;
    let mut a = DMatrix::<f64>::zeros(max_rows, cols);
    let mut b = DVector::<f64>::zeros(max_rows);
    let mut histogram = vec![0usize; bins];
    let mut row = 0usize;
    let mut observations = Vec::new();

    for (sample_idx, &pixel_idx) in sample_indices.iter().enumerate() {
        for (image_idx, &ev) in exposure_values.iter().enumerate() {
            let z = (observed[image_idx][pixel_idx] * (bins as f32 - 1.0))
                .round()
                .clamp(0.0, bins as f32 - 1.0) as usize;
            let weight = response_curve_weight(z);
            if weight <= 0.0 {
                continue;
            }
            a[(row, z)] = weight;
            a[(row, bins + sample_idx)] = -weight;
            b[row] = weight * (ev as f64).ln();
            histogram[z] += 1;
            observations.push((z, sample_idx, (ev as f64).ln(), weight));
            row += 1;
        }
    }

    let coverage = histogram.iter().filter(|&&count| count > 0).count() as f32 / bins as f32;
    if coverage < 0.35 {
        warnings.push(format!(
            "curve coverage is low ({coverage:.3}); falling back to identity"
        ));
    }
    if observations.len() < 24 {
        warnings.push("insufficient bracket samples for a stable curve estimate".to_string());
    }
    if !warnings.is_empty() && (coverage < 0.35 || observations.len() < 24) {
        return Ok(identity_response_curve_asset_for_estimate(
            camera_model_key,
            source_label,
            tool_version,
            warnings,
            coverage,
            sample_count,
        ));
    }

    let lambda = 25.0f64;
    for z in 1..(bins - 1) {
        let smooth_weight = lambda * response_curve_weight(z).max(0.05);
        a[(row, z - 1)] = smooth_weight;
        a[(row, z)] = -2.0 * smooth_weight;
        a[(row, z + 1)] = smooth_weight;
        row += 1;
    }
    let anchor = bins / 2;
    a[(row, anchor)] = 1.0;
    b[row] = 0.0;
    row += 1;

    let a = a.rows(0, row).into_owned();
    let b = b.rows(0, row).into_owned();
    let svd = a.svd(true, true);
    let solved = svd
        .solve(&b, 1e-8)
        .map_err(|_| crate::Error::InvalidHdrBracket {
            message: "response curve estimation solve failed".to_string(),
        })?;

    let g: Vec<f64> = (0..bins).map(|idx| solved[idx]).collect();
    let ln_e: Vec<f64> = (0..sample_indices.len())
        .map(|idx| solved[bins + idx])
        .collect();

    let mut residuals: Vec<f32> = observations
        .iter()
        .map(|(z, sample_idx, ln_ev, _weight)| (g[*z] - ln_e[*sample_idx] - ln_ev).abs() as f32)
        .collect();
    residuals.sort_by(|a, b| a.total_cmp(b));
    let residual_mean = if residuals.is_empty() {
        0.0
    } else {
        residuals.iter().sum::<f32>() / residuals.len() as f32
    };
    let residual_p95 = if residuals.is_empty() {
        0.0
    } else {
        let idx = ((residuals.len() - 1) as f32 * 0.95).round() as usize;
        residuals[idx]
    };
    if residual_mean > 0.2 {
        warnings.push(format!(
            "curve residual is high ({residual_mean:.3}); results may be unstable"
        ));
    }

    let mut samples: Vec<f32> = g
        .iter()
        .map(|&v| if v.is_finite() { v.exp() as f32 } else { 0.0 })
        .collect();
    let max_sample = samples.iter().copied().fold(0.0f32, f32::max).max(1e-6);
    for sample in &mut samples {
        *sample = (*sample / max_sample).clamp(0.0, 1.0);
    }
    samples[0] = 0.0;
    for idx in 1..samples.len() {
        if samples[idx] < samples[idx - 1] {
            samples[idx] = samples[idx - 1];
        }
    }
    let last_idx = samples.len() - 1;
    samples[last_idx] = 1.0;

    let mut asset = ResponseCurveAssetV1 {
        version: RESPONSE_CURVE_VERSION,
        id: String::new(),
        name: format!(
            "{} response curve",
            camera_model_key.unwrap_or("Estimated camera")
        ),
        camera_model_key: camera_model_key.map(|s| s.to_string()),
        channels: ResponseCurveChannelsV1::Mono { samples },
        provenance: ResponseCurveProvenanceV1 {
            source_kind: ResponseCurveSourceKindV1::EstimatedBracketSet,
            source_label: source_label.map(|s| s.to_string()),
            tool_version: tool_version.to_string(),
            content_hash: String::new(),
        },
    };
    asset.refresh_content_hash();
    asset.id = format!(
        "response-curve::{}::{}",
        camera_model_key.unwrap_or("unknown"),
        &asset.provenance.content_hash[..12]
    );

    Ok(ResponseCurveEstimateV1 {
        asset,
        metrics: ResponseCurveQualityMetricsV1 {
            coverage,
            residual_mean,
            residual_p95,
            sample_count,
            warnings,
        },
    })
}

/// Tone-mapper operator selection.
///
/// The operator picks the core HDR compression curve that runs after the
/// exposure stage and before the shared contrast/saturation/gamma finishing
/// stages in [`apply_tonemap_to_pixel_with_mode`]. `ExposureOnly` previews are
/// unaffected by the operator (they stop after the exposure stage).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToneMapOperator {
    /// Historical fixed pipeline: per-channel Reinhard-like `x / (1 + x)`.
    ///
    /// This is the default so existing serialized `ToneMapParams` (which have
    /// no `operator` field) keep meaning exactly what they meant before the
    /// operator selection existed; renders are pixel-identical to those builds.
    #[default]
    Classic,
    /// Extended Reinhard (per-channel) with an adjustable white-point
    /// shoulder: `x * (1 + x / white^2) / (1 + x)`; the scene-linear value
    /// `white` maps to exactly display 1.0. As `white` grows the curve
    /// approaches [`ToneMapOperator::Classic`]; values above `white` may
    /// exceed 1.0 and are handled by the downstream clamps.
    ExtendedReinhard,
    /// Hable (Uncharted 2) filmic rational spline with the published
    /// constants, normalized so its linear white point (11.2) maps to 1.0.
    ///
    /// Chosen over the ACES-fitted curves because Hable's constants are a
    /// single published set, while the common "ACES fit" comes in several
    /// versions (Narkowicz approximation vs the Hill fits) with different
    /// constants and white points; Hable is also exactly C1-continuous with a
    /// controllable shoulder.
    FilmicHable,
}

/// Tone mapping parameters for converting HDR radiance to LDR displayable images.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToneMapParams {
    #[serde(default = "default_tm_exposure")]
    pub exposure: f32,
    #[serde(default = "default_tm_contrast")]
    pub contrast: f32,
    #[serde(default = "default_tm_saturation")]
    pub saturation: f32,
    #[serde(default = "default_tm_gamma")]
    pub gamma: f32,
    /// Core compression-curve operator. Defaults to the historical
    /// [`ToneMapOperator::Classic`] pipeline for byte-identical behavior.
    #[serde(default)]
    pub operator: ToneMapOperator,
    /// White-point shoulder for [`ToneMapOperator::ExtendedReinhard`]: the
    /// scene-linear input value that maps to display 1.0. Unused by the other
    /// operators.
    #[serde(default = "default_tm_white_point")]
    pub white_point: f32,
}

impl ToneMapParams {
    /// Exposure (in EV/stops) applied as `2^exposure`.
    pub const EXPOSURE_MIN: f32 = -10.0;
    pub const EXPOSURE_MAX: f32 = 10.0;

    /// Contrast exponent for the simple S-curve (1.0 = identity).
    pub const CONTRAST_MIN: f32 = 0.1;
    pub const CONTRAST_MAX: f32 = 4.0;

    /// Saturation multiplier around luma (1.0 = identity).
    pub const SATURATION_MIN: f32 = 0.0;
    pub const SATURATION_MAX: f32 = 4.0;

    /// Display gamma control (2.2 = identity in this implementation).
    pub const GAMMA_MIN: f32 = 0.5;
    pub const GAMMA_MAX: f32 = 4.0;

    /// White-point shoulder range for [`ToneMapOperator::ExtendedReinhard`].
    pub const WHITE_POINT_MIN: f32 = 0.1;
    pub const WHITE_POINT_MAX: f32 = 100.0;

    /// Clamp all controls into a safe, documented range and replace non-finite values.
    ///
    /// This is intended to be applied at parameter ingestion time (project load / UI edit),
    /// not per-pixel.
    pub fn sanitized(&self) -> Self {
        fn sane(v: f32, default: f32, min: f32, max: f32) -> f32 {
            if !v.is_finite() {
                return default;
            }
            v.clamp(min, max)
        }

        Self {
            exposure: sane(
                self.exposure,
                default_tm_exposure(),
                Self::EXPOSURE_MIN,
                Self::EXPOSURE_MAX,
            ),
            contrast: sane(
                self.contrast,
                default_tm_contrast(),
                Self::CONTRAST_MIN,
                Self::CONTRAST_MAX,
            ),
            saturation: sane(
                self.saturation,
                default_tm_saturation(),
                Self::SATURATION_MIN,
                Self::SATURATION_MAX,
            ),
            gamma: sane(
                self.gamma,
                default_tm_gamma(),
                Self::GAMMA_MIN,
                Self::GAMMA_MAX,
            ),
            operator: self.operator,
            white_point: sane(
                self.white_point,
                default_tm_white_point(),
                Self::WHITE_POINT_MIN,
                Self::WHITE_POINT_MAX,
            ),
        }
    }
}

impl Default for ToneMapParams {
    fn default() -> Self {
        Self {
            exposure: default_tm_exposure(),
            contrast: default_tm_contrast(),
            saturation: default_tm_saturation(),
            gamma: default_tm_gamma(),
            operator: ToneMapOperator::default(),
            white_point: default_tm_white_point(),
        }
    }
}

fn default_tm_exposure() -> f32 {
    0.0
}
fn default_tm_contrast() -> f32 {
    1.0
}
fn default_tm_saturation() -> f32 {
    1.0
}
fn default_tm_gamma() -> f32 {
    2.2
}
fn default_tm_white_point() -> f32 {
    4.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ToneMapApplicationMode {
    #[default]
    Full,
    ExposureOnly,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum HdrExposureDropperMode {
    #[default]
    MidGray,
    Highlight,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum HdrMergeMethod {
    /// Simple exposure-normalized weighted average with a mid-tone preference.
    WeightedAverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HdrBracket {
    pub images: Vec<PathBuf>,
    /// Relative exposure scale per image. Values must be positive.
    pub exposure_values: Vec<f32>,
}

pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn linear_to_srgb_u8(v: f32) -> u8 {
    crate::color::transfer::linear_f32_to_srgb_u8(v)
}

fn decode_u16_to_linear(v: u16, decode: InputDecodePolicy) -> f32 {
    match decode {
        InputDecodePolicy::AssumeSRGB => crate::color::transfer::srgb_u16_to_linear_f32(v),
        InputDecodePolicy::AssumeLinear => crate::color::transfer::linear_u16_to_linear_f32(v),
    }
}

fn encode_linear_to_u8(v: f32, decode: InputDecodePolicy) -> u8 {
    match decode {
        InputDecodePolicy::AssumeSRGB => crate::color::transfer::linear_f32_to_srgb_u8(v),
        InputDecodePolicy::AssumeLinear => {
            (v.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8
        }
    }
}

fn midtone_weight(luma_lin: f32) -> f32 {
    // Same Gaussian constants as the exposure-fusion Mertens score
    // (blend::score); see the DELIBERATE note there about linear-space use.
    let sigma = crate::blend::score::WELL_EXPOSED_SIGMA as f32;
    let mean = crate::blend::score::WELL_EXPOSED_MEAN as f32;
    let d = luma_lin - mean;
    (-0.5 * (d * d) / (sigma * sigma)).exp()
}

/// Merge multiple images into a 32-bit float radiance map.
pub fn merge_to_radiance(
    images: &[DynamicImage],
    exposure_values: &[f32],
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    merge_to_radiance_with_decode(images, exposure_values, InputDecodePolicy::AssumeSRGB)
}

/// Merge multiple images into a 32-bit float radiance map using an explicit input decode policy.
///
/// - Float inputs (`Rgb32F` / `Rgba32F`) are treated as already-linear working values.
/// - Integer inputs are decoded according to `input_decode`.
pub fn merge_to_radiance_with_decode(
    images: &[DynamicImage],
    exposure_values: &[f32],
    input_decode: InputDecodePolicy,
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    merge_to_radiance_with_decode_and_curves(images, exposure_values, input_decode, None)
}

pub fn merge_to_radiance_with_decode_and_curves(
    images: &[DynamicImage],
    exposure_values: &[f32],
    input_decode: InputDecodePolicy,
    response_curves: Option<&[Option<ResponseCurveAssetV1>]>,
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    merge_to_radiance_registered(images, exposure_values, input_decode, response_curves, None)
}

/// Projective map from reference pixels to a bracket member's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BracketTransform(pub [f32; 9]);
impl BracketTransform {
    pub const IDENTITY: Self = Self([1., 0., 0., 0., 1., 0., 0., 0., 1.]);
    pub fn map(self, x: f32, y: f32) -> (f32, f32) {
        let m = self.0;
        let d = m[6] * x + m[7] * y + m[8];
        (
            (m[0] * x + m[1] * y + m[2]) / d,
            (m[3] * x + m[4] * y + m[5]) / d,
        )
    }
    pub fn inverse_point(self, p: &mut [f64; 2]) {
        if self == Self::IDENTITY {
            return;
        }
        let m = self.0.map(f64::from);
        let inv = [
            m[4] * m[8] - m[5] * m[7],
            m[2] * m[7] - m[1] * m[8],
            m[1] * m[5] - m[2] * m[4],
            m[5] * m[6] - m[3] * m[8],
            m[0] * m[8] - m[2] * m[6],
            m[2] * m[3] - m[0] * m[5],
            m[3] * m[7] - m[4] * m[6],
            m[1] * m[6] - m[0] * m[7],
            m[0] * m[4] - m[1] * m[3],
        ];
        let d = inv[6] * p[0] + inv[7] * p[1] + inv[8];
        *p = [
            (inv[0] * p[0] + inv[1] * p[1] + inv[2]) / d,
            (inv[3] * p[0] + inv[4] * p[1] + inv[5]) / d,
        ];
    }
}

/// Merge in the first image's coordinates. Each transform maps reference coordinates
/// to the corresponding input; samples outside that input are excluded.
pub fn merge_to_radiance_registered(
    images: &[DynamicImage],
    exposure_values: &[f32],
    input_decode: InputDecodePolicy,
    response_curves: Option<&[Option<ResponseCurveAssetV1>]>,
    transforms: Option<&[BracketTransform]>,
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    let references: Vec<_> = images.iter().collect();
    merge_to_radiance_registered_refs(
        &references,
        exposure_values,
        input_decode,
        response_curves,
        transforms,
    )
}

/// Borrowed-input variant of [`merge_to_radiance_registered`], avoiding
/// full image copies when the bracket members belong to a larger image set.
pub fn merge_to_radiance_registered_refs(
    images: &[&DynamicImage],
    exposure_values: &[f32],
    input_decode: InputDecodePolicy,
    response_curves: Option<&[Option<ResponseCurveAssetV1>]>,
    transforms: Option<&[BracketTransform]>,
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    merge_to_radiance_registered_refs_impl(
        images,
        exposure_values,
        input_decode,
        response_curves,
        transforms,
        MotionRejection::Off,
    )
}

/// Opt-in motion rejection for registered, scene-linear RAW brackets. The first
/// image is the reference. Clipping checks use working RGB as a conservative
/// proxy, not a sensor saturation mask.
pub fn merge_raw_to_radiance_motion_rejected_refs(
    images: &[&DynamicImage],
    exposure_values: &[f32],
    input_decode: InputDecodePolicy,
    response_curves: Option<&[Option<ResponseCurveAssetV1>]>,
    transforms: Option<&[BracketTransform]>,
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    merge_to_radiance_registered_refs_impl(
        images,
        exposure_values,
        input_decode,
        response_curves,
        transforms,
        MotionRejection::WorkingRgb,
    )
}

/// Motion rejection using sensor-domain clipping in each source's
/// coordinates. The legacy RGB confidence ramp is used for sources
/// without a sensor map.
pub fn merge_raw_to_radiance_with_sensor_clipping(
    images: &[&DynamicImage],
    exposure_values: &[f32],
    input_decode: InputDecodePolicy,
    response_curves: Option<&[Option<ResponseCurveAssetV1>]>,
    transforms: Option<&[BracketTransform]>,
    clipping: &[Option<&crate::raw::SensorClipping>],
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    if clipping.len() != images.len()
        || images
            .iter()
            .zip(clipping)
            .any(|(image, map)| map.is_some_and(|map| map.dimensions() != image.dimensions()))
    {
        return Err(crate::Error::InvalidHdrBracket {
            message: "sensor clipping maps must match bracket inputs".to_string(),
        });
    }
    merge_to_radiance_registered_refs_impl(
        images,
        exposure_values,
        input_decode,
        response_curves,
        transforms,
        MotionRejection::Sensor(clipping),
    )
}

#[derive(Clone, Copy)]
enum MotionRejection<'a> {
    Off,
    WorkingRgb,
    Sensor(&'a [Option<&'a crate::raw::SensorClipping>]),
}

fn merge_to_radiance_registered_refs_impl(
    images: &[&DynamicImage],
    exposure_values: &[f32],
    input_decode: InputDecodePolicy,
    response_curves: Option<&[Option<ResponseCurveAssetV1>]>,
    transforms: Option<&[BracketTransform]>,
    motion: MotionRejection<'_>,
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    if transforms.is_some_and(|t| t.len() != images.len()) {
        return Err(crate::Error::InvalidHdrBracket {
            message: "registration count mismatch".to_string(),
        });
    }
    if images.is_empty() {
        return Err(crate::Error::InvalidHdrBracket {
            message: "no images".to_string(),
        });
    }
    if images.len() != exposure_values.len() {
        return Err(crate::Error::InvalidHdrBracket {
            message: format!(
                "exposure_values len {} does not match images len {}",
                exposure_values.len(),
                images.len()
            ),
        });
    }
    if let Some(curves) = response_curves {
        if curves.len() != images.len() {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!(
                    "response_curves len {} does not match images len {}",
                    curves.len(),
                    images.len()
                ),
            });
        }
    }

    // Guard against invalid exposure values early; merge math uses 1/ev.
    for (i, &ev) in exposure_values.iter().enumerate() {
        if !ev.is_finite() || ev <= 0.0 {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!("invalid exposure_values[{i}]={ev} (must be finite and > 0)"),
            });
        }
    }

    // Require all images to match dimensions; otherwise our flattened buffers will mismatch.
    let (w, h) = images[0].dimensions();
    for (idx, img) in images.iter().enumerate() {
        let (iw, ih) = img.dimensions();
        if iw != w || ih != h {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!(
                    "image dimensions mismatch at index {idx}: {iw}x{ih} expected {w}x{h}"
                ),
            });
        }
    }
    let mut out = ImageBuffer::new(w, h);

    // Pre-calculate linear buffers for all images to avoid repeated get_pixel/conversions.
    let linear_images: Vec<std::borrow::Cow<'_, [f32]>> = images
        .iter()
        .enumerate()
        .map(|(img_idx, img)| {
            let img = *img;
            let response_curve = response_curves
                .and_then(|curves| curves.get(img_idx))
                .and_then(|curve| curve.as_ref());
            if response_curve.is_none() {
                if let DynamicImage::ImageRgb32F(rgb) = img {
                    return std::borrow::Cow::Borrowed(rgb.as_raw().as_slice());
                }
            }
            std::borrow::Cow::Owned(match img {
                DynamicImage::ImageRgb32F(rgb32f) => rgb32f
                    .pixels()
                    .flat_map(|p| {
                        [
                            decode_f32_with_curve(p[0], 0, response_curve),
                            decode_f32_with_curve(p[1], 1, response_curve),
                            decode_f32_with_curve(p[2], 2, response_curve),
                        ]
                    })
                    .collect(),
                DynamicImage::ImageRgba32F(rgba32f) => rgba32f
                    .pixels()
                    .flat_map(|p| {
                        [
                            decode_f32_with_curve(p[0], 0, response_curve),
                            decode_f32_with_curve(p[1], 1, response_curve),
                            decode_f32_with_curve(p[2], 2, response_curve),
                        ]
                    })
                    .collect(),
                DynamicImage::ImageRgb16(rgb16) => rgb16
                    .pixels()
                    .flat_map(|p| {
                        [
                            decode_u16_with_curve(p[0], 0, input_decode, response_curve),
                            decode_u16_with_curve(p[1], 1, input_decode, response_curve),
                            decode_u16_with_curve(p[2], 2, input_decode, response_curve),
                        ]
                    })
                    .collect(),
                DynamicImage::ImageRgba16(rgba16) => rgba16
                    .pixels()
                    .flat_map(|p| {
                        [
                            decode_u16_with_curve(p[0], 0, input_decode, response_curve),
                            decode_u16_with_curve(p[1], 1, input_decode, response_curve),
                            decode_u16_with_curve(p[2], 2, input_decode, response_curve),
                        ]
                    })
                    .collect(),
                _ => img
                    .to_rgb16()
                    .pixels()
                    .flat_map(|p| {
                        [
                            decode_u16_with_curve(p[0], 0, input_decode, response_curve),
                            decode_u16_with_curve(p[1], 1, input_decode, response_curve),
                            decode_u16_with_curve(p[2], 2, input_decode, response_curve),
                        ]
                    })
                    .collect(),
            })
        })
        .collect();

    use rayon::prelude::*;
    out.as_mut()
        .par_chunks_mut(3)
        .enumerate()
        .for_each(|(i, output)| {
            let mut sum_w = 0.0f32;
            let mut sum_rgb = [0.0f32; 3];

            let x = (i as u32 % w) as f32;
            let y = (i as u32 / w) as f32;
            let sample = |img_idx: usize| -> Option<([f32; 3], Option<bool>)> {
                let t = transforms
                    .map(|t| t[img_idx])
                    .unwrap_or(BracketTransform::IDENTITY);
                let (sx, sy) = t.map(x, y);
                let rgb = if t == BracketTransform::IDENTITY {
                    let base = i * 3;
                    [
                        linear_images[img_idx][base],
                        linear_images[img_idx][base + 1],
                        linear_images[img_idx][base + 2],
                    ]
                } else {
                    if !sx.is_finite()
                        || !sy.is_finite()
                        || sx < 0.0
                        || sy < 0.0
                        || sx > (w - 1) as f32
                        || sy > (h - 1) as f32
                    {
                        return None;
                    }
                    let x0 = sx.floor() as usize;
                    let y0 = sy.floor() as usize;
                    let x1 = (x0 + 1).min(w as usize - 1);
                    let y1 = (y0 + 1).min(h as usize - 1);
                    let fx = sx - x0 as f32;
                    let fy = sy - y0 as f32;
                    let sample = |x: usize, y: usize, c: usize| {
                        linear_images[img_idx][(y * w as usize + x) * 3 + c]
                    };
                    let mut rgb = [0.0; 3];
                    for (c, out) in rgb.iter_mut().enumerate() {
                        *out = (sample(x0, y0, c) * (1.0 - fx) + sample(x1, y0, c) * fx)
                            * (1.0 - fy)
                            + (sample(x0, y1, c) * (1.0 - fx) + sample(x1, y1, c) * fx) * fy;
                    }
                    rgb
                };
                let clipped = match motion {
                    MotionRejection::Sensor(maps) => {
                        maps[img_idx].map(|map| map.sample(f64::from(sx), f64::from(sy)))
                    }
                    _ => None,
                };
                Some((rgb, clipped))
            };
            let reference = if !matches!(motion, MotionRejection::Off) {
                sample(0)
            } else {
                None
            };
            let reference_luma =
                reference.map(|([r, g, b], _)| 0.2126 * r + 0.7152 * g + 0.0722 * b);
            for (img_idx, &ev) in exposure_values.iter().enumerate() {
                let Some(([r, g, b], donor_clipped)) = sample(img_idx) else {
                    continue;
                };
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let mut weight = midtone_weight(luma.clamp(0.0, 1.0));
                if let (Some((reference, ref_clipped)), Some(ref_luma)) =
                    (reference, reference_luma)
                {
                    // A reference in deep shadow or near clipping is not a reliable
                    // motion witness. Smooth both confidence and the EV threshold.
                    let ramp = |v: f32, lo: f32, hi: f32| ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
                    let clip_confidence = |clipped: Option<bool>, max_rgb, lo, hi| {
                        clipped.map_or_else(
                            || 1.0 - ramp(max_rgb, lo, hi),
                            |value| if value { 0.0 } else { 1.0 },
                        )
                    };
                    let confidence = ramp(ref_luma, 0.025, 0.05)
                        * clip_confidence(
                            ref_clipped,
                            reference[0].max(reference[1]).max(reference[2]),
                            0.8,
                            0.9,
                        );
                    let donor_confidence = ramp(luma, 0.015, 0.03)
                        * clip_confidence(donor_clipped, r.max(g).max(b), 0.85, 0.95);
                    if img_idx != 0 && donor_confidence > 0.0 && confidence > 0.0 {
                        let ratio = (luma / ev) / (ref_luma / exposure_values[0]);
                        let discrepancy = ratio.max(1e-10).log2().abs();
                        weight *=
                            1.0 - confidence * donor_confidence * ramp(discrepancy, 0.18, 0.35);
                    }
                }
                let inv_ev = 1.0 / ev;
                sum_rgb[0] += weight * r * inv_ev;
                sum_rgb[1] += weight * g * inv_ev;
                sum_rgb[2] += weight * b * inv_ev;
                sum_w += weight;
            }

            if sum_w > 0.0 {
                output.copy_from_slice(&[
                    sum_rgb[0] / sum_w,
                    sum_rgb[1] / sum_w,
                    sum_rgb[2] / sum_w,
                ]);
            } else {
                output.copy_from_slice(&[0.0, 0.0, 0.0]);
            }
        });

    Ok(out)
}

/// Merge **HDR blend planes** into a scene-linear radiance map — the
/// plane-wise form of [`merge_to_radiance_with_decode_and_curves`]
/// ("Merge the blend planes using: True HDR").
///
/// Each plane is a full-canvas feather-blended composite of one exposure
/// group at that group's NATIVE exposure (see
/// `crate::blend_planes::render_group_plane_f32`); `exposure_scales[g]` is
/// the group's linear exposure scale (the same `(t / N²) · ISO/100` value
/// the plane was rendered at; must be finite and > 0).
///
/// Per pixel, plane `g`'s weight is its coverage × the midtone preference
/// of its luma — the plane stores the **recorded** (native-exposure) values,
/// so exactly like [`merge_to_radiance_with_decode_and_curves`] weights its
/// bracket inputs, the recorded luma says how well that exposure level
/// captured the point — and its contribution is `weight · plane / scale`,
/// so the same scene radiance recorded at different exposures agrees after
/// normalization. That is the relationship
/// [`merge_to_radiance_with_decode_and_curves`] imposes between bracket
/// images, applied plane-wise and reusing the same [`midtone_weight`]
/// constants. Pixels uncovered by every plane (all coverages 0) merge to
/// black; callers surface coverage up front (blend-then-merge expects full
/// per-level coverage).
pub fn merge_planes_to_radiance(
    planes: &[crate::blend_planes::GroupPlaneF32],
    exposure_scales: &[f32],
) -> Result<ImageBuffer<Rgb<f32>, Vec<f32>>, crate::Error> {
    if planes.is_empty() {
        return Err(crate::Error::InvalidHdrBracket {
            message: "no planes".to_string(),
        });
    }
    if planes.len() != exposure_scales.len() {
        return Err(crate::Error::InvalidHdrBracket {
            message: format!(
                "exposure_scales len {} does not match planes len {}",
                exposure_scales.len(),
                planes.len()
            ),
        });
    }
    for (g, &scale) in exposure_scales.iter().enumerate() {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!("invalid exposure_scales[{g}]={scale} (must be finite and > 0)"),
            });
        }
    }
    let (w, h) = (planes[0].width, planes[0].height);
    for (g, plane) in planes.iter().enumerate() {
        if plane.width != w || plane.height != h {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!(
                    "plane dimensions mismatch at index {g}: {}x{} expected {w}x{h}",
                    plane.width, plane.height
                ),
            });
        }
        if plane.rgb.len() != (w as usize) * (h as usize) * 3 {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!("plane {g} rgb length mismatch"),
            });
        }
        if plane.coverage.len() != (w as usize) * (h as usize) {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!("plane {g} coverage length mismatch"),
            });
        }
    }

    let px_count = (w as usize) * (h as usize);
    let mut out = ImageBuffer::new(w, h);
    for i in 0..px_count {
        let mut sum_w = 0.0f32;
        let mut sum_rgb = [0.0f32; 3];
        for (g, plane) in planes.iter().enumerate() {
            let cov = plane.coverage[i];
            if cov <= 0.0 {
                continue;
            }
            let base = i * 3;
            let r = plane.rgb[base];
            let gr = plane.rgb[base + 1];
            let b = plane.rgb[base + 2];
            let scale = exposure_scales[g];
            // Weight from the RECORDED (native-exposure) pixel, exactly like
            // merge_to_radiance weights its inputs before normalizing; the
            // plane already stores the recorded values, so no extra scale.
            let luma_recorded = 0.2126 * r + 0.7152 * gr + 0.0722 * b;
            let weight = cov * midtone_weight(luma_recorded.clamp(0.0, 1.0));

            let inv_scale = 1.0 / scale;
            sum_rgb[0] += weight * r * inv_scale;
            sum_rgb[1] += weight * gr * inv_scale;
            sum_rgb[2] += weight * b * inv_scale;
            sum_w += weight;
        }

        let x = (i as u32) % w;
        let y = (i as u32) / w;
        if sum_w > 0.0 {
            out.put_pixel(
                x,
                y,
                Rgb([sum_rgb[0] / sum_w, sum_rgb[1] / sum_w, sum_rgb[2] / sum_w]),
            );
        } else {
            out.put_pixel(x, y, Rgb([0.0, 0.0, 0.0]));
        }
    }

    Ok(out)
}

pub fn decode_image_with_response_curve(
    image: &DynamicImage,
    input_decode: InputDecodePolicy,
    response_curve: &ResponseCurveAssetV1,
) -> DynamicImage {
    let (w, h) = image.dimensions();
    let mut out = image::Rgb32FImage::new(w, h);

    match image {
        DynamicImage::ImageRgb32F(rgb32f) => {
            for (x, y, pixel) in rgb32f.enumerate_pixels() {
                out.put_pixel(
                    x,
                    y,
                    Rgb([
                        decode_f32_with_curve(pixel[0], 0, Some(response_curve)),
                        decode_f32_with_curve(pixel[1], 1, Some(response_curve)),
                        decode_f32_with_curve(pixel[2], 2, Some(response_curve)),
                    ]),
                );
            }
        }
        DynamicImage::ImageRgba32F(rgba32f) => {
            for (x, y, pixel) in rgba32f.enumerate_pixels() {
                out.put_pixel(
                    x,
                    y,
                    Rgb([
                        decode_f32_with_curve(pixel[0], 0, Some(response_curve)),
                        decode_f32_with_curve(pixel[1], 1, Some(response_curve)),
                        decode_f32_with_curve(pixel[2], 2, Some(response_curve)),
                    ]),
                );
            }
        }
        DynamicImage::ImageRgb16(rgb16) => {
            for (x, y, pixel) in rgb16.enumerate_pixels() {
                out.put_pixel(
                    x,
                    y,
                    Rgb([
                        decode_u16_with_curve(pixel[0], 0, input_decode, Some(response_curve)),
                        decode_u16_with_curve(pixel[1], 1, input_decode, Some(response_curve)),
                        decode_u16_with_curve(pixel[2], 2, input_decode, Some(response_curve)),
                    ]),
                );
            }
        }
        DynamicImage::ImageRgba16(rgba16) => {
            for (x, y, pixel) in rgba16.enumerate_pixels() {
                out.put_pixel(
                    x,
                    y,
                    Rgb([
                        decode_u16_with_curve(pixel[0], 0, input_decode, Some(response_curve)),
                        decode_u16_with_curve(pixel[1], 1, input_decode, Some(response_curve)),
                        decode_u16_with_curve(pixel[2], 2, input_decode, Some(response_curve)),
                    ]),
                );
            }
        }
        _ => {
            let rgb16 = image.to_rgb16();
            for (x, y, pixel) in rgb16.enumerate_pixels() {
                out.put_pixel(
                    x,
                    y,
                    Rgb([
                        decode_u16_with_curve(pixel[0], 0, input_decode, Some(response_curve)),
                        decode_u16_with_curve(pixel[1], 1, input_decode, Some(response_curve)),
                        decode_u16_with_curve(pixel[2], 2, input_decode, Some(response_curve)),
                    ]),
                );
            }
        }
    }

    DynamicImage::ImageRgb32F(out)
}

/// Applies tone mapping to a single linear RGB pixel.
pub fn apply_tonemap_to_pixel(rgb_linear: [f32; 3], params: &ToneMapParams) -> [f32; 3] {
    apply_tonemap_to_pixel_with_mode(rgb_linear, params, ToneMapApplicationMode::Full)
}

pub fn apply_exposure_scale_to_pixel(rgb_linear: [f32; 3], exposure_ev: f32) -> [f32; 3] {
    let exposure_scale = 2.0f32.powf(exposure_ev);
    [
        rgb_linear[0] * exposure_scale,
        rgb_linear[1] * exposure_scale,
        rgb_linear[2] * exposure_scale,
    ]
}

/// Hable (Uncharted 2) filmic tone-curve evaluation with the published
/// constants (shoulder strength A=0.15, linear strength B=0.50, linear angle
/// C=0.10, toe strength D=0.20, toe numerator E=0.02, toe denominator F=0.30,
/// linear white point W=11.2).
fn hable_curve(v: f32) -> f32 {
    const A: f32 = 0.15;
    const B: f32 = 0.50;
    const C: f32 = 0.10;
    const D: f32 = 0.20;
    const E: f32 = 0.02;
    const F: f32 = 0.30;
    ((v * (A * v + C * B) + D * E) / (v * (A * v + B) + D * F)) - E / F
}

/// Core per-channel compression curve selected by [`ToneMapOperator`].
///
/// Inputs below zero are clamped to zero before the curve. Output is not
/// clamped: `ExtendedReinhard` and `FilmicHable` may exceed 1.0 for inputs
/// above their white point, matching their published definitions; the
/// downstream finishing stages clamp.
fn tonemap_operator_curve(v: f32, operator: ToneMapOperator, white_point: f32) -> f32 {
    let v = v.max(0.0);
    match operator {
        ToneMapOperator::Classic => v / (1.0 + v),
        ToneMapOperator::ExtendedReinhard => {
            v * (1.0 + v / (white_point * white_point)) / (1.0 + v)
        }
        ToneMapOperator::FilmicHable => hable_curve(v) / hable_curve(11.2),
    }
}

pub fn apply_tonemap_to_pixel_with_mode(
    rgb_linear: [f32; 3],
    params: &ToneMapParams,
    mode: ToneMapApplicationMode,
) -> [f32; 3] {
    let params = params.sanitized();
    let [mut r, mut g, mut b] = apply_exposure_scale_to_pixel(rgb_linear, params.exposure);
    if mode == ToneMapApplicationMode::ExposureOnly {
        return [r, g, b];
    }

    // 2. Tonemap first (avoid pre-clamping HDR values). The compression
    //    operator is user-selectable; `Classic` is the historical fixed
    //    Reinhard-like `x / (1 + x)` curve.
    r = tonemap_operator_curve(r, params.operator, params.white_point);
    g = tonemap_operator_curve(g, params.operator, params.white_point);
    b = tonemap_operator_curve(b, params.operator, params.white_point);

    // 3. Contrast (S-curve around 0.5)
    let apply_contrast = |v: f32, c: f32| {
        if (c - 1.0).abs() < 1e-6 {
            return v;
        }
        let v = v.clamp(0.0, 1.0);
        if v < 0.5 {
            0.5 * (2.0 * v).powf(c)
        } else {
            1.0 - 0.5 * (2.0 * (1.0 - v)).powf(c)
        }
    };
    r = apply_contrast(r, params.contrast);
    g = apply_contrast(g, params.contrast);
    b = apply_contrast(b, params.contrast);

    // 4. Saturation
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    r = luma + params.saturation * (r - luma);
    g = luma + params.saturation * (g - luma);
    b = luma + params.saturation * (b - luma);

    // 5. Gamma
    if (params.gamma - 2.2).abs() > 1e-6 {
        let inv = 1.0 / (params.gamma / 2.2);
        r = r.clamp(0.0, 1.0).powf(inv);
        g = g.clamp(0.0, 1.0).powf(inv);
        b = b.clamp(0.0, 1.0).powf(inv);
    }

    [r, g, b]
}

/// Applies tone mapping to a radiance map.
pub fn apply_tonemap(
    radiance: &ImageBuffer<Rgb<f32>, Vec<f32>>,
    params: &ToneMapParams,
) -> DynamicImage {
    let (w, h) = radiance.dimensions();
    let mut out = image::RgbaImage::new(w, h);

    for y in 0..h {
        for x in 0..w {
            let p = radiance.get_pixel(x, y).0;
            let [r, g, b] = apply_tonemap_to_pixel(p, params);

            out.put_pixel(
                x,
                y,
                image::Rgba([
                    linear_to_srgb_u8(r),
                    linear_to_srgb_u8(g),
                    linear_to_srgb_u8(b),
                    255,
                ]),
            );
        }
    }

    DynamicImage::ImageRgba8(out)
}

pub fn hdr_exposure_sample_metric(rgb_linear: [f32; 3], mode: HdrExposureDropperMode) -> f32 {
    match mode {
        HdrExposureDropperMode::MidGray => {
            0.2126 * rgb_linear[0] + 0.7152 * rgb_linear[1] + 0.0722 * rgb_linear[2]
        }
        HdrExposureDropperMode::Highlight => rgb_linear[0].max(rgb_linear[1]).max(rgb_linear[2]),
    }
}

pub fn hdr_exposure_delta_for_target(
    rgb_linear: [f32; 3],
    mode: HdrExposureDropperMode,
    target_level: f32,
) -> Option<f32> {
    let sample = hdr_exposure_sample_metric(rgb_linear, mode);
    if !sample.is_finite() || sample <= 1e-8 || !target_level.is_finite() || target_level <= 0.0 {
        return None;
    }
    Some((target_level / sample).log2())
}

/// `value^exponent` with IEEE-safe handling for the fusion weight terms:
/// `0^0` (a disabled term acting on a zero magnitude) contributes 1, and any
/// NaN input contributes 1 so a degenerate term cannot poison the weight.
fn pow_term(value: f32, exponent: f32) -> f32 {
    if !value.is_finite() || !exponent.is_finite() || exponent == 0.0 {
        return 1.0;
    }
    let v = value.max(0.0);
    let out = v.powf(exponent);
    if out.is_finite() {
        out
    } else {
        1.0
    }
}

/// Exposure Fusion (Mertens et al. 2007).
///
/// Weights combine well-exposedness, contrast (grayscale Laplacian magnitude)
/// and saturation (per-pixel channel standard deviation) as
/// `W = W_exp^ωe * W_contrast^ωc * W_saturation^ωs`; a weight exponent of 0
/// disables that term. Blending is multi-scale (Laplacian pyramids).
pub fn exposure_fusion(
    images: &[DynamicImage],
    _contrast_w: f32,
    _saturation_w: f32,
    _well_exposed_w: f32,
) -> Result<DynamicImage, crate::Error> {
    exposure_fusion_with_decode(
        images,
        InputDecodePolicy::AssumeSRGB,
        _contrast_w,
        _saturation_w,
        _well_exposed_w,
    )
}

/// Exposure Fusion (Mertens et al. 2007) with explicit input decode policy.
///
/// See [`exposure_fusion`] for the weight semantics.
///
/// Output encoding matches the input policy:
/// - `AssumeSRGB` => output is sRGB encoded `Rgba8`.
/// - `AssumeLinear` => output stores linear values in `Rgba8`.
pub fn exposure_fusion_with_decode(
    images: &[DynamicImage],
    input_decode: InputDecodePolicy,
    contrast_w: f32,
    saturation_w: f32,
    well_exposed_w: f32,
) -> Result<DynamicImage, crate::Error> {
    if images.is_empty() {
        return Err(crate::Error::InvalidHdrBracket {
            message: "no images".to_string(),
        });
    }

    use crate::blend::pyramid::*;

    let (w, h) = images[0].dimensions();
    if w == 0 || h == 0 {
        return Err(crate::Error::InvalidHdrBracket {
            message: "image dimensions must be non-zero".to_string(),
        });
    }
    for (idx, img) in images.iter().enumerate().skip(1) {
        let dims = img.dimensions();
        if dims != (w, h) {
            return Err(crate::Error::InvalidHdrBracket {
                message: format!(
                    "image dimensions must match: image 0 is {w}x{h}, image {idx} is {}x{}",
                    dims.0, dims.1
                ),
            });
        }
    }
    let num_levels = (w.max(h) as f32).log2().floor() as u32;
    let num_levels = num_levels.min(6); // Limit depth for performance

    // 0. Decode every input once into scene-linear RGB for weighting + pyramids.
    let mut decoded: Vec<Vec<f32>> = Vec::with_capacity(images.len());
    for img in images {
        let rgb_lin: Vec<f32> = match img {
            DynamicImage::ImageRgb32F(rgb32f) => rgb32f.pixels().flat_map(|p| p.0).collect(),
            DynamicImage::ImageRgba32F(rgba32f) => {
                rgba32f.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect()
            }
            DynamicImage::ImageRgb16(rgb16) => rgb16
                .pixels()
                .flat_map(|p| {
                    [
                        decode_u16_to_linear(p[0], input_decode),
                        decode_u16_to_linear(p[1], input_decode),
                        decode_u16_to_linear(p[2], input_decode),
                    ]
                })
                .collect(),
            DynamicImage::ImageRgba16(rgba16) => rgba16
                .pixels()
                .flat_map(|p| {
                    [
                        decode_u16_to_linear(p[0], input_decode),
                        decode_u16_to_linear(p[1], input_decode),
                        decode_u16_to_linear(p[2], input_decode),
                    ]
                })
                .collect(),
            _ => img
                .to_rgb16()
                .pixels()
                .flat_map(|p| {
                    [
                        decode_u16_to_linear(p[0], input_decode),
                        decode_u16_to_linear(p[1], input_decode),
                        decode_u16_to_linear(p[2], input_decode),
                    ]
                })
                .collect(),
        };
        decoded.push(rgb_lin);
    }

    // 1. Mertens weight terms per image: well-exposedness * contrast * saturation.
    let mut weights = Vec::with_capacity(images.len());
    for rgb_lin in &decoded {
        let px_count = (w as usize) * (h as usize);
        let mut w_data = vec![0.0f32; px_count];

        // Grayscale for the contrast (Laplacian) term, 4-neighbour with
        // border replication, deterministic single pass.
        let mut gray = vec![0.0f32; px_count];
        for i in 0..px_count {
            let r = rgb_lin[i * 3].clamp(0.0, 1.0);
            let g = rgb_lin[i * 3 + 1].clamp(0.0, 1.0);
            let b = rgb_lin[i * 3 + 2].clamp(0.0, 1.0);
            gray[i] = 0.2990 * r + 0.5870 * g + 0.1140 * b;
        }

        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * (w as usize) + x;
                let r = rgb_lin[i * 3].clamp(0.0, 1.0);
                let g = rgb_lin[i * 3 + 1].clamp(0.0, 1.0);
                let b = rgb_lin[i * 3 + 2].clamp(0.0, 1.0);

                let sigma = 0.2;
                let wr = (-(r - 0.5).powi(2) / (2.0 * sigma * sigma)).exp();
                let wg = (-(g - 0.5).powi(2) / (2.0 * sigma * sigma)).exp();
                let wb = (-(b - 0.5).powi(2) / (2.0 * sigma * sigma)).exp();
                let mut weight = (wr * wg * wb).powf(well_exposed_w.max(0.0));

                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(w as usize - 1);
                let ym = y.saturating_sub(1);
                let yp = (y + 1).min(h as usize - 1);
                let lap = (gray[y * (w as usize) + xm]
                    + gray[y * (w as usize) + xp]
                    + gray[ym * (w as usize) + x]
                    + gray[yp * (w as usize) + x]
                    - 4.0 * gray[i])
                    .abs();
                weight *= pow_term(lap, contrast_w);

                let mean = (r + g + b) / 3.0;
                let sat =
                    (((r - mean).powi(2) + (g - mean).powi(2) + (b - mean).powi(2)) / 3.0).sqrt();
                weight *= pow_term(sat, saturation_w);

                w_data[i] = weight + 1e-6; // Avoid zero weights
            }
        }
        weights.push(w_data);
    }

    // 2. Normalize weights at each pixel.
    for i in 0..(w as usize * h as usize) {
        let mut sum = 0.0f32;
        for w_set in &weights {
            sum += w_set[i];
        }
        for w_set in &mut weights {
            w_set[i] /= sum;
        }
    }

    // 3. Build pyramids.
    let mut fused_pyramid: Vec<RgbLevel> = Vec::new();

    for (img_idx, rgb_lin) in decoded.iter().enumerate() {
        let gauss_img = build_gaussian_pyramid_rgb(
            RgbLevel {
                w,
                h,
                data: rgb_lin.clone(),
            },
            num_levels,
        );
        let lap_img = build_laplacian_pyramid_rgb(gauss_img);

        let gauss_weight = build_gaussian_pyramid_scalar(
            ScalarLevel {
                w,
                h,
                data: weights[img_idx].clone(),
            },
            num_levels,
        );

        if fused_pyramid.is_empty() {
            for i in 0..lap_img.len() {
                let mut data = lap_img[i].data.clone();
                for (j, val) in data.iter_mut().enumerate() {
                    *val *= gauss_weight[i].data[j / 3];
                }
                fused_pyramid.push(RgbLevel {
                    w: lap_img[i].w,
                    h: lap_img[i].h,
                    data,
                });
            }
        } else {
            for i in 0..lap_img.len() {
                for (j, val) in fused_pyramid[i].data.iter_mut().enumerate() {
                    *val += lap_img[i].data[j] * gauss_weight[i].data[j / 3];
                }
            }
        }
    }

    // 4. Reconstruct from fused Laplacian pyramid.
    let mut cur = fused_pyramid.last().unwrap().clone();
    for i in (0..fused_pyramid.len() - 1).rev() {
        let up = pyr_up_rgb(&cur, fused_pyramid[i].w, fused_pyramid[i].h);
        let mut next_data = fused_pyramid[i].data.clone();
        for (d, u) in next_data.iter_mut().zip(&up.data) {
            *d += *u;
        }
        cur = RgbLevel {
            w: fused_pyramid[i].w,
            h: fused_pyramid[i].h,
            data: next_data,
        };
    }

    let mut out = image::RgbaImage::new(w, h);
    for (i, chunk) in cur.data.as_chunks::<3>().0.iter().enumerate() {
        let x = (i as u32) % w;
        let y = (i as u32) / w;
        out.put_pixel(
            x,
            y,
            image::Rgba([
                encode_linear_to_u8(chunk[0], input_decode),
                encode_linear_to_u8(chunk[1], input_decode),
                encode_linear_to_u8(chunk[2], input_decode),
                255,
            ]),
        );
    }

    Ok(DynamicImage::ImageRgba8(out))
}

pub fn merge_hdr_images(
    images: &[DynamicImage],
    exposure_values: &[f32],
    _method: HdrMergeMethod,
    tm_params: &ToneMapParams,
) -> Result<DynamicImage, crate::Error> {
    let radiance = merge_to_radiance(images, exposure_values)?;
    Ok(apply_tonemap(&radiance, tm_params))
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    fn gamma_encode_u8(linear: f32, gamma: f32) -> u8 {
        (linear.clamp(0.0, 1.0).powf(1.0 / gamma) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    }

    #[test]
    fn merge_hdr_bright_and_dark_produces_midtone() {
        let mut dark = image::RgbaImage::new(2, 1);
        dark.put_pixel(0, 0, image::Rgba([32, 32, 32, 255]));
        dark.put_pixel(1, 0, image::Rgba([32, 32, 32, 255]));
        let mut bright = image::RgbaImage::new(2, 1);
        bright.put_pixel(0, 0, image::Rgba([240, 240, 240, 255]));
        bright.put_pixel(1, 0, image::Rgba([240, 240, 240, 255]));

        let out = merge_hdr_images(
            &[
                DynamicImage::ImageRgba8(dark),
                DynamicImage::ImageRgba8(bright),
            ],
            &[1.0, 4.0],
            HdrMergeMethod::WeightedAverage,
            &ToneMapParams::default(),
        )
        .unwrap()
        .to_rgba8();

        let p = out.get_pixel(0, 0).0;
        assert!(p[0] > 40 && p[0] < 220, "p={p:?}");
    }

    #[test]
    fn test_exposure_fusion() {
        let mut dark = image::RgbaImage::new(2, 1);
        dark.put_pixel(0, 0, image::Rgba([32, 32, 32, 255]));
        let mut bright = image::RgbaImage::new(2, 1);
        bright.put_pixel(0, 0, image::Rgba([240, 240, 240, 255]));

        let out = exposure_fusion(
            &[
                DynamicImage::ImageRgba8(dark),
                DynamicImage::ImageRgba8(bright),
            ],
            1.0,
            1.0,
            1.0,
        )
        .unwrap()
        .to_rgba8();

        let p = out.get_pixel(0, 0).0;
        // Fusion should produce a value between the bracket members.
        assert!(p[0] >= 32 && p[0] <= 240, "p={p:?}");
    }

    #[test]
    fn exposure_fusion_contrast_and_saturation_weights_affect_output() {
        // Image A: high contrast (edge) + color variation, mid exposure.
        let mut a = image::RgbaImage::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let v = if x < 4 { 60u16 } else { 200u16 };
                let tint = if y < 4 { 10u16 } else { 0u16 };
                a.put_pixel(x, y, image::Rgba([(v + tint) as u8, v as u8, v as u8, 255]));
            }
        }
        // Image B: flat mid gray (no contrast, no saturation, best exposed).
        let b = image::RgbaImage::from_pixel(8, 8, image::Rgba([128, 128, 128, 255]));
        let imgs = || {
            vec![
                DynamicImage::ImageRgba8(a.clone()),
                DynamicImage::ImageRgba8(b.clone()),
            ]
        };

        // Well-exposedness only (both extra terms disabled): flat image B
        // dominates because 0.5 is the well-exposedness peak.
        let well_only = exposure_fusion(&imgs(), 0.0, 0.0, 1.0).unwrap().to_rgba8();
        // Strong contrast weight: the edged image A must pull the edge
        // pixels away from the flat fusion result.
        let contrast_heavy = exposure_fusion(&imgs(), 6.0, 0.0, 1.0).unwrap().to_rgba8();
        assert_ne!(
            well_only.as_raw(),
            contrast_heavy.as_raw(),
            "contrast term must affect the fused output"
        );

        // Strong saturation weight: A's tint variation must show up too.
        let sat_heavy = exposure_fusion(&imgs(), 0.0, 6.0, 1.0).unwrap().to_rgba8();
        assert_ne!(
            well_only.as_raw(),
            sat_heavy.as_raw(),
            "saturation term must affect the fused output"
        );

        // Deterministic.
        let again = exposure_fusion(&imgs(), 6.0, 6.0, 1.0).unwrap().to_rgba8();
        let twice = exposure_fusion(&imgs(), 6.0, 6.0, 1.0).unwrap().to_rgba8();
        assert_eq!(again.as_raw(), twice.as_raw());
    }

    #[test]
    fn pow_term_handles_degenerate_inputs() {
        assert_eq!(pow_term(0.0, 0.0), 1.0, "disabled term on zero magnitude");
        assert_eq!(pow_term(0.0, 2.0), 0.0);
        assert_eq!(pow_term(2.0, 2.0), 4.0);
        assert_eq!(pow_term(f32::NAN, 1.0), 1.0);
        assert_eq!(pow_term(1.0, f32::NAN), 1.0);
        assert_eq!(pow_term(f32::INFINITY, 1.0), 1.0);
    }

    #[test]
    fn exposure_fusion_rejects_mismatched_dimensions() {
        let dark = image::RgbaImage::new(2, 1);
        let bright = image::RgbaImage::new(1, 2);

        let err = exposure_fusion(
            &[
                DynamicImage::ImageRgba8(dark),
                DynamicImage::ImageRgba8(bright),
            ],
            1.0,
            1.0,
            1.0,
        )
        .unwrap_err();

        assert!(format!("{err}").contains("dimensions must match"));
    }

    #[test]
    fn registered_merge_uses_linear_samples_and_omits_outside_members() {
        let first = DynamicImage::ImageRgb32F(ImageBuffer::from_pixel(3, 1, Rgb([0.2, 0.2, 0.2])));
        let second = DynamicImage::ImageRgb32F(ImageBuffer::from_fn(3, 1, |x, _| {
            Rgb([0.2 + x as f32 * 0.2; 3])
        }));
        let images = [first, second];
        let identity = merge_to_radiance_with_decode_and_curves(
            &images,
            &[1.0, 1.0],
            InputDecodePolicy::AssumeLinear,
            None,
        )
        .unwrap();
        let exact = merge_to_radiance_registered(
            &images,
            &[1.0, 1.0],
            InputDecodePolicy::AssumeLinear,
            None,
            Some(&[BracketTransform::IDENTITY; 2]),
        )
        .unwrap();
        assert_eq!(identity, exact);
        let borrowed = merge_to_radiance_registered_refs(
            &[&images[0], &images[1]],
            &[1.0, 1.0],
            InputDecodePolicy::AssumeLinear,
            None,
            Some(&[BracketTransform::IDENTITY; 2]),
        )
        .unwrap();
        assert_eq!(exact, borrowed);
        let shifted = merge_to_radiance_registered(
            &images,
            &[1.0, 1.0],
            InputDecodePolicy::AssumeLinear,
            None,
            Some(&[
                BracketTransform::IDENTITY,
                BracketTransform([1., 0., 0.5, 0., 1., 0., 0., 0., 1.]),
            ]),
        )
        .unwrap();
        assert!(shifted.get_pixel(0, 0)[0] > identity.get_pixel(0, 0)[0]);
        assert!((shifted.get_pixel(2, 0)[0] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn registered_merge_is_bit_identical_across_thread_counts() {
        let images = [
            DynamicImage::ImageRgb32F(ImageBuffer::from_fn(64, 48, |x, y| {
                Rgb([x as f32 / 70.0, y as f32 / 60.0, 0.4])
            })),
            DynamicImage::ImageRgb32F(ImageBuffer::from_fn(64, 48, |x, y| {
                Rgb([y as f32 / 80.0, x as f32 / 90.0, 0.2])
            })),
        ];
        for transform in [
            BracketTransform::IDENTITY,
            BracketTransform([1., 0., 0.5, 0., 1., 0.25, 0., 0., 1.]),
        ] {
            let transforms = [BracketTransform::IDENTITY, transform];
            let run = |threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
                    .install(|| {
                        merge_to_radiance_registered(
                            &images,
                            &[1.0, 0.5],
                            InputDecodePolicy::AssumeLinear,
                            None,
                            Some(&transforms),
                        )
                        .unwrap()
                    })
            };
            assert_eq!(
                run(1)
                    .as_raw()
                    .iter()
                    .map(|v| v.to_bits())
                    .collect::<Vec<_>>(),
                run(3)
                    .as_raw()
                    .iter()
                    .map(|v| v.to_bits())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn merge_to_radiance_preserves_float_precision() {
        use image::Rgb;
        let mut img1 = ImageBuffer::<Rgb<f32>, Vec<f32>>::new(1, 1);
        img1.put_pixel(0, 0, Rgb([10.0, 10.0, 10.0]));
        let mut img2 = ImageBuffer::<Rgb<f32>, Vec<f32>>::new(1, 1);
        img2.put_pixel(0, 0, Rgb([20.0, 20.0, 20.0]));

        let images = vec![
            DynamicImage::ImageRgb32F(img1),
            DynamicImage::ImageRgb32F(img2),
        ];
        let exposure_values = vec![1.0, 2.0];

        let radiance = merge_to_radiance(&images, &exposure_values).unwrap();
        let p = radiance.get_pixel(0, 0).0;

        assert!((p[0] - 10.0).abs() < 1e-5, "Expected 10.0, got {}", p[0]);
    }

    #[test]
    fn tonemap_params_sanitizes_non_finite_and_out_of_range() {
        let bad = ToneMapParams {
            exposure: f32::NAN,
            contrast: -10.0,
            saturation: f32::INFINITY,
            gamma: 0.001,
            ..Default::default()
        };
        let s = bad.sanitized();
        assert_eq!(s.exposure, default_tm_exposure());
        assert_eq!(s.contrast, ToneMapParams::CONTRAST_MIN);
        assert_eq!(s.saturation, default_tm_saturation());
        assert_eq!(s.gamma, ToneMapParams::GAMMA_MIN);
    }

    #[test]
    fn tonemap_params_sanitizes_inside_range_is_identity() {
        let p = ToneMapParams {
            exposure: 1.0,
            contrast: 1.5,
            saturation: 0.5,
            gamma: 2.2,
            ..Default::default()
        };
        assert_eq!(p.sanitized(), p);
    }

    #[test]
    fn tonemap_params_sanitizes_operator_and_white_point() {
        let bad = ToneMapParams {
            white_point: f32::NAN,
            ..Default::default()
        };
        let s = bad.sanitized();
        assert_eq!(s.operator, ToneMapOperator::Classic);
        assert_eq!(s.white_point, default_tm_white_point());
        let clamped = ToneMapParams {
            operator: ToneMapOperator::ExtendedReinhard,
            white_point: 1e6,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(clamped.operator, ToneMapOperator::ExtendedReinhard);
        assert_eq!(clamped.white_point, ToneMapParams::WHITE_POINT_MAX);
    }

    /// Verbatim copy of the pre-operator fixed tone-map pipeline
    /// (exposure -> Reinhard-like x/(1+x) -> S-curve contrast -> saturation
    /// -> gamma), kept as the byte-identical golden reference for
    /// [`ToneMapOperator::Classic`].
    fn legacy_fixed_tonemap_pixel(
        rgb_linear: [f32; 3],
        exposure: f32,
        contrast: f32,
        saturation: f32,
        gamma: f32,
    ) -> [f32; 3] {
        let scale = 2.0f32.powf(exposure);
        let mut r = rgb_linear[0] * scale;
        let mut g = rgb_linear[1] * scale;
        let mut b = rgb_linear[2] * scale;

        r = r.max(0.0) / (1.0 + r.max(0.0));
        g = g.max(0.0) / (1.0 + g.max(0.0));
        b = b.max(0.0) / (1.0 + b.max(0.0));

        let apply_contrast = |v: f32, c: f32| {
            if (c - 1.0).abs() < 1e-6 {
                return v;
            }
            let v = v.clamp(0.0, 1.0);
            if v < 0.5 {
                0.5 * (2.0 * v).powf(c)
            } else {
                1.0 - 0.5 * (2.0 * (1.0 - v)).powf(c)
            }
        };
        r = apply_contrast(r, contrast);
        g = apply_contrast(g, contrast);
        b = apply_contrast(b, contrast);

        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r = luma + saturation * (r - luma);
        g = luma + saturation * (g - luma);
        b = luma + saturation * (b - luma);

        if (gamma - 2.2).abs() > 1e-6 {
            let inv = 1.0 / (gamma / 2.2);
            r = r.clamp(0.0, 1.0).powf(inv);
            g = g.clamp(0.0, 1.0).powf(inv);
            b = b.clamp(0.0, 1.0).powf(inv);
        }

        [r, g, b]
    }

    #[test]
    fn tonemap_default_operator_is_bit_identical_to_legacy_pipeline() {
        let param_sets = [
            ToneMapParams::default(),
            ToneMapParams {
                exposure: 1.5,
                contrast: 1.8,
                saturation: 0.6,
                gamma: 1.4,
                ..Default::default()
            },
            ToneMapParams {
                exposure: -2.0,
                contrast: 0.5,
                saturation: 1.4,
                gamma: 2.6,
                ..Default::default()
            },
        ];
        let mut inputs: Vec<[f32; 3]> = (0..=255)
            .map(|idx| {
                let t = idx as f32 / 255.0;
                [t * 20.0 - 5.0, t * 3.0 - 1.0, t * t * 200.0]
            })
            .collect();
        inputs.push([0.0, 0.0, 0.0]);
        inputs.push([f32::INFINITY, 0.0, -f32::INFINITY]);

        for params in &param_sets {
            let p = params.sanitized();
            for rgb in &inputs {
                let got =
                    apply_tonemap_to_pixel_with_mode(*rgb, params, ToneMapApplicationMode::Full);
                let want =
                    legacy_fixed_tonemap_pixel(*rgb, p.exposure, p.contrast, p.saturation, p.gamma);
                for ch in 0..3 {
                    assert_eq!(
                        got[ch].to_bits(),
                        want[ch].to_bits(),
                        "channel {ch} mismatch for input {rgb:?} params {params:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn tonemap_default_operator_hdr_buffer_is_byte_identical_to_legacy() {
        // Small synthetic HDR radiance buffer spanning under-/mid-/over-exposed values.
        let mut radiance = ImageBuffer::<Rgb<f32>, Vec<f32>>::new(5, 2);
        for (idx, pixel) in radiance.pixels_mut().enumerate() {
            let t = idx as f32 / 9.0;
            *pixel = Rgb([t * 12.0 - 1.0, t * 4.0, t.powi(3) * 30.0]);
        }

        let out = apply_tonemap(&radiance, &ToneMapParams::default()).to_rgba8();
        for (x, y, pixel) in out.enumerate_pixels() {
            let src = radiance.get_pixel(x, y).0;
            let want = legacy_fixed_tonemap_pixel(src, 0.0, 1.0, 1.0, 2.2);
            let expected = [
                linear_to_srgb_u8(want[0]),
                linear_to_srgb_u8(want[1]),
                linear_to_srgb_u8(want[2]),
                255,
            ];
            assert_eq!(pixel.0, expected, "pixel ({x},{y})");
        }
    }

    #[test]
    fn tonemap_operator_anchors() {
        let wp = default_tm_white_point();
        // Extended Reinhard maps exactly the white point to display 1.0.
        assert_eq!(
            tonemap_operator_curve(wp, ToneMapOperator::ExtendedReinhard, wp),
            1.0
        );
        // Hable maps its published linear white point (11.2) to exactly 1.0.
        assert_eq!(
            tonemap_operator_curve(11.2, ToneMapOperator::FilmicHable, wp),
            1.0
        );
        // At zero all curves are (numerically) black.
        for op in [
            ToneMapOperator::Classic,
            ToneMapOperator::ExtendedReinhard,
            ToneMapOperator::FilmicHable,
        ] {
            assert!(tonemap_operator_curve(0.0, op, wp).abs() < 1e-6);
        }
        // Classic maps scene-linear 1.0 to mid-gray 0.5 exactly.
        assert_eq!(
            tonemap_operator_curve(1.0, ToneMapOperator::Classic, wp),
            0.5
        );
    }

    #[test]
    fn tonemap_operator_golden_pixels() {
        // Golden pins computed independently (f64) from the published curve
        // formulas with default finishing params (contrast=1, saturation=1,
        // gamma=2.2 skipped); tolerance covers f32 evaluation rounding.
        let eps = 1e-5;
        let cases: [(ToneMapOperator, f32, [f32; 3], [f32; 3]); 10] = [
            // (operator, white_point, input, expected)
            (ToneMapOperator::Classic, 4.0, [0.25; 3], [0.2; 3]),
            (ToneMapOperator::Classic, 4.0, [1.0; 3], [0.5; 3]),
            (ToneMapOperator::Classic, 4.0, [4.0; 3], [0.8; 3]),
            (ToneMapOperator::Classic, 4.0, [16.0; 3], [0.941_176_5; 3]),
            (
                ToneMapOperator::ExtendedReinhard,
                4.0,
                [0.25; 3],
                [0.203_125; 3],
            ),
            (
                ToneMapOperator::ExtendedReinhard,
                4.0,
                [1.0; 3],
                [0.531_25; 3],
            ),
            (ToneMapOperator::ExtendedReinhard, 4.0, [4.0; 3], [1.0; 3]),
            // Hable (Uncharted 2), normalized to white=11.2.
            (ToneMapOperator::FilmicHable, 4.0, [0.25; 3], [0.091_642; 3]),
            (
                ToneMapOperator::FilmicHable,
                4.0,
                [1.0; 3],
                [0.304_300_6; 3],
            ),
            (ToneMapOperator::FilmicHable, 4.0, [4.0; 3], [0.713_238; 3]),
        ];
        for (operator, white_point, input, expected) in cases {
            let params = ToneMapParams {
                operator,
                white_point,
                ..Default::default()
            };
            let got =
                apply_tonemap_to_pixel_with_mode(input, &params, ToneMapApplicationMode::Full);
            for ch in 0..3 {
                assert_relative_eq!(got[ch], expected[ch], epsilon = eps);
            }
        }
    }

    #[test]
    fn tonemap_operator_golden_colored_pixel() {
        // Colored pin: input (0.25, 0.5, 2.0) through each operator with
        // default finishing params.
        let input = [0.25, 0.5, 2.0];
        let expected: [(ToneMapOperator, [f32; 3]); 3] = [
            (ToneMapOperator::Classic, [0.2, 0.333_333_3, 0.666_666_7]),
            (
                ToneMapOperator::ExtendedReinhard,
                [0.203_125, 0.343_75, 0.75],
            ),
            (
                ToneMapOperator::FilmicHable,
                [0.091_642, 0.171_969_6, 0.492_918_5],
            ),
        ];
        for (operator, expected) in expected {
            let params = ToneMapParams {
                operator,
                ..Default::default()
            };
            let got =
                apply_tonemap_to_pixel_with_mode(input, &params, ToneMapApplicationMode::Full);
            for ch in 0..3 {
                assert_relative_eq!(got[ch], expected[ch], epsilon = 1e-5);
            }
        }
    }

    #[test]
    fn tonemap_white_point_parameter_changes_shoulder() {
        let input = [1.0; 3];
        let mut narrow = ToneMapParams {
            operator: ToneMapOperator::ExtendedReinhard,
            white_point: 1.0,
            ..Default::default()
        };
        let mut wide = ToneMapParams {
            operator: ToneMapOperator::ExtendedReinhard,
            white_point: 16.0,
            ..Default::default()
        };
        let a = apply_tonemap_to_pixel(input, &narrow);
        let b = apply_tonemap_to_pixel(input, &wide);
        assert!(
            a[0] > b[0],
            "tighter white point must brighten: a={a:?} b={b:?}"
        );
        // Both are deterministic through sanitization.
        narrow = narrow.sanitized();
        wide = wide.sanitized();
        assert_eq!(narrow.white_point, 1.0);
        assert_eq!(wide.white_point, 16.0);
    }

    #[test]
    fn tonemap_params_serde_defaults_preserve_historical_meaning() {
        // A pre-operator serialized ToneMapParams must load as the classic
        // operator with the default white point.
        let legacy_json = r#"{"exposure":1.0,"contrast":1.5,"saturation":0.8,"gamma":2.2}"#;
        let parsed: ToneMapParams = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.exposure, 1.0);
        assert_eq!(parsed.contrast, 1.5);
        assert_eq!(parsed.saturation, 0.8);
        assert_eq!(parsed.gamma, 2.2);
        assert_eq!(parsed.operator, ToneMapOperator::Classic);
        assert_eq!(parsed.white_point, default_tm_white_point());

        // New fields round-trip with snake_case operator names.
        let full = ToneMapParams {
            operator: ToneMapOperator::FilmicHable,
            white_point: 8.0,
            ..Default::default()
        };
        let json = serde_json::to_string(&full).unwrap();
        assert!(
            json.contains("\"operator\":\"filmic_hable\""),
            "json={json}"
        );
        let back: ToneMapParams = serde_json::from_str(&json).unwrap();
        assert_eq!(back, full);
    }

    #[test]
    fn exposure_only_preview_mode_only_applies_hdr_scaling() {
        let params = ToneMapParams {
            exposure: 1.0,
            contrast: 1.8,
            saturation: 0.2,
            gamma: 1.1,
            ..Default::default()
        };
        let rgb = [0.25, 0.5, 1.0];
        let got =
            apply_tonemap_to_pixel_with_mode(rgb, &params, ToneMapApplicationMode::ExposureOnly);
        assert_eq!(got, [0.5, 1.0, 2.0]);
    }

    #[test]
    fn hdr_exposure_delta_targets_mid_gray_luminance() {
        let rgb = [0.09, 0.18, 0.36];
        let delta =
            hdr_exposure_delta_for_target(rgb, HdrExposureDropperMode::MidGray, 0.18).unwrap();
        let adjusted = apply_exposure_scale_to_pixel(rgb, delta);
        let metric = hdr_exposure_sample_metric(adjusted, HdrExposureDropperMode::MidGray);
        assert!((metric - 0.18).abs() < 1e-5);
    }

    #[test]
    fn hdr_exposure_delta_targets_highlight_level() {
        let rgb = [0.25, 0.5, 2.0];
        let delta =
            hdr_exposure_delta_for_target(rgb, HdrExposureDropperMode::Highlight, 1.0).unwrap();
        let adjusted = apply_exposure_scale_to_pixel(rgb, delta);
        let metric = hdr_exposure_sample_metric(adjusted, HdrExposureDropperMode::Highlight);
        assert!((metric - 1.0).abs() < 1e-5);
    }

    #[test]
    fn hdr_exposure_delta_rejects_zero_or_invalid_samples() {
        assert!(hdr_exposure_delta_for_target(
            [0.0, 0.0, 0.0],
            HdrExposureDropperMode::MidGray,
            0.18,
        )
        .is_none());
        assert!(hdr_exposure_delta_for_target(
            [1.0, 1.0, 1.0],
            HdrExposureDropperMode::MidGray,
            0.0,
        )
        .is_none());
    }

    #[test]
    fn raw_motion_merge_rejects_disagreeing_donor_and_keeps_stationary_signal() {
        let image = |v: f32| {
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(1, 1, image::Rgb([v; 3])))
        };
        let reference = image(0.2);
        let moving = image(0.6); // 0.3 after exposure normalization
        let still = image(0.4); // 0.2 after exposure normalization
        let exposures = [1.0, 2.0];
        let merge = |donor: &DynamicImage| {
            merge_raw_to_radiance_motion_rejected_refs(
                &[&reference, donor],
                &exposures,
                InputDecodePolicy::AssumeLinear,
                None,
                None,
            )
            .unwrap()
            .get_pixel(0, 0)[0]
        };
        assert!((merge(&moving) - 0.2).abs() < 1e-6);
        assert!((merge(&still) - 0.2).abs() < 1e-6);
        let legacy = merge_to_radiance_registered_refs(
            &[&reference, &moving],
            &exposures,
            InputDecodePolicy::AssumeLinear,
            None,
            None,
        )
        .unwrap()
        .get_pixel(0, 0)[0];
        assert!(legacy > 0.2);
    }

    #[test]
    fn raw_motion_merge_uses_sensor_flags_at_registered_coordinates() {
        let image =
            |v| DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(2, 1, image::Rgb([v; 3])));
        let reference = image(0.2);
        let donor = image(0.6);
        let images = [&reference, &donor];
        let clip = crate::raw::SensorClipping(
            image::GrayImage::from_raw(2, 1, vec![0, 1]).unwrap(),
            false,
        );
        let merge = |transforms: &[BracketTransform]| {
            merge_raw_to_radiance_with_sensor_clipping(
                &images,
                &[1.0, 2.0],
                InputDecodePolicy::AssumeLinear,
                None,
                Some(transforms),
                &[None, Some(&clip)],
            )
            .unwrap()
        };
        let identity = BracketTransform::IDENTITY;
        let direct = merge(&[identity, identity]);
        assert!((direct.get_pixel(0, 0)[0] - 0.2).abs() < 1e-6);
        assert!(direct.get_pixel(1, 0)[0] > 0.2);
        let translated = BracketTransform([1.0, 0.0, 0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        let shifted = merge(&[identity, translated]);
        assert_eq!(shifted.get_pixel(0, 0), direct.get_pixel(1, 0));
    }

    #[test]
    fn raw_motion_merge_transitions_smoothly_across_discrepancy_threshold() {
        let image = |v: f32| {
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(1, 1, image::Rgb([v; 3])))
        };
        let reference = image(0.2);
        let merge = |ev: f32| {
            let donor = image(0.4 * 2.0_f32.powf(ev));
            merge_raw_to_radiance_motion_rejected_refs(
                &[&reference, &donor],
                &[1.0, 2.0],
                InputDecodePolicy::AssumeLinear,
                None,
                None,
            )
            .unwrap()
            .get_pixel(0, 0)[0]
        };
        assert!(merge(0.25) > 0.2);
        assert!((merge(0.36) - 0.2).abs() < 1e-6);
        assert!((merge(0.2501) - merge(0.25)).abs() < 0.0001);
    }

    #[test]
    fn raw_motion_merge_defers_to_legacy_when_reference_is_unreliable() {
        let image = |v: f32| {
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(1, 1, image::Rgb([v; 3])))
        };
        for reference in [image(0.01), image(0.95)] {
            let donor = image(0.4);
            let images = [&reference, &donor];
            let legacy = merge_to_radiance_registered_refs(
                &images,
                &[1.0, 2.0],
                InputDecodePolicy::AssumeLinear,
                None,
                None,
            )
            .unwrap();
            let motion = merge_raw_to_radiance_motion_rejected_refs(
                &images,
                &[1.0, 2.0],
                InputDecodePolicy::AssumeLinear,
                None,
                None,
            )
            .unwrap();
            assert_eq!(legacy.as_raw(), motion.as_raw());
        }
    }

    #[test]
    fn raw_motion_merge_does_not_classify_dark_or_clipped_donors_as_motion() {
        let image = |v: f32| {
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(1, 1, image::Rgb([v; 3])))
        };
        let reference = image(0.2);
        for donor in [image(0.01), image(0.96)] {
            let images = [&reference, &donor];
            let legacy = merge_to_radiance_registered_refs(
                &images,
                &[1.0, 2.0],
                InputDecodePolicy::AssumeLinear,
                None,
                None,
            )
            .unwrap();
            let motion = merge_raw_to_radiance_motion_rejected_refs(
                &images,
                &[1.0, 2.0],
                InputDecodePolicy::AssumeLinear,
                None,
                None,
            )
            .unwrap();
            assert_eq!(legacy.as_raw(), motion.as_raw());
        }
    }

    #[test]
    fn merge_to_radiance_rejects_invalid_exposure_values() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            1,
            1,
            image::Rgba([10, 20, 30, 255]),
        ));
        let images = vec![img.clone(), img];

        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let err =
                merge_to_radiance_with_decode(&images, &[1.0, bad], InputDecodePolicy::AssumeSRGB)
                    .unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("invalid exposure_values"), "msg={msg}");
        }
    }

    #[test]
    fn merge_to_radiance_respects_input_decode_linear_u8() {
        // A mid-gray u8 interpreted as linear should map to ~0.5 in linear.
        // If wrongly decoded as sRGB, it would be ~0.215.
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            1,
            1,
            image::Rgb([128, 128, 128]),
        ));
        let radiance =
            merge_to_radiance_with_decode(&[img], &[1.0], InputDecodePolicy::AssumeLinear).unwrap();
        let p = radiance.get_pixel(0, 0).0;
        assert!((p[0] - 128.0 / 255.0).abs() < 1e-6, "p0={}", p[0]);
    }

    #[test]
    fn response_curve_asset_roundtrip_and_hash_are_stable() {
        let mut asset = ResponseCurveAssetV1::identity("curve-1", "Curve 1");
        asset.camera_model_key = Some("canon::eos-r5".to_string());
        asset.provenance.source_kind = ResponseCurveSourceKindV1::EstimatedBracketSet;
        asset.provenance.source_label = Some("dataset://hdr/bracket-a".to_string());
        asset.provenance.tool_version = "0.1.0".to_string();
        asset.refresh_content_hash();
        asset.validate_basic().unwrap();

        let json = serde_json::to_string_pretty(&asset).unwrap();
        let decoded: ResponseCurveAssetV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(asset, decoded);
        assert_eq!(
            asset.payload_hash().unwrap(),
            decoded.payload_hash().unwrap()
        );
    }

    #[test]
    fn estimate_response_curve_is_deterministic() {
        let exposures = [1.0, 4.0, 16.0];
        let scene: Vec<f32> = (0..64)
            .map(|idx| 0.01 + (idx as f32 / 63.0).powf(1.7) * 0.98)
            .collect();
        let images: Vec<DynamicImage> = exposures
            .iter()
            .map(|&ev| {
                let mut img = image::RgbImage::new(scene.len() as u32, 1);
                for (x, &radiance) in scene.iter().enumerate() {
                    let encoded = gamma_encode_u8((radiance * ev).clamp(0.0, 1.0), 2.0);
                    img.put_pixel(x as u32, 0, image::Rgb([encoded, encoded, encoded]));
                }
                DynamicImage::ImageRgb8(img)
            })
            .collect();

        let a = estimate_response_curve_from_bracketed_set(
            &images,
            &exposures,
            Some("sony::a7c"),
            Some("dataset://synthetic-a"),
            "0.1.0",
        )
        .unwrap();
        let b = estimate_response_curve_from_bracketed_set(
            &images,
            &exposures,
            Some("sony::a7c"),
            Some("dataset://synthetic-a"),
            "0.1.0",
        )
        .unwrap();

        assert_eq!(
            a.asset.provenance.content_hash,
            b.asset.provenance.content_hash
        );
        assert_eq!(a.asset.channels, b.asset.channels);
        assert_eq!(a.metrics, b.metrics);
        assert!(a.metrics.coverage > 0.15, "metrics={:?}", a.metrics);
        assert!(a.metrics.warnings.is_empty(), "metrics={:?}", a.metrics);
    }

    #[test]
    fn estimate_response_curve_warns_and_falls_back_when_data_is_insufficient() {
        let dark =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([8, 8, 8])));
        let bright =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([9, 9, 9])));

        let estimate = estimate_response_curve_from_bracketed_set(
            &[dark, bright],
            &[1.0, 1.1],
            Some("flat::camera"),
            Some("dataset://flat"),
            "0.1.0",
        )
        .unwrap();

        assert!(
            estimate
                .metrics
                .warnings
                .iter()
                .any(|warning| warning.contains("falling back to identity")
                    || warning.contains("insufficient")),
            "warnings={:?}",
            estimate.metrics.warnings
        );
        let identity = identity_response_curve_samples();
        match estimate.asset.channels {
            ResponseCurveChannelsV1::Mono { samples } => assert_eq!(samples, identity),
            _ => panic!("expected mono curve"),
        }
    }

    #[test]
    fn merge_to_radiance_with_response_curve_beats_naive_linear_decode() {
        let exposures = [1.0, 4.0];
        let scene: Vec<f32> = (0..64)
            .map(|idx| 0.02 + (idx as f32 / 63.0).powf(1.8) * 0.94)
            .collect();
        let images: Vec<DynamicImage> = exposures
            .iter()
            .map(|&ev| {
                let mut img = image::RgbImage::new(scene.len() as u32, 1);
                for (x, &radiance) in scene.iter().enumerate() {
                    let encoded = gamma_encode_u8((radiance * ev).clamp(0.0, 1.0), 2.0);
                    img.put_pixel(x as u32, 0, image::Rgb([encoded, encoded, encoded]));
                }
                DynamicImage::ImageRgb8(img)
            })
            .collect();

        let mut manual_curve = ResponseCurveAssetV1::identity("gamma2", "Gamma 2");
        manual_curve.channels = ResponseCurveChannelsV1::Mono {
            samples: (0..RESPONSE_CURVE_SAMPLE_COUNT)
                .map(|idx| {
                    let v = idx as f32 / (RESPONSE_CURVE_SAMPLE_COUNT as f32 - 1.0);
                    v * v
                })
                .collect(),
        };
        manual_curve.refresh_content_hash();
        let naive =
            merge_to_radiance_with_decode(&images, &exposures, InputDecodePolicy::AssumeLinear)
                .unwrap();
        let corrected = merge_to_radiance_with_decode_and_curves(
            &images,
            &exposures,
            InputDecodePolicy::AssumeLinear,
            Some(&[Some(manual_curve.clone()), Some(manual_curve)]),
        )
        .unwrap();

        let naive_err: f32 = scene
            .iter()
            .enumerate()
            .map(|(idx, target)| (naive.get_pixel(idx as u32, 0)[0] - target).abs())
            .sum();
        let corrected_err: f32 = scene
            .iter()
            .enumerate()
            .map(|(idx, target)| (corrected.get_pixel(idx as u32, 0)[0] - target).abs())
            .sum();
        assert!(
            corrected_err < naive_err,
            "naive={naive_err} corrected={corrected_err}"
        );
    }
}
