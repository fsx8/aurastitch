mod dng;
mod dng_profile;
mod dng_restart_jpeg;
mod legacy;
mod ljpeg;
pub(crate) mod sensor;
mod tiff_ifd;

use crate::Error;
use image::{DynamicImage, ImageBuffer, Rgb};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Noise reduction mode for RAW preprocessing.
///
/// `Legacy` (the serde default) keeps the historical behavior: the
/// `noise_reduction` bool selects between no-op and the fixed 3x3
/// per-channel median filter, byte-identical to earlier releases. The
/// explicit strength levels select a deterministic edge-aware bilateral
/// filter and take precedence over the bool.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum RawNoiseReduction {
    #[default]
    Legacy,
    Off,
    Low,
    Medium,
    High,
}

/// Chromatic aberration removal strategy for RAW preprocessing.
///
/// `LegacyFixed` (the serde default) keeps the historical behavior: the
/// `ca_removal` bool selects between no-op and the fixed radial scales
/// (k_r = 1.0005, k_b = 0.9995). `Adaptive` estimates per-channel radial
/// scales from the image itself; `Manual` applies explicit scale overrides.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum RawCaMode {
    #[default]
    LegacyFixed,
    Adaptive,
    Manual,
}

/// Manual per-channel radial scale overrides for [`RawCaMode::Manual`].
/// The persisted values are OFFSETS added to 1.0 (matching the CLI's
/// `--raw-ca-scales` semantics): the applied sampling scale is
/// `1.0 + value`, so 0 means "no change", positive values pull outer
/// samples inward (the legacy fixed path is +0.0005 red / -0.0005 blue).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
pub struct RawCaManualScales {
    pub r: f64,
    pub b: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct RawPreprocessParams {
    pub noise_reduction: bool,
    pub ca_removal: bool,
    /// Strength-controlled noise reduction; `Legacy` honors `noise_reduction`.
    #[serde(default)]
    pub noise_reduction_strength: RawNoiseReduction,
    /// CA removal strategy; `LegacyFixed` honors `ca_removal`.
    #[serde(default)]
    pub ca_mode: RawCaMode,
    /// Manual radial scales for [`RawCaMode::Manual`].
    #[serde(default)]
    pub ca_manual_scales: RawCaManualScales,
    /// Reconstruct clipped highlights before demosaic (ratio method from
    /// unclipped neighbor channels). Default off — historical behavior.
    #[serde(default)]
    pub highlight_recovery: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddedLensProfile {
    /// Radial distortion series coefficients.
    ///
    /// `distortion[i]` is the coefficient of `r^(2*(i+1))` in the forward map
    /// `r_out = r * (1 + sum_i distortion[i] * r^(2*(i+1)))`, where `r` is the
    /// pixel radius normalized to 1.0 at the image half-diagonal.
    pub distortion: Vec<f64>,
    /// Radial vignetting series coefficients.
    ///
    /// `vignetting[i]` is the coefficient of `r^(2*i)` in the per-channel
    /// attenuation `a(r) = 1 + sum_i vignetting[i] * r^(2*i)`, clamped to >= 0.
    pub vignetting: Vec<f64>,
    /// Exact DNG `WarpRectilinear` geometry (DNG 1.3 opcode 1, usually in
    /// OpcodeList3). When set, the decoder applies it as the spec defines it
    /// and ignores `distortion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rectilinear_warp: Option<DngRectilinearWarp>,
}

/// DNG `WarpRectilinear` parameters, applied as the spec's destination-to-
/// source map. For each output pixel, with `(dx, dy)` its offset from the
/// optical center divided by the largest center-to-corner distance and
/// `r^2 = dx^2 + dy^2`:
///
/// ```text
/// f  = k0 + k1*r^2 + k2*r^4 + k3*r^6
/// sx = cx + m * (f*dx + kt0*2*dx*dy + kt1*(r^2 + 2*dx^2))
/// sy = cy + m * (f*dy + kt1*2*dx*dy + kt0*(r^2 + 2*dy^2))
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DngRectilinearWarp {
    /// Per-plane coefficients: one plane warps all channels; three planes
    /// warp R, G and B separately (lateral chromatic aberration).
    pub planes: Vec<DngWarpPlane>,
    /// Optical center as a fraction of the image width and height.
    pub center: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DngWarpPlane {
    /// Radial coefficients k0..k3.
    pub radial: [f64; 4],
    /// Tangential coefficients kt0, kt1.
    pub tangential: [f64; 2],
}

pub struct RawProcessor;

const RAW_EXTENSIONS: &[&str] = &[
    "3fr", "ari", "arw", "bay", "cap", "cr2", "cr3", "crm", "crw", "dcr", "dcs", "dng", "erf",
    "fff", "iiq", "k25", "kdc", "mdc", "mef", "mos", "mrw", "nef", "nrw", "orf", "ori", "pef",
    "ptx", "pxn", "qtk", "raf", "raw", "rdc", "rw2", "rwl", "sr2", "srf", "srw", "x3f",
];

const NON_DNG_RAW_CONVERT_GUIDANCE: &str = "If this camera model or RAW compression mode (such as Canon C-RAW or Nikon High Efficiency NEF) is not yet supported, convert the file to DNG first (for example with Adobe DNG Converter) and retry.";

// `SensorImage` uses RGBE slots; the unused E slot of three-color cameras
// is normally NaN. Camera multipliers can also be unnormalized integers.
fn normalized_white_balance(as_shot: [f32; 4], neutral: [f32; 4], channels: usize) -> [f32; 4] {
    let mut wb = if as_shot[..channels]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
    {
        as_shot
    } else {
        neutral
    };
    let green = if wb[1].is_finite() && wb[1] > 0.0 {
        wb[1]
    } else {
        1.0
    };
    for v in &mut wb {
        *v = if v.is_finite() && *v > 0.0 {
            *v / green
        } else {
            1.0
        };
    }
    wb
}

/// Per CFA color: black level and the normalization range of `develop`.
fn mosaic_levels(raw: &sensor::SensorImage) -> [(f32, f32); 4] {
    std::array::from_fn(|color| {
        let black = raw.blacklevels[color] as f32;
        let white = raw.whitelevels[color] as f32;
        (black, (white - black).max(1.0))
    })
}

fn camera_white_balance(raw: &sensor::SensorImage) -> [f32; 4] {
    let has_fourth = raw.cpp != 3
        && (0..raw.cfa.height).any(|y| (0..raw.cfa.width).any(|x| raw.cfa.color_at(y, x) == 3));
    normalized_white_balance(
        raw.wb_coeffs,
        raw.neutralwb(),
        if has_fourth { 4 } else { 3 },
    )
}

/// A RAW file's metadata (dimensions, orientation, white balance, color
/// matrices, make/model) without decoding the sensor data.
pub(crate) fn decode_raw_metadata(path: &Path) -> Result<sensor::SensorImage, String> {
    let bytes = crate::input_guard::read_regular_file(path).map_err(|e| e.to_string())?;
    if dng::is_dng(&bytes) {
        dng::decode(&bytes, true)
    } else {
        legacy::decode_metadata(bytes)
    }
}

impl RawProcessor {
    pub fn is_raw(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(Self::is_raw_extension)
    }

    pub fn is_raw_extension(ext: &str) -> bool {
        let ext = ext.to_ascii_lowercase();
        RAW_EXTENSIONS.contains(&ext.as_str())
    }

    /// True for primary linear-RGB DNG data with no authored black rendering.
    /// Inspect the directory without re-decoding the stitched source.
    pub fn permits_linear_shadow_rendering(path: &Path) -> bool {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
            && dng_restart_jpeg::permits_linear_shadow_rendering(path)
    }

    pub fn extract_metadata(
        path: &Path,
    ) -> Result<(crate::exif::ExifSummary, Option<EmbeddedLensProfile>), Error> {
        // No readable EXIF leaves `has_exif` false, so lens heuristics report
        // it instead of treating the RAW-derived fields below as parsed EXIF.
        let mut summary = crate::exif::read_exif_summary(path)?.unwrap_or_default();

        // Best-effort WB Kelvin inference for RAW formats.
        // Many RAW files don't store Kelvin directly in standard EXIF, but they do contain
        // per-channel "as-shot" WB multipliers. We convert the implied neutral point into
        // an approximate correlated color temperature (CCT).
        if summary.white_balance_kelvin.is_none() {
            if let Ok(raw) = decode_raw_metadata(path) {
                let wb = camera_white_balance(&raw);

                // Neutral in camera space is roughly proportional to 1 / wb.
                let inv = [
                    1.0f32 / wb[0],
                    1.0f32 / wb[1],
                    1.0f32 / wb[2],
                    1.0f32 / wb[3],
                ];
                let m = raw.cam_to_xyz_normalized();
                let x = (m[0][0] * inv[0])
                    + (m[0][1] * inv[1])
                    + (m[0][2] * inv[2])
                    + (m[0][3] * inv[3]);
                let y = (m[1][0] * inv[0])
                    + (m[1][1] * inv[1])
                    + (m[1][2] * inv[2])
                    + (m[1][3] * inv[3]);
                let z = (m[2][0] * inv[0])
                    + (m[2][1] * inv[1])
                    + (m[2][2] * inv[2])
                    + (m[2][3] * inv[3]);
                let sum = x + y + z;
                if sum.is_finite() && sum > 1e-9 {
                    let cx = x / sum;
                    let cy = y / sum;
                    // McCamy's approximation.
                    let denom = (cy - 0.1858) as f64;
                    if denom.abs() > 1e-9 {
                        let n = ((cx as f64) - 0.3320) / denom;
                        let cct = 449.0 * n * n * n + 3525.0 * n * n + 6823.3 * n + 5520.33;
                        if cct.is_finite() {
                            let k = (cct.round() as i64).clamp(1000, 40000) as u32;
                            summary.white_balance_kelvin = Some(k);
                        }
                    }
                }

                if summary.make_name.is_none() {
                    let make = crate::exif::normalize_camera_make(raw.make.clone());
                    summary.make_name = Some(make);
                    summary.provenance.make_name = crate::exif::MetadataValueSource::Raw;
                }
                if summary.model_name.is_none() {
                    let model = crate::exif::normalize_camera_model(raw.model.clone());
                    summary.model_name = Some(model);
                    summary.provenance.model_name = crate::exif::MetadataValueSource::Raw;
                }
            }
        }

        // embedded lens profiles are detected from DNG opcode lists
        // (OpcodeList1/OpcodeList2, tags 51008/51009). WarpRectilinear packets
        // within the applier contract map to a profile; formats without
        // embedded profiles or packets outside the contract yield None.
        let lens_profile = crate::dng_opcodes::embedded_lens_profile_from_file(path);

        Ok((summary, lens_profile))
    }

    pub fn process_to_f32(
        path: &Path,
        params: &RawPreprocessParams,
        lens_profile: Option<&EmbeddedLensProfile>,
    ) -> Result<DynamicImage, Error> {
        Ok(Self::process_to_f32_developed(path, params, lens_profile)?.image)
    }

    /// Decode with camera white balance and report the pre-matrix clip levels.
    pub fn process_to_f32_developed(
        path: &Path,
        params: &RawPreprocessParams,
        lens_profile: Option<&EmbeddedLensProfile>,
    ) -> Result<RawDeveloped, Error> {
        Self::develop(path, params, lens_profile, None, true).map(|(developed, _)| developed)
    }

    /// Decode without the DNG lens-shading GainMaps, for feature matching
    /// only (`alignment::pipeline`, ADR-0049). `None` when the file carries
    /// no GainMap, so the normal decode is already unshaded.
    pub fn process_to_f32_without_lens_shading(
        path: &Path,
        params: &RawPreprocessParams,
        lens_profile: Option<&EmbeddedLensProfile>,
    ) -> Result<Option<DynamicImage>, Error> {
        if crate::dng_opcodes::raw_gain_maps_from_file(path).is_empty() {
            return Ok(None);
        }
        let (developed, _) = Self::develop(path, params, lens_profile, None, false)?;
        Ok(Some(developed.image))
    }

    /// Capture near-clipping in normalized sensor coordinates, before
    /// highlight recovery, white balance and working-space conversion.
    pub fn process_to_f32_with_sensor_clipping(
        path: &Path,
        params: &RawPreprocessParams,
        lens_profile: Option<&EmbeddedLensProfile>,
        threshold: f64,
    ) -> Result<(DynamicImage, SensorClipping), Error> {
        let (developed, clipping) =
            Self::develop(path, params, lens_profile, Some(threshold), true)?;
        Ok((
            developed.image,
            SensorClipping(
                clipping.expect("requested clipping map"),
                developed.lens_shading_applied,
            ),
        ))
    }

    fn develop(
        path: &Path,
        params: &RawPreprocessParams,
        lens_profile: Option<&EmbeddedLensProfile>,
        threshold: Option<f64>,
        lens_shading: bool,
    ) -> Result<(RawDeveloped, Option<image::GrayImage>), Error> {
        use rayon::prelude::*;
        let raw = dng_restart_jpeg::decode(path).map_err(|e| {
            let is_dng = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"));
            let detail = if is_dng {
                format!("RAW decode error: {e}")
            } else {
                format!("RAW decode error: {e}. {NON_DNG_RAW_CONVERT_GUIDANCE}")
            };
            Error::DecodeImage {
                path: path.to_path_buf(),
                source: image::ImageError::Decoding(image::error::DecodingError::new(
                    image::error::ImageFormatHint::Unknown,
                    detail,
                )),
            }
        })?;

        let width = raw.width;
        let height = raw.height;
        // DNG lens shading (OpcodeList2 GainMaps, phone DNGs): applied to the
        // linearized data before demosaic, as the DNG pipeline defines it.
        // The clipping mask is taken first, so it still describes the
        // sensor; gains are not clamped, so shaded corners keep headroom.
        let gain_maps = if lens_shading {
            crate::dng_opcodes::raw_gain_maps_from_file(path)
        } else {
            Vec::new()
        };
        let [crop_top, crop_right, crop_bottom, crop_left] = raw.crops;
        let active = [
            crop_top,
            crop_left,
            height.saturating_sub(crop_top + crop_bottom),
            width.saturating_sub(crop_left + crop_right),
        ];

        // Choose white balance coefficients.
        let wb = camera_white_balance(&raw);

        let cfa = raw.cfa.clone();
        let mut clipping = threshold.map(|_| image::GrayImage::new(width as u32, height as u32));
        let mut data = if raw.cpp == 3 {
            // Some decoders output already-demosaiced RGB. Normalize per channel and apply WB.
            let mut out = vec![0.0f32; width * height * 3];
            match &raw.data {
                sensor::SensorData::Integer(v) => {
                    if v.len() != width * height * 3 {
                        return Err(Error::InvalidRawData {
                            path: path.to_path_buf(),
                            message: format!(
                                "RAW data length mismatch: expected {}, got {}",
                                width * height * 3,
                                v.len()
                            ),
                        });
                    }
                    for i in 0..(width * height) {
                        for c in 0..3 {
                            let black = raw.blacklevels[c] as f32;
                            let white = raw.whitelevels[c] as f32;
                            let range = (white - black).max(1.0);
                            let v0 = (v[i * 3 + c] as f32 - black) / range;
                            if let (Some(mask), Some(threshold)) = (&mut clipping, threshold) {
                                mask.as_mut()[i] |=
                                    u8::from(!v0.is_finite() || f64::from(v0) >= threshold);
                            }
                            out[i * 3 + c] = v0 * wb[c];
                        }
                    }
                }
                sensor::SensorData::Float(v) => {
                    if v.len() != width * height * 3 {
                        return Err(Error::InvalidRawData {
                            path: path.to_path_buf(),
                            message: format!(
                                "RAW data length mismatch: expected {}, got {}",
                                width * height * 3,
                                v.len()
                            ),
                        });
                    }
                    for i in 0..(width * height) {
                        for c in 0..3 {
                            let black = raw.blacklevels[c] as f32;
                            let white = raw.whitelevels[c] as f32;
                            let range = (white - black).max(1.0);
                            let v0 = (v[i * 3 + c] - black) / range;
                            if let (Some(mask), Some(threshold)) = (&mut clipping, threshold) {
                                mask.as_mut()[i] |=
                                    u8::from(!v0.is_finite() || f64::from(v0) >= threshold);
                            }
                            out[i * 3 + c] = v0 * wb[c];
                        }
                    }
                }
            }
            if params.highlight_recovery {
                // Post-WB buffer: the sensor clip level for channel c sits at
                // wb[c] in this representation.
                recover_highlights_rgb(&mut out, width, height, &[wb[0], wb[1], wb[2]]);
            }
            for map in &gain_maps {
                map.apply(&mut out, width, active, 3);
            }
            out
        } else {
            // Normalize mosaic values per CFA color using per-color black/white levels.
            // `SensorImage` stores black/white/WB in RGBE order.
            let mut mosaic: Vec<f32> = match &raw.data {
                sensor::SensorData::Integer(v) => {
                    if v.len() != width * height {
                        return Err(Error::InvalidRawData {
                            path: path.to_path_buf(),
                            message: format!(
                                "RAW data length mismatch: expected {}, got {}",
                                width * height,
                                v.len()
                            ),
                        });
                    }
                    let mut out = vec![0.0f32; width * height];
                    let levels = mosaic_levels(&raw);
                    out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
                        for (x, slot) in row.iter_mut().enumerate() {
                            let idx = y * width + x;
                            let (black, range) = levels[cfa.color_at(y, x).min(3)];
                            *slot = (v[idx] as f32 - black) / range;
                        }
                    });
                    out
                }
                sensor::SensorData::Float(v) => {
                    if v.len() != width * height {
                        return Err(Error::InvalidRawData {
                            path: path.to_path_buf(),
                            message: format!(
                                "RAW data length mismatch: expected {}, got {}",
                                width * height,
                                v.len()
                            ),
                        });
                    }
                    let mut out = vec![0.0f32; width * height];
                    let levels = mosaic_levels(&raw);
                    out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
                        for (x, slot) in row.iter_mut().enumerate() {
                            let idx = y * width + x;
                            let (black, range) = levels[cfa.color_at(y, x).min(3)];
                            *slot = (v[idx] - black) / range;
                        }
                    });
                    out
                }
            };

            let mosaic_clipping = threshold.map(|threshold| {
                mosaic
                    .par_iter()
                    .map(|&value| u8::from(!value.is_finite() || f64::from(value) >= threshold))
                    .collect::<Vec<_>>()
            });

            if params.highlight_recovery {
                // Mosaic values are normalized per CFA color, so the sensor
                // clip level sits at 1.0 pre-WB for every plane.
                // Integer DNGs may quantize stored samples to a coarser
                // code step than WhiteLevel (e.g. 4092 against 4095).
                // Tolerate at most three raw codes, capped at 0.1% of range.
                let clip = std::array::from_fn(|c| {
                    let range = raw.whitelevels[c].saturating_sub(raw.blacklevels[c]).max(1) as f32;
                    if matches!(raw.data, sensor::SensorData::Integer(_)) {
                        1.0 - (3.0 / range).min(0.001)
                    } else {
                        1.0
                    }
                });
                recover_highlights_mosaic_with_clip(&mut mosaic, &cfa, width, height, clip);
            }
            for map in &gain_maps {
                map.apply(&mut mosaic, width, active, 1);
            }

            let mut demosaiced = vec![0.0f32; width * height * 3];

            let touched_clipping = std::cell::Cell::new(0);
            let get_val = |xx: usize, yy: usize| -> f32 {
                let xx = xx.min(width - 1);
                let yy = yy.min(height - 1);
                let idx = yy * width + xx;
                let color = cfa.color_at(yy, xx).min(3);
                if let Some(mask) = &mosaic_clipping {
                    touched_clipping.set(touched_clipping.get() | mask[idx]);
                }
                mosaic[idx] * wb[color]
            };

            // Fast path for 2x2 Bayer-like patterns.
            // We demosaic based on the CFA colors at each pixel (not hard-coded RGGB offsets).
            if cfa.width == 2 && cfa.height == 2 {
                // 2026-12-09 render-speed work: rows in parallel, the CFA
                // color from its 2x2 period, and each sample's WB product
                // computed once (the same f32 products and sums as
                // `get_val`, in the same order; byte-identical).
                let period = [
                    [cfa.color_at(0, 0), cfa.color_at(0, 1)],
                    [cfa.color_at(1, 0), cfa.color_at(1, 1)],
                ];
                let color_at = |yy: usize, xx: usize| period[yy & 1][xx & 1];
                let mut weighted = vec![0.0f32; width * height];
                weighted
                    .par_chunks_mut(width)
                    .zip(mosaic.par_chunks(width))
                    .enumerate()
                    .for_each(|(yy, (out, row))| {
                        for (xx, (slot, &value)) in out.iter_mut().zip(row).enumerate() {
                            *slot = value * wb[color_at(yy, xx).min(3)];
                        }
                    });
                let mut mask_rows: Vec<Option<&mut [u8]>> = match clipping.as_mut() {
                    Some(mask) => mask.chunks_mut(width).map(Some).collect(),
                    None => (0..height).map(|_| None).collect(),
                };
                demosaiced
                    .par_chunks_mut(width * 3)
                    .zip(mask_rows.par_iter_mut())
                    .enumerate()
                    .for_each(|(y, (demosaiced, mask_row))| {
                        let touched_clipping = std::cell::Cell::new(0);
                        let fast_val = |xx: usize, yy: usize| -> f32 {
                            let xx = xx.min(width - 1);
                            let yy = yy.min(height - 1);
                            let idx = yy * width + xx;
                            if let Some(mask) = &mosaic_clipping {
                                touched_clipping.set(touched_clipping.get() | mask[idx]);
                            }
                            weighted[idx]
                        };
                        for x in 0..width {
                            touched_clipping.set(0);
                            let i = x * 3;

                            let x_m1 = x.saturating_sub(1);
                            let x_p1 = (x + 1).min(width - 1);
                            let y_m1 = y.saturating_sub(1);
                            let y_p1 = (y + 1).min(height - 1);

                            let here = color_at(y, x);
                            let here = if here == 3 { 1 } else { here };

                            match here {
                                0 => {
                                    // R pixel
                                    demosaiced[i] = fast_val(x, y);
                                    demosaiced[i + 1] = (fast_val(x_m1, y)
                                        + fast_val(x_p1, y)
                                        + fast_val(x, y_m1)
                                        + fast_val(x, y_p1))
                                        * 0.25;
                                    demosaiced[i + 2] = (fast_val(x_m1, y_m1)
                                        + fast_val(x_p1, y_m1)
                                        + fast_val(x_m1, y_p1)
                                        + fast_val(x_p1, y_p1))
                                        * 0.25;
                                }
                                2 => {
                                    // B pixel
                                    demosaiced[i + 2] = fast_val(x, y);
                                    demosaiced[i + 1] = (fast_val(x_m1, y)
                                        + fast_val(x_p1, y)
                                        + fast_val(x, y_m1)
                                        + fast_val(x, y_p1))
                                        * 0.25;
                                    demosaiced[i] = (fast_val(x_m1, y_m1)
                                        + fast_val(x_p1, y_m1)
                                        + fast_val(x_m1, y_p1)
                                        + fast_val(x_p1, y_p1))
                                        * 0.25;
                                }
                                _ => {
                                    // G pixel (two subtypes depending on neighboring R/B orientation)
                                    demosaiced[i + 1] = fast_val(x, y);

                                    let left_c = color_at(y, x_m1);
                                    let right_c = color_at(y, x_p1);
                                    let up_c = color_at(y_m1, x);
                                    let down_c = color_at(y_p1, x);

                                    let (r_vals, b_vals) = if left_c == 0 && right_c == 0 {
                                        (
                                            [fast_val(x_m1, y), fast_val(x_p1, y)],
                                            [fast_val(x, y_m1), fast_val(x, y_p1)],
                                        )
                                    } else if up_c == 0 && down_c == 0 {
                                        (
                                            [fast_val(x, y_m1), fast_val(x, y_p1)],
                                            [fast_val(x_m1, y), fast_val(x_p1, y)],
                                        )
                                    } else {
                                        // Fallback: average any immediate neighbors that match channel.
                                        let mut rs = Vec::new();
                                        let mut bs = Vec::new();
                                        for (nx, ny, c) in [
                                            (x_m1, y, left_c),
                                            (x_p1, y, right_c),
                                            (x, y_m1, up_c),
                                            (x, y_p1, down_c),
                                        ] {
                                            match c {
                                                0 => rs.push(fast_val(nx, ny)),
                                                2 => bs.push(fast_val(nx, ny)),
                                                _ => {}
                                            }
                                        }
                                        let r = if rs.is_empty() {
                                            fast_val(x, y)
                                        } else {
                                            rs.iter().sum::<f32>() / (rs.len() as f32)
                                        };
                                        let b = if bs.is_empty() {
                                            fast_val(x, y)
                                        } else {
                                            bs.iter().sum::<f32>() / (bs.len() as f32)
                                        };
                                        demosaiced[i] = r;
                                        demosaiced[i + 2] = b;
                                        if let Some(mask) = mask_row.as_deref_mut() {
                                            mask[x] = touched_clipping.get();
                                        }
                                        continue;
                                    };

                                    demosaiced[i] = 0.5 * (r_vals[0] + r_vals[1]);
                                    demosaiced[i + 2] = 0.5 * (b_vals[0] + b_vals[1]);
                                }
                            }
                            if let Some(mask) = mask_row.as_deref_mut() {
                                mask[x] = touched_clipping.get();
                            }
                        }
                    });
            } else {
                // Generic fallback: for each output channel, average nearby samples of that CFA color.
                // This is much slower than the Bayer fast path, but avoids hard-coding a pattern.
                let radius: isize = 2;
                for y in 0..height {
                    for x in 0..width {
                        touched_clipping.set(0);
                        let i = (y * width + x) * 3;
                        for (out_c, cfa_c) in [(0usize, 0usize), (1usize, 1usize), (2usize, 2usize)]
                        {
                            let mut sum = 0.0f32;
                            let mut n = 0u32;
                            for dy in -radius..=radius {
                                for dx in -radius..=radius {
                                    let xx =
                                        (x as isize + dx).clamp(0, (width - 1) as isize) as usize;
                                    let yy =
                                        (y as isize + dy).clamp(0, (height - 1) as isize) as usize;
                                    let cc = cfa.color_at(yy, xx);
                                    let cc = if cc == 3 { 1 } else { cc };
                                    if cc == cfa_c {
                                        sum += get_val(xx, yy);
                                        n += 1;
                                    }
                                }
                            }
                            demosaiced[i + out_c] = if n == 0 {
                                get_val(x, y)
                            } else {
                                sum / (n as f32)
                            };
                        }
                        if let Some(mask) = &mut clipping {
                            mask.as_mut()[i / 3] = touched_clipping.get();
                        }
                    }
                }
            }

            demosaiced
        };

        roll_off_clipped_green_chroma(&mut data, wb[1]);

        // Noise reduction: the serde-default `Legacy` strength keeps the
        // historical bool behavior byte-identical; explicit strengths select
        // the edge-aware bilateral filter and take precedence over the bool.
        data = match params.noise_reduction_strength {
            RawNoiseReduction::Legacy => {
                if params.noise_reduction {
                    apply_simple_nr(&data, width, height)
                } else {
                    data
                }
            }
            RawNoiseReduction::Off => data,
            strength => apply_bilateral_nr(&data, width, height, strength),
        };

        if let Some(mask) = &mut clipping {
            let filtered = match params.noise_reduction_strength {
                RawNoiseReduction::Legacy => params.noise_reduction,
                RawNoiseReduction::Off => false,
                _ => true,
            };
            if filtered && width >= 3 && height >= 3 {
                let source = mask.clone();
                for y in 1..height - 1 {
                    for x in 1..width - 1 {
                        mask.as_mut()[y * width + x] = (y - 1..=y + 1)
                            .flat_map(|row| (x - 1..=x + 1).map(move |col| row * width + col))
                            .fold(0, |flags, i| flags | source.as_raw()[i]);
                    }
                }
            }
        }

        let ca_scales = match params.ca_mode {
            RawCaMode::LegacyFixed => params.ca_removal.then_some((1.0005, 0.9995)),
            RawCaMode::Adaptive => adaptive_ca_scales(&data, width, height),
            RawCaMode::Manual => Some((
                (1.0 + params.ca_manual_scales.r) as f32,
                (1.0 + params.ca_manual_scales.b) as f32,
            )),
        };
        if let Some((red, blue)) = ca_scales {
            data =
                apply_ca_removal_with_clipping(&data, width, height, red, blue, clipping.as_mut());
        }

        if let Some(lp) = lens_profile {
            data = match &lp.rectilinear_warp {
                Some(warp) => {
                    apply_dng_rectilinear_warp(&data, width, height, warp, clipping.as_mut())
                }
                None => apply_embedded_lens_correction_with_clipping(
                    &data,
                    width,
                    height,
                    lp,
                    clipping.as_mut(),
                ),
            };
        }

        // Demosaiced pixels already have WB applied. Undo that scaling in the
        // camera matrix, infer the as-shot white, and adapt it to D65 before
        // converting to the engine's linear-sRGB working space. Highlight
        // recovery above remains in the sensor/WB domain.
        let is_dng = dng_profile::matrix_is_dng(path);
        let cam_to_xyz = dng_profile::camera_to_xyz(path, wb, is_dng).unwrap_or_else(|| {
            let matrix = matrix_camera_to_xyz(raw.cam_to_xyz(), is_dng);
            balanced_camera_to_xyz(&matrix, wb)
        });
        apply_camera_to_srgb_linear(&mut data, &cam_to_xyz);

        let buffer = ImageBuffer::<Rgb<f32>, _>::from_raw(width as u32, height as u32, data)
            .ok_or_else(|| Error::InvalidRawData {
                path: path.to_path_buf(),
                message: "Failed to create f32 buffer".to_string(),
            })?;
        let mut image = DynamicImage::ImageRgb32F(buffer);
        let orientation = raw.orientation.to_image();
        image.apply_orientation(orientation);
        let clipping = clipping.map(|mask| {
            let mut image = DynamicImage::ImageLuma8(mask);
            image.apply_orientation(orientation);
            image.into_luma8()
        });
        Ok((
            RawDeveloped {
                image,
                sensor_clip_levels: [wb[0] as f64, wb[1] as f64, wb[2] as f64],
                lens_shading_applied: !gain_maps.is_empty(),
            },
            clipping,
        ))
    }
}

/// Green commonly reaches the Bayer sensor ceiling before the as-shot
/// white-balanced red and blue channels. Once that happens, their difference
/// from green can no longer describe scene chroma and turns neutral highlights
/// magenta when exposure is reduced later. Fade out that excess chroma as
/// green approaches its measured ceiling, keeping the highlight in linear
/// light for subsequent exposure compensation.
fn roll_off_clipped_green_chroma(data: &mut [f32], green_clip: f32) {
    use rayon::prelude::*;
    let pixels = data.as_chunks_mut::<3>().0;
    pixels.par_iter_mut().for_each(|[r, g, b]| {
        if *g < 0.94 * green_clip || r.min(*b) <= *g {
            return;
        }
        let clipping_weight = ((*g / green_clip - 0.94) / 0.058).clamp(0.0, 1.0);
        let chroma_excess = ((r.min(*b) - *g) / (0.08 * green_clip)).min(1.0);
        let weight =
            clipping_weight * clipping_weight * (3.0 - 2.0 * clipping_weight) * chroma_excess;
        let neutral = 0.2126 * *r + 0.7152 * *g + 0.0722 * *b;
        for channel in [r, g, b] {
            *channel += (neutral - *channel) * weight;
        }
    });
}

/// Developed RAW pixels and pre-matrix, post-WB clip levels.
pub struct RawDeveloped {
    pub image: DynamicImage,
    /// Sensor white level in each channel before camera-to-working RGB.
    pub sensor_clip_levels: [f64; 3],
    /// The file's own lens-shading correction (DNG OpcodeList2 GainMaps)
    /// was applied at decode.
    pub lens_shading_applied: bool,
}

/// A byte per developed pixel indicating a near-clipped sensor contributor.
/// Flags survive highlight recovery and geometric preprocessing. A mixed
/// sample is conservatively excluded if any contributing tap was flagged.
///
/// The second field records whether decode applied the file's own
/// lens-shading correction (see [`RawDeveloped::lens_shading_applied`]).
#[derive(Debug, Clone)]
pub struct SensorClipping(pub(crate) image::GrayImage, pub(crate) bool);

impl SensorClipping {
    /// A map from an explicit mask (nonzero = clipped), for callers and
    /// tests that build sources without decoding a RAW file.
    pub fn from_mask(mask: image::GrayImage, lens_shading_applied: bool) -> Self {
        Self(mask, lens_shading_applied)
    }

    /// The source's lens shading is already corrected (DNG GainMaps), so an
    /// automatic vignetting fit would correct it twice.
    pub fn lens_shading_applied(&self) -> bool {
        self.1
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    pub fn sample(&self, x: f64, y: f64) -> bool {
        if !x.is_finite()
            || !y.is_finite()
            || x < 0.0
            || y < 0.0
            || x >= f64::from(self.0.width())
            || y >= f64::from(self.0.height())
        {
            return true;
        }
        clipping_at(
            &self.0,
            x.floor() as i64,
            y.floor() as i64,
            (x - x.floor()) as f32,
            (y - y.floor()) as f32,
        ) != 0
    }
}

fn clipping_at(mask: &image::GrayImage, x: i64, y: i64, fx: f32, fy: f32) -> u8 {
    let mut flags = 0;
    for (row, wy) in [(y, 1.0 - fy), (y.saturating_add(1), fy)] {
        for (col, wx) in [(x, 1.0 - fx), (x.saturating_add(1), fx)] {
            if wx > 0.0
                && wy > 0.0
                && row >= 0
                && col >= 0
                && row < i64::from(mask.height())
                && col < i64::from(mask.width())
            {
                flags |= mask.get_pixel(col as u32, row as u32).0[0];
            }
        }
    }
    flags
}

/// XYZ(D65) → linear sRGB primaries.
const XYZ_TO_SRGB: [[f32; 3]; 3] = [
    [3.240_454_2, -1.537_138_5, -0.498_531_4],
    [-0.969_266, 1.876_010_8, 0.041_556_0],
    [0.055_643_4, -0.204_025_9, 1.057_225_2],
];

/// Normalize the inverse of non-DNG integer camera tables (`raw::legacy`) to
/// the same units as DNG ColorMatrix rationals, without changing relative row weights.
fn matrix_camera_to_xyz(mut matrix: [[f32; 4]; 3], is_dng: bool) -> [[f32; 4]; 3] {
    if !is_dng {
        for row in &mut matrix {
            for value in row {
                *value *= 10_000.0;
            }
        }
    }
    matrix
}

/// Adapt the decoder's single camera-to-XYZ matrix for pixels already
/// multiplied by white balance. If the matrix/white is unusable, retain the
/// matrix rather than introducing NaNs. This is the fallback when
/// `dng_profile` (ForwardMatrix, dual illuminants) does not apply.
fn balanced_camera_to_xyz(matrix: &[[f32; 4]; 3], wb: [f32; 4]) -> [[f32; 4]; 3] {
    let mut balanced = *matrix;
    for row in &mut balanced {
        for c in 0..3 {
            if !wb[c].is_finite() || wb[c] <= 0.0 || !row[c].is_finite() {
                return *matrix;
            }
            row[c] /= wb[c];
        }
    }
    let white = balanced.map(|row| row[..3].iter().map(|&v| v as f64).sum::<f64>());
    // Bradford cone responses must be positive and finite for a meaningful
    // chromatic adaptation, including for malformed camera metadata.
    let lms = [
        0.8951 * white[0] + 0.2664 * white[1] - 0.1614 * white[2],
        -0.7502 * white[0] + 1.7135 * white[1] + 0.0367 * white[2],
        0.0389 * white[0] - 0.0685 * white[1] + 1.0296 * white[2],
    ];
    if !white.iter().all(|v| v.is_finite())
        || white[1] <= 0.0
        || !lms.iter().all(|v| v.is_finite() && *v > 1e-9)
    {
        return *matrix;
    }
    let target = [0.95047 * white[1], white[1], 1.08883 * white[1]];
    let adaptation = crate::color::spaces::bradford_adaptation_matrix(white, target);
    let mut result = balanced;
    for i in 0..3 {
        for c in 0..3 {
            result[i][c] = (0..3)
                .map(|j| adaptation[i][j] * balanced[j][c] as f64)
                .sum::<f64>() as f32;
        }
    }
    result
}

/// Convert WB-applied camera-space RGB to linear sRGB via the decoded RAW's
/// normalized camera→XYZ matrix. Values below zero after conversion (a small
/// out-of-gamut tail) are clamped to keep the buffer a valid scene-linear
/// image; highlights >1.0 stay for the pipeline's view transform to handle.
fn apply_camera_to_srgb_linear(data: &mut [f32], cam_to_xyz: &[[f32; 4]; 3]) {
    use rayon::prelude::*;
    // Fold xyz→sRGB into cam→sRGB: m[c][k] = sum_j xyz_to_srgb[c][j] * cam_to_xyz[j][k]
    let mut m = [[0.0f32; 4]; 3];
    for (c, mrow) in m.iter_mut().enumerate() {
        for k in 0..4 {
            let mut acc = 0.0f32;
            for j in 0..3 {
                acc += XYZ_TO_SRGB[c][j] * cam_to_xyz[j][k];
            }
            mrow[k] = acc;
        }
    }
    data.as_chunks_mut::<3>()
        .0
        .par_chunks_mut(1 << 14)
        .for_each(|pixels| {
            for px in pixels {
                let r = m[0][0] * px[0] + m[0][1] * px[1] + m[0][2] * px[2];
                let g = m[1][0] * px[0] + m[1][1] * px[1] + m[1][2] * px[2];
                let b = m[2][0] * px[0] + m[2][1] * px[1] + m[2][2] * px[2];
                *px = [r.max(0.0), g.max(0.0), b.max(0.0)];
            }
        });
}

fn apply_simple_nr(data: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = data.to_vec();
    // Simple 3x3 median filter for chroma noise reduction
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            for c in 0..3 {
                let mut vals = [0.0f32; 9];
                let mut k = 0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        vals[k] =
                            data[((y as i32 + dy) as usize * w + (x as i32 + dx) as usize) * 3 + c];
                        k += 1;
                    }
                }
                vals.sort_by(|a, b| a.total_cmp(b));
                out[(y * w + x) * 3 + c] = vals[4];
            }
        }
    }
    out
}

/// Legacy CA removal: fixed radial scaling of Red and Blue channels relative
/// to Green (k_r = 1.0005, k_b = 0.9995). Kept as the default/legacy path;
/// historical parameter values must keep producing historical pixels.
#[cfg(test)]
fn apply_ca_removal(data: &[f32], w: usize, h: usize) -> Vec<f32> {
    apply_ca_removal_scales(data, w, h, 1.0005, 0.9995)
}

/// CA removal with explicit radial scales: the output pixel samples each
/// channel at `center + d * scale`, so scales above 1.0 pull outer samples
/// inward. Green is the anchor.
#[cfg(test)]
fn apply_ca_removal_scales(data: &[f32], w: usize, h: usize, k_r: f32, k_b: f32) -> Vec<f32> {
    apply_ca_removal_with_clipping(data, w, h, k_r, k_b, None)
}

fn apply_ca_removal_with_clipping(
    data: &[f32],
    w: usize,
    h: usize,
    k_r: f32,
    k_b: f32,
    mut clipping: Option<&mut image::GrayImage>,
) -> Vec<f32> {
    let source = clipping.as_deref().cloned();
    let mut out = vec![0.0f32; data.len()];
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;

    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            // Green is anchor
            out[idx + 1] = data[idx + 1];

            // Scale coordinates for Red
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;

            let mut flags = source.as_ref().map_or(0, |m| m.as_raw()[idx / 3]);
            let mut apply_scale = |k: f32, c_idx: usize| -> f32 {
                let sx = cx + dx * k;
                let sy = cy + dy * k;

                // Bilinear sample
                let x0 = sx.floor() as i32;
                let x1 = x0 + 1;
                let y0 = sy.floor() as i32;
                let y1 = y0 + 1;

                if x0 >= 0 && x1 < w as i32 && y0 >= 0 && y1 < h as i32 {
                    let fx = sx - x0 as f32;
                    let fy = sy - y0 as f32;

                    if let Some(source) = &source {
                        flags |= clipping_at(source, i64::from(x0), i64::from(y0), fx, fy);
                    }
                    let p00 = data[(y0 as usize * w + x0 as usize) * 3 + c_idx];
                    let p10 = data[(y0 as usize * w + x1 as usize) * 3 + c_idx];
                    let p01 = data[(y1 as usize * w + x0 as usize) * 3 + c_idx];
                    let p11 = data[(y1 as usize * w + x1 as usize) * 3 + c_idx];

                    let top = p00 * (1.0 - fx) + p10 * fx;
                    let bot = p01 * (1.0 - fx) + p11 * fx;
                    top * (1.0 - fy) + bot * fy
                } else {
                    data[idx + c_idx] // Fallback to original if out of bounds
                }
            };

            out[idx] = apply_scale(k_r, 0);
            out[idx + 2] = apply_scale(k_b, 2);
            if let Some(mask) = &mut clipping {
                mask.as_mut()[idx / 3] = flags;
            }
        }
    }
    out
}

/// Adaptive CA removal: estimate per-channel radial scales from the decoded
/// image with the shared `color::ca` gradient-correlation estimator and apply
/// them like the fixed-scale path. The estimate runs on an sRGB-preview
/// encoding of the linear data (the estimator's native u8 input contract);
/// returns the input unchanged when the estimator finds nothing.
#[cfg(test)]
fn apply_ca_removal_adaptive(data: &[f32], w: usize, h: usize) -> Vec<f32> {
    match adaptive_ca_scales(data, w, h) {
        Some((red, blue)) => apply_ca_removal_scales(data, w, h, red, blue),
        None => data.to_vec(),
    }
}

fn adaptive_ca_scales(data: &[f32], w: usize, h: usize) -> Option<(f32, f32)> {
    if w < 8 || h < 8 || data.len() != w * h * 3 {
        return None;
    }
    let mut preview = image::RgbaImage::new(w as u32, h as u32);
    for i in 0..w * h {
        preview.put_pixel(
            (i % w) as u32,
            (i / w) as u32,
            image::Rgba([
                crate::color::transfer::linear_f32_to_srgb_u8(data[i * 3]),
                crate::color::transfer::linear_f32_to_srgb_u8(data[i * 3 + 1]),
                crate::color::transfer::linear_f32_to_srgb_u8(data[i * 3 + 2]),
                255,
            ]),
        );
    }
    let lens = crate::lens::LensParams::from_image_size_default(w as u32, h as u32);
    let ca = crate::color::ca::estimate_chromatic_aberration_for_image(
        &preview,
        &lens,
        crate::color::policy::InputDecodePolicy::AssumeSRGB,
        crate::color::ca::ChromaticAberrationEstimateOptions::default(),
    );
    (ca.enabled && (ca.s_r != 0.0 || ca.s_b != 0.0))
        .then_some(((1.0 + ca.s_r) as f32, (1.0 + ca.s_b) as f32))
}

/// Range-weight lookup size for the bilateral filter; |dv| is clamped to
/// [0, 1] scene-linear before lookup.
const BILATERAL_LUT_SIZE: usize = 1024;

/// Deterministic edge-aware noise reduction: a 3x3 bilateral filter with a
/// Gaussian spatial kernel (sigma_space = 1 px) and a per-channel range
/// kernel whose width is set by the strength level. Edges (large channel
/// differences) get near-zero range weight, so structure is preserved.
fn apply_bilateral_nr(data: &[f32], w: usize, h: usize, strength: RawNoiseReduction) -> Vec<f32> {
    let sigma_range = match strength {
        RawNoiseReduction::Low => 0.035,
        RawNoiseReduction::Medium => 0.06,
        _ => 0.12, // High
    };
    let mut out = data.to_vec();
    if w < 3 || h < 3 || data.len() != w * h * 3 {
        return out;
    }
    let mut range_lut = [0.0f32; BILATERAL_LUT_SIZE + 1];
    let inv_denom = 1.0 / (2.0 * sigma_range * sigma_range);
    for (i, slot) in range_lut.iter_mut().enumerate() {
        let dv = i as f32 / BILATERAL_LUT_SIZE as f32;
        *slot = (-(dv * dv) * inv_denom).exp();
    }
    let spatial: [[f32; 3]; 3] = [
        [(-(1.0f32)).exp(), (-0.5f32).exp(), (-(1.0f32)).exp()],
        [(-0.5f32).exp(), 1.0, (-0.5f32).exp()],
        [(-(1.0f32)).exp(), (-0.5f32).exp(), (-(1.0f32)).exp()],
    ];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            for c in 0..3 {
                let center = data[(y * w + x) * 3 + c];
                let mut acc = 0.0f32;
                let mut wsum = 0.0f32;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let v =
                            data[((y as i32 + dy) as usize * w + (x as i32 + dx) as usize) * 3 + c];
                        let d = (v - center).abs().min(1.0);
                        let lut_index = (d * BILATERAL_LUT_SIZE as f32).round() as usize;
                        let wt =
                            range_lut[lut_index] * spatial[(dy + 1) as usize][(dx + 1) as usize];
                        acc += v * wt;
                        wsum += wt;
                    }
                }
                out[(y * w + x) * 3 + c] = acc / wsum;
            }
        }
    }
    out
}

/// Highlight recovery on the normalized CFA mosaic, before demosaic
/// (ratio method): for each sample at its sensor's clipping threshold,
/// a luminance proxy is computed from unclipped neighboring
/// samples of the other CFA planes, and the same-plane ratio statistics in a
/// small window give the plane-relative gain needed to extrapolate the proxy
/// above the clip level. Deterministic: fixed windows, fixed iteration
/// order, median via total_cmp. Samples without usable neighbors are left
/// untouched.
#[cfg(test)]
fn recover_highlights_mosaic(mosaic: &mut [f32], cfa: &sensor::Cfa, w: usize, h: usize) {
    recover_highlights_mosaic_with_clip(mosaic, cfa, w, h, [1.0; 4]);
}

fn recover_highlights_mosaic_with_clip(
    mosaic: &mut [f32],
    cfa: &sensor::Cfa,
    w: usize,
    h: usize,
    clip: [f32; 4],
) {
    if w == 0 || h == 0 || mosaic.len() != w * h {
        return;
    }
    let src = mosaic.to_vec();
    let mut ratios_by_pixel = vec![0.0f32; src.len()];
    let mut queue = Vec::<usize>::new();
    let bayer = cfa.width == 2 && cfa.height == 2;
    let clip_at = |x, y| clip[cfa.color_at(y, x).min(3)];
    let plane_at = |x: usize, y: usize| -> usize {
        let c = cfa.color_at(y, x);
        if c >= 3 {
            1
        } else {
            c
        }
    };

    // Mean of unclipped samples of planes != c in the 3x3 window around (x, y).
    let other_plane_proxy = |x: usize, y: usize, c: usize| -> Option<f32> {
        let mut sum = 0.0f32;
        let mut n = 0u32;
        let xi = x as i32;
        let yi = y as i32;
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let nx = (xi + dx).clamp(0, w as i32 - 1) as usize;
                let ny = (yi + dy).clamp(0, h as i32 - 1) as usize;
                let other = plane_at(nx, ny);
                if other == c {
                    continue;
                }
                let v = src[ny * w + nx];
                if v < clip_at(nx, ny) && v.is_finite() {
                    sum += v;
                    n += 1;
                }
            }
        }
        (n > 0).then_some(sum / n as f32)
    };

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let c = plane_at(x, y);
            if !src[idx].is_finite() || src[idx] < clip_at(x, y) {
                continue;
            }
            let Some(proxy_here) = other_plane_proxy(x, y, c) else {
                continue;
            };
            let mut ratios = Vec::new();
            let xi = x as i32;
            let yi = y as i32;
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = (xi + dx).clamp(0, w as i32 - 1) as usize;
                    let ny = (yi + dy).clamp(0, h as i32 - 1) as usize;
                    if plane_at(nx, ny) != c {
                        continue;
                    }
                    let v = src[ny * w + nx];
                    if !v.is_finite() || v >= clip_at(nx, ny) {
                        continue;
                    }
                    let Some(proxy) = other_plane_proxy(nx, ny, c) else {
                        continue;
                    };
                    if proxy > 1e-6 {
                        ratios.push(v / proxy);
                    }
                }
            }
            if ratios.is_empty() {
                continue;
            }
            ratios.sort_by(|a, b| a.total_cmp(b));
            let median = ratios[ratios.len() / 2];
            if !median.is_finite() || median <= 0.0 {
                continue;
            }
            if bayer {
                ratios_by_pixel[idx] = median;
                queue.push(idx);
            } else {
                mosaic[idx] = (proxy_here * median).max(src[idx]).max(1.0);
            }
        }
    }
    // Extend boundary estimates through clipped Bayer regions. Only cross
    // samples of the same CFA sublattice, and only while another plane can
    // provide a local intensity proxy. Fully clipped areas stay untouched.
    if !bayer || queue.is_empty() {
        return;
    }
    let mut head = 0;
    while head < queue.len() {
        let idx = queue[head];
        head += 1;
        let (x, y) = (idx % w, idx / w);
        let c = plane_at(x, y);
        for (dx, dy) in [(-2isize, 0isize), (2, 0), (0, -2), (0, 2)] {
            let (nx, ny) = (x as isize + dx, y as isize + dy);
            if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                continue;
            }
            let (nx, ny) = (nx as usize, ny as usize);
            let ni = ny * w + nx;
            if !src[ni].is_finite()
                || src[ni] < clip_at(nx, ny)
                || ratios_by_pixel[ni] != 0.0
                || plane_at(nx, ny) != c
            {
                continue;
            }
            if other_plane_proxy(nx, ny, c).is_some() {
                ratios_by_pixel[ni] = ratios_by_pixel[idx];
                queue.push(ni);
            }
        }
    }
    smooth_highlight_ratios(
        mosaic,
        &queue,
        &ratios_by_pixel,
        w,
        h,
        &plane_at,
        &other_plane_proxy,
    );
}

// Smooth nearest-boundary ratios on a 16px grid to avoid visible Voronoi
// streaks inside large clipped regions. The grid is separate for each CFA
// plane; only pixels with a supported donor are changed.
fn smooth_highlight_ratios(
    mosaic: &mut [f32],
    queue: &[usize],
    ratios: &[f32],
    w: usize,
    h: usize,
    plane_at: &impl Fn(usize, usize) -> usize,
    proxy: &impl Fn(usize, usize, usize) -> Option<f32>,
) {
    const CELL: usize = 16;
    let (gw, gh) = (w.div_ceil(CELL), h.div_ceil(CELL));
    let mut grid = vec![[0.0f32; 3]; gw * gh];
    let mut valid = vec![[false; 3]; gw * gh];
    let mut counts = vec![[0u32; 3]; gw * gh];
    for &idx in queue {
        let (x, y) = (idx % w, idx / w);
        let c = plane_at(x, y);
        let i = (y / CELL) * gw + x / CELL;
        grid[i][c] += ratios[idx];
        counts[i][c] += 1;
    }
    for i in 0..grid.len() {
        for c in 0..3 {
            if counts[i][c] != 0 {
                grid[i][c] /= counts[i][c] as f32;
                valid[i][c] = true;
            }
        }
    }
    for _ in 0..4 {
        let mut next = grid.clone();
        let mut next_valid = valid.clone();
        for y in 0..gh {
            for x in 0..gw {
                let i = y * gw + x;
                for c in 0..3 {
                    let mut sum = 0.0;
                    let mut n = 0u32;
                    for yy in y.saturating_sub(2)..=(y + 2).min(gh - 1) {
                        for xx in x.saturating_sub(2)..=(x + 2).min(gw - 1) {
                            let j = yy * gw + xx;
                            if valid[j][c] {
                                sum += grid[j][c];
                                n += 1;
                            }
                        }
                    }
                    if n > 0 {
                        next[i][c] = sum / n as f32;
                        next_valid[i][c] = true;
                    }
                }
            }
        }
        grid = next;
        valid = next_valid;
    }
    for &idx in queue {
        let (x, y) = (idx % w, idx / w);
        let c = plane_at(x, y);
        let gx = (x as f32 / CELL as f32 - 0.5).max(0.0);
        let gy = (y as f32 / CELL as f32 - 0.5).max(0.0);
        let (x0, y0) = ((gx as usize).min(gw - 1), (gy as usize).min(gh - 1));
        let (x1, y1) = ((x0 + 1).min(gw - 1), (y0 + 1).min(gh - 1));
        let (tx, ty) = (gx - x0 as f32, gy - y0 as f32);
        let ratio = grid[y0 * gw + x0][c] * (1.0 - tx) * (1.0 - ty)
            + grid[y0 * gw + x1][c] * tx * (1.0 - ty)
            + grid[y1 * gw + x0][c] * (1.0 - tx) * ty
            + grid[y1 * gw + x1][c] * tx * ty;
        if let Some(value) = proxy(x, y, c) {
            mosaic[idx] = (value * ratio).max(mosaic[idx]).max(1.0);
        }
    }
}

/// Highlight recovery for already-demosaiced (interleaved RGB) RAW decodes.
/// Channels are colocated, so the luminance proxy reads the other two
/// channels of the same pixel; ratio statistics use a 5x5 pixel window.
/// `clip` holds the per-channel sensor clip level in the buffer's
/// (white-balanced) representation.
fn recover_highlights_rgb(data: &mut [f32], w: usize, h: usize, clip: &[f32; 3]) {
    if w == 0 || h == 0 || data.len() != w * h * 3 {
        return;
    }
    let src = data.to_vec();
    let others = |c: usize| -> [usize; 2] {
        match c {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        }
    };
    let proxy = |x: usize, y: usize, c: usize| -> Option<f32> {
        let [o1, o2] = others(c);
        let mut sum = 0.0f32;
        let mut n = 0u32;
        for oc in [o1, o2] {
            let v = src[(y * w + x) * 3 + oc];
            if v < clip[oc] && v.is_finite() {
                sum += v;
                n += 1;
            }
        }
        (n > 0).then_some(sum / n as f32)
    };

    for y in 0..h {
        for x in 0..w {
            let xi = x as i32;
            let yi = y as i32;
            for (c, clip_c) in clip.iter().enumerate() {
                let idx = (y * w + x) * 3 + c;
                if src[idx] < *clip_c {
                    continue;
                }
                let Some(proxy_here) = proxy(x, y, c) else {
                    continue;
                };
                let mut ratios = Vec::new();
                for dy in -2i32..=2 {
                    for dx in -2i32..=2 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = (xi + dx).clamp(0, w as i32 - 1) as usize;
                        let ny = (yi + dy).clamp(0, h as i32 - 1) as usize;
                        let n_idx = (ny * w + nx) * 3 + c;
                        let v = src[n_idx];
                        if v >= *clip_c {
                            continue;
                        }
                        let Some(p) = proxy(nx, ny, c) else {
                            continue;
                        };
                        if p > 1e-6 {
                            ratios.push(v / p);
                        }
                    }
                }
                if ratios.is_empty() {
                    continue;
                }
                ratios.sort_by(|a, b| a.total_cmp(b));
                let median = ratios[ratios.len() / 2];
                data[idx] = (proxy_here * median).max(*clip_c);
            }
        }
    }
}

/// Apply an embedded lens profile as a radial distortion warp plus radial
/// vignetting, per the conventions documented on [`EmbeddedLensProfile`].
///
/// Deterministic single-threaded pass; the distortion backward map is solved
/// with a fixed number of fixed-point iterations so results are reproducible
/// across platforms and runs.
#[cfg(test)]
fn apply_embedded_lens_correction(
    data: &[f32],
    w: usize,
    h: usize,
    lp: &EmbeddedLensProfile,
) -> Vec<f32> {
    apply_embedded_lens_correction_with_clipping(data, w, h, lp, None)
}

fn apply_embedded_lens_correction_with_clipping(
    data: &[f32],
    w: usize,
    h: usize,
    lp: &EmbeddedLensProfile,
    mut clipping: Option<&mut image::GrayImage>,
) -> Vec<f32> {
    if lp.distortion.is_empty() && lp.vignetting.is_empty() {
        return data.to_vec();
    }
    if w == 0 || h == 0 || data.len() != w * h * 3 {
        return data.to_vec();
    }

    let source = clipping.as_deref().cloned();
    let distortion: Vec<f32> = lp.distortion.iter().map(|&v| v as f32).collect();
    let vignetting: Vec<f32> = lp.vignetting.iter().map(|&v| v as f32).collect();

    let cx = (w.saturating_sub(1)) as f32 * 0.5;
    let cy = (h.saturating_sub(1)) as f32 * 0.5;
    let half_diag = (cx * cx + cy * cy).sqrt().max(1.0);

    let dist_at = |r: f32| -> f32 {
        // 1 + sum_i distortion[i] * r^(2*(i+1))
        let mut f = 1.0f32;
        let mut rp = r * r;
        let r2 = r * r;
        for k in &distortion {
            f += k * rp;
            rp *= r2;
        }
        f
    };
    let vig_at = |r: f32| -> f32 {
        // 1 + sum_i vignetting[i] * r^(2*i)
        let mut acc = 1.0f32;
        let mut rp = 1.0f32;
        let r2 = r * r;
        for k in &vignetting {
            acc += k * rp;
            rp *= r2;
        }
        acc.clamp(0.0, 4.0)
    };

    let mut out = vec![0.0f32; data.len()];
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f32 - cx) / half_diag;
            let dy = (y as f32 - cy) / half_diag;
            let r_dst = (dx * dx + dy * dy).sqrt();

            // Backward map: solve r_src*(1 + sum k*r_src^(2i)) = r_dst by
            // fixed-point iteration seeded with the destination radius.
            let mut r_src = r_dst;
            for _ in 0..4 {
                if r_src <= 1e-9 {
                    break;
                }
                r_src = r_dst / dist_at(r_src);
            }

            let scale = if r_dst > 1e-9 { r_src / r_dst } else { 1.0 };
            let sx = cx + dx * scale * half_diag;
            let sy = cy + dy * scale * half_diag;

            let vig = vig_at(r_dst);
            let di = (y * w + x) * 3;
            if let (Some(mask), Some(source)) = (&mut clipping, &source) {
                let x0 = sx.floor();
                let y0 = sy.floor();
                mask.as_mut()[di / 3] = clipping_at(source, x0 as i64, y0 as i64, sx - x0, sy - y0);
            }
            for c in 0..3 {
                out[di + c] = sample_bilinear_channel(data, w, h, sx, sy, c) * vig;
            }
        }
    }
    out
}

/// Apply a DNG `WarpRectilinear` exactly as the spec's destination-to-source
/// map (see [`DngRectilinearWarp`]), bilinear sampling with edge clamping.
/// Rows are independent, so the parallel pass is deterministic. Clipping
/// flags follow the green plane's sample position.
fn apply_dng_rectilinear_warp(
    data: &[f32],
    w: usize,
    h: usize,
    warp: &DngRectilinearWarp,
    clipping: Option<&mut image::GrayImage>,
) -> Vec<f32> {
    use rayon::prelude::*;
    if w == 0 || h == 0 || data.len() != w * h * 3 || warp.planes.is_empty() {
        return data.to_vec();
    }
    let cx = warp.center[0] * w as f64;
    let cy = warp.center[1] * h as f64;
    let m = [
        (0.0, 0.0),
        (w as f64, 0.0),
        (0.0, h as f64),
        (w as f64, h as f64),
    ]
    .iter()
    .map(|&(x, y)| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt())
    .fold(0.0f64, f64::max)
    .max(1.0);
    let plane_for = |c: usize| &warp.planes[if warp.planes.len() >= 3 { c } else { 0 }];
    // Source position of the output pixel center (x + 0.5, y + 0.5), in
    // pixel-index coordinates (centers at integers). `dx`/`dy` are the
    // normalised offsets `(x + 0.5 - cx) / m` and `(y + 0.5 - cy) / m`;
    // they are computed once per column and row (same f64 operations, so
    // the same values) instead of once per pixel and plane.
    let source_at = |plane: &DngWarpPlane, dx: f64, dy: f64| -> (f32, f32) {
        let r2 = dx * dx + dy * dy;
        let [k0, k1, k2, k3] = plane.radial;
        let [kt0, kt1] = plane.tangential;
        let f = k0 + r2 * (k1 + r2 * (k2 + r2 * k3));
        let sx = cx + m * (f * dx + kt0 * 2.0 * dx * dy + kt1 * (r2 + 2.0 * dx * dx));
        let sy = cy + m * (f * dy + kt1 * 2.0 * dx * dy + kt0 * (r2 + 2.0 * dy * dy));
        (
            (sx - 0.5).clamp(0.0, (w - 1) as f64) as f32,
            (sy - 0.5).clamp(0.0, (h - 1) as f64) as f32,
        )
    };
    let dxs: Vec<f64> = (0..w).map(|x| (x as f64 + 0.5 - cx) / m).collect();
    let dy_of = |y: usize| (y as f64 + 0.5 - cy) / m;
    let shared = warp.planes.len() < 3;
    let mut out = vec![0.0f32; data.len()];
    // Positions a row at a time (a plain loop the compiler vectorises), then
    // the samples.
    out.par_chunks_mut(w * 3).enumerate().for_each_init(
        || vec![(0.0f32, 0.0f32); w],
        |positions, (y, row)| {
            let dy = dy_of(y);
            for c in 0..if shared { 1 } else { 3 } {
                let plane = plane_for(c);
                for (position, &dx) in positions.iter_mut().zip(&dxs) {
                    *position = source_at(plane, dx, dy);
                }
                let pixels = row.as_chunks_mut::<3>().0;
                for (px, &(sx, sy)) in pixels.iter_mut().zip(positions.iter()) {
                    if shared {
                        *px = sample_bilinear_inside(data, w, h, sx, sy, |p| [p[0], p[1], p[2]]);
                    } else {
                        [px[c]] = sample_bilinear_inside(data, w, h, sx, sy, |p| [p[c]]);
                    }
                }
            }
        },
    );
    if let Some(mask) = clipping {
        let src = mask.clone();
        mask.as_mut()
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                let dy = dy_of(y);
                for (flag, &dx) in row.iter_mut().zip(&dxs) {
                    let (sx, sy) = source_at(plane_for(1), dx, dy);
                    let (x0, y0) = (sx.floor(), sy.floor());
                    *flag = clipping_at(&src, x0 as i64, y0 as i64, sx - x0, sy - y0);
                }
            });
    }
    out
}

/// [`sample_bilinear_channel`] for the channels `pick` takes, at a position
/// already clamped to the image: the same arithmetic, where a neighbour past
/// the last row or column has weight zero.
#[inline]
fn sample_bilinear_inside<const N: usize>(
    data: &[f32],
    w: usize,
    h: usize,
    sx: f32,
    sy: f32,
    pick: impl Fn(&[f32; 3]) -> [f32; N],
) -> [f32; N] {
    let (ix, iy) = ((sx as usize).min(w - 1), (sy as usize).min(h - 1));
    let (fx, fy) = (sx - ix as f32, sy - iy as f32);
    let right = usize::from(ix + 1 < w);
    let below = if iy + 1 < h { w } else { 0 };
    let pixels = data.as_chunks::<3>().0;
    let at = iy * w + ix;
    let (p00, p10) = (pick(&pixels[at]), pick(&pixels[at + right]));
    let (p01, p11) = (pick(&pixels[at + below]), pick(&pixels[at + below + right]));
    std::array::from_fn(|c| {
        let top = p00[c] * (1.0 - fx) + p10[c] * fx;
        let bot = p01[c] * (1.0 - fx) + p11[c] * fx;
        top * (1.0 - fy) + bot * fy
    })
}

fn sample_bilinear_channel(data: &[f32], w: usize, h: usize, sx: f32, sy: f32, c: usize) -> f32 {
    let x0 = sx.floor();
    let y0 = sy.floor();
    let fx = sx - x0;
    let fy = sy - y0;
    let ix = x0 as isize;
    let iy = y0 as isize;
    let at = |xx: isize, yy: isize| -> f32 {
        if xx < 0 || yy < 0 || xx >= w as isize || yy >= h as isize {
            return 0.0;
        }
        data[((yy as usize) * w + (xx as usize)) * 3 + c]
    };
    let top = at(ix, iy) * (1.0 - fx) + at(ix + 1, iy) * fx;
    let bot = at(ix, iy + 1) * (1.0 - fx) + at(ix + 1, iy + 1) * fx;
    top * (1.0 - fy) + bot * fy
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_srgb(data: &[f32], cam_to_xyz: &[[f32; 4]; 3]) -> Vec<f32> {
        let mut out = data.to_vec();
        apply_camera_to_srgb_linear(&mut out, cam_to_xyz);
        out
    }

    #[test]
    fn clipped_green_rolloff_keeps_luma_and_preserves_unclipped_colors() {
        let mut pixels = [1.9, 0.999, 1.5, 1.3, 0.85, 1.1, 0.4, 0.999, 1.2];
        let expected_luma = 0.2126 * pixels[0] + 0.7152 * pixels[1] + 0.0722 * pixels[2];
        roll_off_clipped_green_chroma(&mut pixels, 1.0);
        assert_eq!(&pixels[3..], &[1.3, 0.85, 1.1, 0.4, 0.999, 1.2]);
        for &channel in &pixels[..3] {
            assert!((channel - expected_luma).abs() < 1e-6);
        }
    }

    #[test]
    fn alignment_decode_can_leave_out_dng_lens_shading() {
        use tiff::encoder::{colortype::Gray16, Rational, SRational, TiffEncoder};
        use tiff::tags::Tag;
        // One GainMap opcode: a flat gain of 2 over a 12x8 sensor.
        let mut payload = Vec::new();
        for v in [0u32, 0, 8, 12, 0, 1, 1, 1, 1, 1] {
            payload.extend(v.to_be_bytes());
        }
        for v in [1.0f64, 1.0, 0.0, 0.0] {
            payload.extend(v.to_be_bytes());
        }
        payload.extend(1u32.to_be_bytes());
        payload.extend(2.0f32.to_be_bytes());
        let mut opcodes = Vec::new();
        for v in [1u32, 9, 0x0103_0000, 0, payload.len() as u32] {
            opcodes.extend(v.to_be_bytes());
        }
        opcodes.extend(payload);

        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, shading: Option<&[u8]>| {
            let path = dir.path().join(name);
            let mut encoder = TiffEncoder::new(std::fs::File::create(&path).unwrap()).unwrap();
            let mut image = encoder.new_image::<Gray16>(12, 8).unwrap();
            let tags = image.encoder();
            tags.write_tag(Tag::Make, "Test camera").unwrap();
            tags.write_tag(Tag::Model, "Bayer sensor").unwrap();
            tags.write_tag(Tag::PhotometricInterpretation, 32803u16)
                .unwrap();
            tags.write_tag(Tag::Unknown(50706), &[1u8, 4, 0, 0][..])
                .unwrap();
            tags.write_tag(Tag::Unknown(33421), &[2u16, 2][..]).unwrap();
            tags.write_tag(Tag::Unknown(33422), &[0u8, 1, 1, 2][..])
                .unwrap();
            tags.write_tag(Tag::Unknown(50714), 64u16).unwrap();
            tags.write_tag(Tag::Unknown(50717), 4095u32).unwrap();
            let neutral = [1, 1, 1].map(|d| Rational { n: 1, d });
            tags.write_tag(Tag::Unknown(50728), &neutral[..]).unwrap();
            let matrix = [67, 18, 10, 16, 80, 4, 3, 12, 68].map(|n| SRational { n, d: 100 });
            tags.write_tag(Tag::Unknown(50721), &matrix[..]).unwrap();
            if let Some(list) = shading {
                tags.write_tag(Tag::Unknown(51009), list).unwrap();
            }
            image.write_data(&[500u16; 12 * 8]).unwrap();
            path
        };
        let shaded = write("shaded.dng", Some(&opcodes));
        let plain = write("plain.dng", None);
        let params = RawPreprocessParams::default();
        let samples = |image: DynamicImage| image.into_rgb32f().into_raw();
        let decode =
            |path: &Path| samples(RawProcessor::process_to_f32(path, &params, None).unwrap());
        let unshaded = RawProcessor::process_to_f32_without_lens_shading(&shaded, &params, None)
            .unwrap()
            .expect("the file carries a GainMap");
        assert_eq!(samples(unshaded), decode(&plain));
        assert!(decode(&shaded)[0] > 1.9 * decode(&plain)[0]);
        assert!(
            RawProcessor::process_to_f32_without_lens_shading(&plain, &params, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn decoded_dng_preserves_sensor_clipping_across_color_and_orientation() {
        use tiff::encoder::{colortype::Gray16, Rational, SRational, TiffEncoder};
        use tiff::tags::Tag;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sensor.dng");
        let mut encoder = TiffEncoder::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut image = encoder.new_image::<Gray16>(12, 8).unwrap();
        let tags = image.encoder();
        tags.write_tag(Tag::Make, "Test camera").unwrap();
        tags.write_tag(Tag::Model, "Bayer sensor").unwrap();
        tags.write_tag(Tag::Orientation, 6u16).unwrap();
        tags.write_tag(Tag::PhotometricInterpretation, 32803u16)
            .unwrap();
        tags.write_tag(Tag::Unknown(50706), &[1u8, 4, 0, 0][..])
            .unwrap();
        tags.write_tag(Tag::Unknown(33421), &[2u16, 2][..]).unwrap();
        tags.write_tag(Tag::Unknown(33422), &[0u8, 1, 1, 2][..])
            .unwrap();
        tags.write_tag(Tag::Unknown(50714), 64u16).unwrap();
        tags.write_tag(Tag::Unknown(50717), 4095u32).unwrap();
        let neutral = [2, 1, 2].map(|d| Rational { n: 1, d });
        tags.write_tag(Tag::Unknown(50728), &neutral[..]).unwrap();
        let matrix = [67, 18, 10, 16, 80, 4, 3, 12, 68].map(|n| SRational { n, d: 100 });
        tags.write_tag(Tag::Unknown(50721), &matrix[..]).unwrap();
        let mut samples = vec![3500u16; 12 * 8];
        samples[2 * 12 + 4] = 4095;
        image.write_data(&samples).unwrap();

        let params = RawPreprocessParams {
            highlight_recovery: true,
            ..Default::default()
        };
        let (developed, clipping) =
            RawProcessor::process_to_f32_with_sensor_clipping(&path, &params, None, 0.999).unwrap();
        assert_eq!(clipping.dimensions(), (8, 12));
        assert_eq!(
            developed.as_rgb32f().unwrap().dimensions(),
            clipping.dimensions()
        );
        // (4,2) and its demosaic neighborhood rotate clockwise to (5,4).
        assert!(clipping.sample(5.0, 4.0));
        assert!(clipping.sample(5.5, 4.0));
        assert!(!clipping.sample(2.0, 9.0));
        // Deliberately use developed RGB values that would reverse both
        // decisions under the old post-matrix threshold.
        let maps = [Some(std::sync::Arc::new(clipping))];
        let saturated = crate::photometric::exposure::sample_saturated;
        assert!(saturated(Some(&maps), None, 0, (5.0, 4.0), [0.5; 3], 0.999));
        assert!(!saturated(
            Some(&maps),
            None,
            0,
            (2.0, 9.0),
            [1.2; 3],
            0.999
        ));

        let old = RawProcessor::process_to_f32(&path, &params, None).unwrap();
        assert_eq!(
            developed.as_rgb32f().unwrap().as_raw(),
            old.as_rgb32f().unwrap().as_raw()
        );
        let (_, above_sensor_white) =
            RawProcessor::process_to_f32_with_sensor_clipping(&path, &params, None, 1.1).unwrap();
        assert!(!above_sensor_white.sample(5.0, 4.0));
    }

    #[test]
    fn integer_camera_table_and_dng_rationals_have_equal_units() {
        // Real Canon 5D II table, with deliberately unequal row sums. Row
        // normalization would change color, so it must not be used here.
        let table = [
            [4716., 603., -830.],
            [-7798., 15474., 2480.],
            [-1496., 1937., 6651.],
            [0., 0., 0.],
        ];
        let rational = table.map(|row| row.map(|v| v / 10_000.));
        let from_table = matrix_camera_to_xyz(sensor::pseudoinverse(table), false);
        let from_dng = matrix_camera_to_xyz(sensor::pseudoinverse(rational), true);
        for r in 0..3 {
            for c in 0..4 {
                assert!((from_table[r][c] - from_dng[r][c]).abs() < 1e-5);
            }
        }
        let wb = [2., 1., 1.5, 1.];
        let a = balanced_camera_to_xyz(&from_table, wb);
        let b = balanced_camera_to_xyz(&from_dng, wb);
        let rgb_a = to_srgb(&[0.2, 0.3, 0.4], &a);
        let rgb_b = to_srgb(&[0.2, 0.3, 0.4], &b);
        for (x, y) in rgb_a.iter().zip(&rgb_b) {
            assert!(x.is_finite() && (*x - y).abs() < 1e-5);
        }
        assert!(rgb_a.iter().copied().fold(0.0_f32, f32::max) > 0.01);
    }

    #[test]
    fn as_shot_white_balance_accepts_unused_nan_and_normalizes_green() {
        let wb = super::normalized_white_balance([2000.0, 1000.0, 1500.0, f32::NAN], [1.0; 4], 3);
        assert_eq!(wb, [2.0, 1.0, 1.5, 1.0]);
        assert_eq!(
            super::normalized_white_balance([f32::NAN; 4], [3.0, 2.0, 4.0, f32::NAN], 3),
            [1.5, 1.0, 2.0, 1.0]
        );
    }

    #[test]
    fn test_is_raw() {
        assert!(RawProcessor::is_raw(Path::new("test.ARW")));
        assert!(RawProcessor::is_raw(Path::new("test.cr3")));
        assert!(RawProcessor::is_raw(Path::new("test.dng")));
        assert!(RawProcessor::is_raw(Path::new("test.NEF")));
        assert!(RawProcessor::is_raw(Path::new("test.SRW")));
        assert!(RawProcessor::is_raw(Path::new("test.rwl")));
        assert!(!RawProcessor::is_raw(Path::new("test.jpg")));
        assert!(!RawProcessor::is_raw(Path::new("test.png")));
    }

    /// Camera→sRGB conversion: an identity camera (camera primaries = sRGB)
    /// must be a no-op, and a camera-white gray ramp stays neutral.
    #[test]
    fn camera_to_srgb_linear_identity_and_neutrality() {
        // cam_to_xyz == sRGB->XYZ means camera channels ARE sRGB primaries.
        let srgb_to_xyz: [[f32; 4]; 3] = [
            [0.4124, 0.3576, 0.1805, 0.0],
            [0.2126, 0.7152, 0.0722, 0.0],
            [0.0193, 0.1192, 0.9505, 0.0],
        ];
        let data = [
            1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.5, 0.5, 0.5,
        ];
        let out = to_srgb(&data, &srgb_to_xyz);
        for c in 0..3 {
            assert!((out[c] - data[c]).abs() < 1e-3, "channel {c}: {}", out[c]);
        }
        // Neutral gray in a camera whose white is D65 white stays neutral and
        // maps to sRGB white: cam channels == XYZ scaled so (1,1,1) hits the
        // D65 white point (0.9505, 1, 1.0891).
        let d65_diag: [[f32; 4]; 3] = [
            [0.9505, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0891, 0.0],
        ];
        let gray = [1.0f32, 1.0, 1.0];
        let out = to_srgb(&gray, &d65_diag);
        assert!(
            (out[0] - 1.0).abs() < 1e-3
                && (out[1] - 1.0).abs() < 1e-3
                && (out[2] - 1.0).abs() < 1e-3,
            "camera white must map to sRGB white: {out:?}"
        );
        // Out-of-gamut negatives are clamped.
        let neg = to_srgb(&[-0.5f32, 0.5, 0.5], &d65_diag);
        assert!(neg.iter().all(|&v| v >= 0.0), "{neg:?}");
    }

    #[test]
    fn balanced_camera_matrix_adapts_neutral_and_preserves_highlights() {
        // An independently constructed diagonal camera matrix: the sensor
        // neutral is [0.5, 1, 0.25], before WB [2, 1, 4].
        let matrix = [
            [0.95047, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.08883, 0.0],
        ];
        let adapted = balanced_camera_to_xyz(&matrix, [2.0, 1.0, 4.0, 1.0]);
        let out = to_srgb(&[1.0, 1.0, 1.0, 2.0, 2.0, 2.0], &adapted);
        for c in 0..3 {
            assert!((out[c] - 1.0).abs() < 0.001, "{out:?}");
            assert!((out[c + 3] - 2.0).abs() < 0.002, "{out:?}");
        }
        assert_eq!(
            balanced_camera_to_xyz(&matrix, [0.0, 1.0, 1.0, 1.0]),
            matrix
        );
        let invalid = [[0.0; 4]; 3];
        assert_eq!(balanced_camera_to_xyz(&invalid, [1.0; 4]), invalid);
    }

    #[test]
    fn test_extract_metadata_defaults() {
        // We can't easily test the successful path without a real RAW file,
        // but we can verify it doesn't crash and handles missing files.
        let res = RawProcessor::extract_metadata(Path::new("nonexistent.dng"));
        assert!(res.is_err());
    }

    #[test]
    fn embedded_lens_correction_identity_profile_leaves_data_unchanged() {
        let w = 8usize;
        let h = 6usize;
        let data: Vec<f32> = (0..w * h * 3).map(|i| (i % 17) as f32 * 0.1).collect();
        let lp = EmbeddedLensProfile {
            distortion: vec![],
            vignetting: vec![],
            rectilinear_warp: None,
        };
        let out = apply_embedded_lens_correction(&data, w, h, &lp);
        assert_eq!(out, data);
    }

    #[test]
    fn embedded_lens_correction_is_deterministic_and_vignettes_corners() {
        let w = 16usize;
        let h = 12usize;
        let data: Vec<f32> = vec![0.5; w * h * 3];
        let lp = EmbeddedLensProfile {
            distortion: vec![],
            // a(r) = 1 - 0.5*r^2: center unvignetted, corner at 0.5.
            vignetting: vec![0.0, -0.5],
            rectilinear_warp: None,
        };
        let a = apply_embedded_lens_correction(&data, w, h, &lp);
        let b = apply_embedded_lens_correction(&data, w, h, &lp);
        assert_eq!(a, b, "deterministic");

        let center_idx = ((h / 2) * w + (w / 2)) * 3;
        let corner_idx = 0;
        assert!((a[center_idx] - 0.5).abs() < 0.02, "center ≈ unvignetted");
        // Corner (r=1): attenuation 1 - 0.5 = 0.5 (sampled interior stays near 0.25).
        assert!(
            a[corner_idx] < 0.3 && a[corner_idx] > 0.15,
            "corner vignetted, got {}",
            a[corner_idx]
        );
    }

    #[test]
    fn embedded_lens_distortion_pulls_edge_samples_toward_center() {
        let w = 64usize;
        let h = 64usize;
        // Unique value per pixel so the sampled source position is observable.
        let mut data = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                data[(y * w + x) * 3] = ((y * w + x) % 251) as f32;
            }
        }
        let lp = EmbeddedLensProfile {
            distortion: vec![0.2],
            vignetting: vec![],
            rectilinear_warp: None,
        };
        let out = apply_embedded_lens_correction(&data, w, h, &lp);
        let pick = |img: &[f32], x: usize, y: usize| img[(y * w + x) * 3];
        let mid = w / 2;
        // A horizontal-edge output pixel samples from nearer the center than
        // itself under positive (barrel) distortion.
        let out_edge = pick(&out, mid, 1);
        let nearest_match = (1..mid)
            .min_by_key(|&sy| (pick(&data, mid, sy) - out_edge).abs().to_bits())
            .unwrap();
        assert!(
            nearest_match < 16,
            "edge pixel should sample from near the center, got sy={nearest_match}"
        );
    }

    fn dng_warp(planes: &[([f64; 4], [f64; 2])], center: [f64; 2]) -> DngRectilinearWarp {
        DngRectilinearWarp {
            planes: planes
                .iter()
                .map(|&(radial, tangential)| DngWarpPlane { radial, tangential })
                .collect(),
            center,
        }
    }

    /// The per-pixel warp as first written (before the per-row/column
    /// hoisting): the optimised warp must equal it bit for bit.
    fn reference_dng_warp(data: &[f32], w: usize, h: usize, warp: &DngRectilinearWarp) -> Vec<f32> {
        let cx = warp.center[0] * w as f64;
        let cy = warp.center[1] * h as f64;
        let m = [
            (0.0, 0.0),
            (w as f64, 0.0),
            (0.0, h as f64),
            (w as f64, h as f64),
        ]
        .iter()
        .map(|&(x, y)| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt())
        .fold(0.0f64, f64::max)
        .max(1.0);
        let plane_for = |c: usize| &warp.planes[if warp.planes.len() >= 3 { c } else { 0 }];
        let source = |plane: &DngWarpPlane, x: usize, y: usize| -> (f32, f32) {
            let dx = (x as f64 + 0.5 - cx) / m;
            let dy = (y as f64 + 0.5 - cy) / m;
            let r2 = dx * dx + dy * dy;
            let [k0, k1, k2, k3] = plane.radial;
            let [kt0, kt1] = plane.tangential;
            let f = k0 + r2 * (k1 + r2 * (k2 + r2 * k3));
            let sx = cx + m * (f * dx + kt0 * 2.0 * dx * dy + kt1 * (r2 + 2.0 * dx * dx));
            let sy = cy + m * (f * dy + kt1 * 2.0 * dx * dy + kt0 * (r2 + 2.0 * dy * dy));
            (
                (sx - 0.5).clamp(0.0, (w - 1) as f64) as f32,
                (sy - 0.5).clamp(0.0, (h - 1) as f64) as f32,
            )
        };
        let mut out = vec![0.0f32; data.len()];
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let (sx, sy) = source(plane_for(c), x, y);
                    out[(y * w + x) * 3 + c] = sample_bilinear_channel(data, w, h, sx, sy, c);
                }
            }
        }
        out
    }

    #[test]
    fn dng_warp_matches_the_per_pixel_reference_exactly() {
        let (w, h) = (61usize, 37usize);
        let data: Vec<f32> = (0..w * h * 3)
            .map(|i| ((i as u32).wrapping_mul(2_654_435_761) >> 8) as f32 / 16_777_216.0)
            .collect();
        let shared = dng_warp(
            &[([1.01, -0.03, 0.002, -0.0004], [0.001, -0.002])],
            [0.47, 0.53],
        );
        let planes = dng_warp(
            &[
                ([1.0, -0.02, 0.001, 0.0], [0.0005, 0.0]),
                ([0.99, 0.01, -0.003, 0.0001], [0.0, 0.0007]),
                ([1.02, -0.05, 0.004, -0.0002], [-0.0003, 0.0002]),
            ],
            [0.5, 0.5],
        );
        for warp in [&shared, &planes] {
            let ours = apply_dng_rectilinear_warp(&data, w, h, warp, None);
            let reference = reference_dng_warp(&data, w, h, warp);
            assert!(ours
                .iter()
                .zip(&reference)
                .all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }

    #[test]
    fn dng_identity_warp_reproduces_the_input() {
        let (w, h) = (9usize, 7usize);
        let data: Vec<f32> = (0..w * h * 3).map(|i| (i % 23) as f32).collect();
        let warp = dng_warp(&[([1.0, 0.0, 0.0, 0.0], [0.0, 0.0])], [0.5, 0.5]);
        let out = apply_dng_rectilinear_warp(&data, w, h, &warp, None);
        for (a, b) in out.iter().zip(&data) {
            assert!((a - b).abs() < 1e-4, "{a} vs {b}");
        }
    }

    #[test]
    fn dng_warp_follows_the_spec_map_around_an_off_center_point() {
        // Linear ramp in x: the output value is the sampled source x.
        let (w, h) = (40usize, 30usize);
        let mut data = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                data[(y * w + x) * 3] = x as f32;
                data[(y * w + x) * 3 + 1] = y as f32;
            }
        }
        let k = [0.9, 0.05, 0.0, 0.0];
        let center = [0.4, 0.6];
        let out =
            apply_dng_rectilinear_warp(&data, w, h, &dng_warp(&[(k, [0.0; 2])], center), None);
        let (cx, cy) = (0.4 * 40.0, 0.6 * 30.0);
        // Farthest corner from (16, 18) is (40, 0).
        let m = ((40.0f64 - cx).powi(2) + cy * cy).sqrt();
        for &(x, y) in &[(3usize, 4usize), (30, 25), (16, 18), (39, 0)] {
            let dx = (x as f64 + 0.5 - cx) / m;
            let dy = (y as f64 + 0.5 - cy) / m;
            let r2 = dx * dx + dy * dy;
            let f = k[0] + k[1] * r2;
            let sx = cx + m * f * dx - 0.5;
            let sy = cy + m * f * dy - 0.5;
            let i = (y * w + x) * 3;
            assert!(
                (out[i] as f64 - sx).abs() < 1e-3,
                "x at ({x},{y}): {} vs {sx}",
                out[i]
            );
            assert!(
                (out[i + 1] as f64 - sy).abs() < 1e-3,
                "y at ({x},{y}): {} vs {sy}",
                out[i + 1]
            );
        }
    }

    #[test]
    fn dng_three_plane_warp_moves_channels_separately_and_carries_clipping() {
        let (w, h) = (32usize, 32usize);
        let mut data = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    data[(y * w + x) * 3 + c] = x as f32;
                }
            }
        }
        let warp = dng_warp(
            &[
                ([0.95, 0.0, 0.0, 0.0], [0.0; 2]),
                ([1.0, 0.0, 0.0, 0.0], [0.0; 2]),
                ([1.05, 0.0, 0.0, 0.0], [0.0; 2]),
            ],
            [0.5, 0.5],
        );
        let mut mask = image::GrayImage::new(w as u32, h as u32);
        mask.put_pixel(2, 16, image::Luma([4]));
        let out = apply_dng_rectilinear_warp(&data, w, h, &warp, Some(&mut mask));
        let i = (16 * w + 2) * 3;
        assert!(
            out[i] > out[i + 1] && out[i + 1] > out[i + 2],
            "{:?}",
            &out[i..i + 3]
        );
        assert!((out[i + 1] - 2.0).abs() < 1e-4);
        // The green plane is the identity, so the clipping flag stays put.
        assert_eq!(mask.get_pixel(2, 16).0[0], 4);
        assert_eq!(mask.get_pixel(3, 16).0[0], 0);
    }

    /// RAW extension routing: `rawler` dispatches on the container/TIFF Make
    /// tag (not the extension), so every TIFF-based RAW extension must route
    /// through the RAW path. Leaf (.MOS), Epson (.ERF), Mamiya (.MEF), Kodak
    /// (.KDC) and Canon (.CR3) files all have `rawler` decoders.
    #[test]
    fn raw_extension_list_keeps_rawler_dispatch_formats() {
        for ext in [
            "cr3", "nef", "arw", "raf", "mos", "erf", "mef", "kdc", "fff",
        ] {
            assert!(
                RawProcessor::is_raw_extension(ext),
                "{ext} must stay in RAW_EXTENSIONS"
            );
        }
        // .sti (Sinar) has no `rawler` decoder and is therefore NOT in the
        // list — it routes through the raster path and reports as an
        // unsupported format instead.
        assert!(!RawProcessor::is_raw_extension("sti"));
    }

    #[test]
    fn unsupported_non_dng_raw_error_guides_dng_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unsupported.cr3");
        std::fs::write(&path, b"not a valid cr3 payload").unwrap();

        let err =
            RawProcessor::process_to_f32(&path, &RawPreprocessParams::default(), None).unwrap_err();
        let detail = match err {
            Error::DecodeImage { source, .. } => source.to_string(),
            other => other.to_string(),
        };
        assert!(detail.contains("RAW decode error:"), "{detail}");
        assert!(detail.contains("convert the file to DNG first"), "{detail}");
        assert!(detail.contains("Adobe DNG Converter"), "{detail}");
    }

    /// Serialized projects from before the RAW preprocessing upgrade must
    /// deserialize with the legacy defaults and render byte-identically.
    #[test]
    fn raw_preprocess_params_serde_legacy_json_compat() {
        let legacy: RawPreprocessParams =
            serde_json::from_str(r#"{"noise_reduction":true,"ca_removal":false}"#).unwrap();
        assert!(legacy.noise_reduction);
        assert!(!legacy.ca_removal);
        assert_eq!(legacy.noise_reduction_strength, RawNoiseReduction::Legacy);
        assert_eq!(legacy.ca_mode, RawCaMode::LegacyFixed);
        assert_eq!(legacy.ca_manual_scales, RawCaManualScales::default());
        assert!(!legacy.highlight_recovery);

        // Round-tripping re-emits the new fields with legacy defaults. Note
        // `{}` alone is NOT valid for this struct: noise_reduction/ca_removal
        // predate the upgrade and carry no serde defaults.
        let round: RawPreprocessParams =
            serde_json::from_value(serde_json::to_value(&legacy).unwrap()).unwrap();
        assert_eq!(round, legacy);
        assert!(serde_json::from_str::<RawPreprocessParams>("{}").is_err());
    }

    #[test]
    fn legacy_ca_removal_matches_fixed_scale_path() {
        let w = 24usize;
        let h = 18usize;
        let data: Vec<f32> = (0..w * h * 3).map(|i| ((i % 29) as f32) * 0.037).collect();
        assert_eq!(
            apply_ca_removal(&data, w, h),
            apply_ca_removal_scales(&data, w, h, 1.0005, 0.9995)
        );
    }

    #[test]
    fn manual_ca_scales_of_one_are_identity() {
        let w = 12usize;
        let h = 10usize;
        let data: Vec<f32> = (0..w * h * 3).map(|i| ((i % 13) as f32) * 0.07).collect();
        assert_eq!(
            apply_ca_removal_scales(&data, w, h, 1.0, 1.0),
            data,
            "unit scales must leave every channel untouched"
        );
    }

    #[test]
    fn adaptive_ca_removal_corrects_radial_fringe() {
        // Build a linear f32 image with red/blue radially shifted relative to
        // green (same construction as the color::ca estimator test), then
        // verify the adaptive pass moves the red channel while leaving the
        // green anchor untouched.
        let (w, h) = (96usize, 80usize);
        let (cx, cy) = ((w - 1) as f64 * 0.5, (h - 1) as f64 * 0.5);
        let rmax = ((cx * cx + cy * cy).sqrt()).max(1e-6);
        let sharp = 80.0f64;
        let r0 = 0.55f64;
        let (true_sr, true_sb) = (0.012f64, -0.008f64);
        let sample = |x: f64, y: f64| -> f64 {
            let dx = x - cx;
            let dy = y - cy;
            let r = ((dx * dx + dy * dy).sqrt()) / rmax;
            let v = 1.0 / (1.0 + ((r - r0) * sharp).exp());
            v.clamp(0.0, 1.0)
        };
        let mut data = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let xf = x as f64;
                let yf = y as f64;
                let dx = xf - cx;
                let dy = yf - cy;
                let g = sample(xf, yf);
                let r = sample(cx + dx / (1.0 + true_sr), cy + dy / (1.0 + true_sr));
                let b = sample(cx + dx / (1.0 + true_sb), cy + dy / (1.0 + true_sb));
                let i = (y * w + x) * 3;
                data[i] = r as f32;
                data[i + 1] = g as f32;
                data[i + 2] = b as f32;
            }
        }

        let out = apply_ca_removal_adaptive(&data, w, h);
        // Green anchor untouched, fringe channels moved.
        let mut max_green_delta = 0.0f32;
        let mut red_delta_sum = 0.0f32;
        for i in 0..w * h {
            max_green_delta = max_green_delta.max((out[i * 3 + 1] - data[i * 3 + 1]).abs());
            red_delta_sum += (out[i * 3] - data[i * 3]).abs();
        }
        assert_eq!(max_green_delta, 0.0, "green is the anchor");
        assert!(
            red_delta_sum > 0.0,
            "adaptive pass must alter the red channel when fringe is present"
        );

        // A CA-free (flat) image must come back effectively unchanged: any
        // resampling of a constant field is the same constant.
        let clean = vec![0.5f32; w * h * 3];
        let out = apply_ca_removal_adaptive(&clean, w, h);
        let max_delta = out
            .iter()
            .zip(clean.iter())
            .map(|(o, c)| (o - c).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_delta < 1e-5,
            "flat image must be unchanged by the adaptive pass, max delta {max_delta}"
        );
    }

    #[test]
    fn bilateral_nr_flattens_noise_but_preserves_edges() {
        let w = 48usize;
        let h = 32usize;
        // Flat noisy left half, sharp vertical edge to a clean right half.
        let mut data = vec![0.0f32; w * h * 3];
        let noise: [f32; 8] = [0.03, -0.025, 0.02, -0.018, 0.028, -0.03, 0.022, -0.02];
        for y in 0..h {
            for x in 0..w {
                let v = if x < w / 2 {
                    0.4 + noise[(y * w + x) % noise.len()]
                } else {
                    0.9
                };
                for c in 0..3 {
                    data[(y * w + x) * 3 + c] = v;
                }
            }
        }
        let run = |s: RawNoiseReduction| apply_bilateral_nr(&data, w, h, s);

        // Deterministic.
        assert_eq!(
            run(RawNoiseReduction::Medium),
            run(RawNoiseReduction::Medium)
        );

        // Flat region: the filtered variance is below the input variance.
        let flat_var = |img: &[f32]| -> f32 {
            let mut acc = 0.0f32;
            let mut n = 0u32;
            for y in 2..h - 2 {
                for x in 2..w / 2 - 2 {
                    let d = img[(y * w + x) * 3] - 0.4;
                    acc += d * d;
                    n += 1;
                }
            }
            acc / n as f32
        };
        let input_var = flat_var(&data);
        for strength in [
            RawNoiseReduction::Low,
            RawNoiseReduction::Medium,
            RawNoiseReduction::High,
        ] {
            let out = run(strength);
            assert!(
                flat_var(&out) < input_var * 0.5,
                "{strength:?} must reduce flat-region variance ({} -> {})",
                input_var,
                flat_var(&out)
            );
        }

        // Edge: the step survives with most of its contrast on every level.
        for strength in [
            RawNoiseReduction::Low,
            RawNoiseReduction::Medium,
            RawNoiseReduction::High,
        ] {
            let out = run(strength);
            let left = out[(h / 2) * w * 3 + (w / 2 - 3) * 3];
            let right = out[(h / 2) * w * 3 + (w / 2 + 3) * 3];
            assert!(
                right - left > 0.4 * 0.9,
                "{strength:?} must preserve the edge (left={left} right={right})"
            );
        }

        // Tiny images are returned unchanged.
        let tiny = vec![0.5f32; 2 * 2 * 3];
        assert_eq!(
            apply_bilateral_nr(&tiny, 2, 2, RawNoiseReduction::High),
            tiny
        );
    }

    #[test]
    fn mosaic_highlight_recovery_reconstructs_clipped_sample() {
        // RGGB 8x8: a red sample is clipped; its neighbors are clean with a
        // known red/green ratio, so the reconstruction must land at/above the
        // clip level and near the ratio-implied value.
        let cfa = sensor::Cfa::from_name("RGGB").unwrap();
        let w = 8usize;
        let h = 8usize;
        let mut mosaic = vec![0.4f32; w * h];
        // ratio r/g = 1.5 in this synthetic scene.
        for y in 0..h {
            for x in 0..w {
                mosaic[y * w + x] = match cfa.color_at(y, x) {
                    0 => 0.6, // R
                    1 => 0.4, // G
                    _ => 0.4, // B
                };
            }
        }
        let clip_idx = 2 * w + 2; // RGGB: (2,2) is red.
        assert_eq!(cfa.color_at(2, 2), 0);
        mosaic[clip_idx] = 1.0; // Sensor-saturated observation.

        recover_highlights_mosaic(&mut mosaic, &cfa, w, h);
        let recovered = mosaic[clip_idx];
        // The ratio-implied value (0.6) is below the clip level for this
        // synthetic scene, so the never-below-clip floor must engage.
        assert_eq!(recovered, 1.0, "clamp floor must engage, got {recovered}");

        // Unclipped mosaics pass through unchanged.
        let mut clean = vec![0.4f32; w * h];
        let original = clean.clone();
        recover_highlights_mosaic(&mut clean, &cfa, w, h);
        assert_eq!(clean, original);
    }

    #[test]
    fn mosaic_highlight_recovery_tracks_neighbor_ratio_above_clip() {
        // 17x17 RGGB with a radial scene: g = b = 0.9 - 0.1*chebdist(center),
        // r = 1.4*g. The center red sample is clipped (1.4*0.9 = 1.26);
        // ring red samples at distance 2 are unclipped (1.4*0.7 = 0.98), so
        // the ratio statistics must reconstruct ~1.4 * proxy(0.8) = 1.12.
        let cfa = sensor::Cfa::from_name("RGGB").unwrap();
        let (w, h) = (17usize, 17usize);
        let (ccx, ccy) = (8i32, 8i32);
        let mut mosaic = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let dist = (x as i32 - ccx).abs().max((y as i32 - ccy).abs()) as f32;
                let g = (0.9 - 0.1 * dist).max(0.05);
                mosaic[y * w + x] = match cfa.color_at(y, x) {
                    0 => (1.4 * g).min(1.0), // R, limited by sensor white.
                    1 => g,                  // G
                    _ => g,                  // B
                };
            }
        }
        let clip_idx = 8 * w + 8;
        assert_eq!(cfa.color_at(8, 8), 0);
        assert!(mosaic[clip_idx] >= 1.0, "center red must start clipped");

        recover_highlights_mosaic(&mut mosaic, &cfa, w, h);
        let recovered = mosaic[clip_idx];
        assert!(recovered >= 1.0, "must stay at/above clip, got {recovered}");
        assert!(
            (recovered - 1.12).abs() <= 0.1,
            "reconstruction should track the neighbor ratio (~1.12), got {recovered}"
        );
    }

    #[test]
    fn mosaic_highlight_recovers_quantized_large_clipped_region() {
        let cfa = sensor::Cfa::from_name("GBRG").unwrap();
        let (w, h) = (64, 64);
        let mut mosaic = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let inside = (12..52).contains(&x) && (12..52).contains(&y);
                mosaic[y * w + x] = match (cfa.color_at(y, x), inside) {
                    (1, true) => 0.9992185, // 4092 of a 4095 white, black 256
                    (1, false) => 0.9,
                    (_, true) => 0.8,
                    (_, false) => 0.6,
                };
            }
        }
        let measured_highlight = 34 * w + 34;
        assert_eq!(cfa.color_at(34, 34), 1);
        mosaic[measured_highlight] = 1.4;
        let original = mosaic.clone();
        recover_highlights_mosaic_with_clip(&mut mosaic, &cfa, w, h, [0.9992184; 4]);
        // The center has no unclipped green in a 5x5 neighborhood. The
        // surrounding 0.9/0.6 ratio predicts 1.2 from the 0.8 proxy.
        let center = 32 * w + 32;
        assert_eq!(cfa.color_at(32, 32), 1);
        assert!((mosaic[center] - 1.2).abs() < 0.06, "{}", mosaic[center]);
        assert_eq!(mosaic[measured_highlight], 1.4);
        for i in 0..mosaic.len() {
            if original[i] < 0.9992184 {
                assert_eq!(mosaic[i], original[i], "unclipped sample {i}");
            }
        }
        // A frame with all three planes clipped has no trustworthy donor.
        let mut clipped = vec![1.0; w * h];
        recover_highlights_mosaic_with_clip(&mut clipped, &cfa, w, h, [0.9992184; 4]);
        assert_eq!(clipped, vec![1.0; w * h]);
    }

    #[test]
    fn rgb_highlight_recovery_reconstructs_clipped_channel() {
        let w = 9usize;
        let h = 9usize;
        let clip = [1.0f32, 1.0, 1.0];
        // Local-scene ratio r = 1.4 * g. Neighbors: g=0.7, r=0.98 (unclipped);
        // hot pixel: g=0.8, r=1.12 (clipped). Reconstruction should recover
        // proxy(0.8) * ratio(1.4) = 1.12.
        let mut data = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let hot = (x, y) == (4, 4);
                let g = if hot { 0.8f32 } else { 0.7f32 };
                let i = (y * w + x) * 3;
                data[i] = 1.4 * g;
                data[i + 1] = g;
                data[i + 2] = 0.7;
            }
        }

        recover_highlights_rgb(&mut data, w, h, &clip);
        let recovered = data[(4 * w + 4) * 3];
        assert!(recovered >= 1.0, "must stay at/above clip, got {recovered}");
        // proxy(hot) = (g + b) / 2 = 0.75; ratio = 0.98 / 0.7 = 1.4.
        assert!(
            (recovered - 1.05).abs() < 0.02,
            "should track the neighbor ratio (~1.05), got {recovered}"
        );

        // Unclipped data passes through unchanged.
        let mut clean = vec![0.3f32; w * h * 3];
        let original = clean.clone();
        recover_highlights_rgb(&mut clean, w, h, &clip);
        assert_eq!(clean, original);
    }

    /// Synthetic-DNG builders for the extract_metadata plumbing test.
    mod dng_fixture {
        pub(crate) fn warp_rectilinear_record(rad: &[f64; 4]) -> Vec<u8> {
            let mut payload = Vec::new();
            payload.extend_from_slice(&1u32.to_be_bytes()); // planes
            for v in rad {
                payload.extend_from_slice(&v.to_bits().to_be_bytes());
            }
            for v in [0.0f64; 2] {
                payload.extend_from_slice(&v.to_bits().to_be_bytes());
            }
            for v in [0.5f64; 2] {
                payload.extend_from_slice(&v.to_bits().to_be_bytes());
            }
            let mut record = Vec::new();
            record.extend_from_slice(&1u32.to_be_bytes()); // WarpRectilinear
            record.extend_from_slice(&0x0103_0000u32.to_be_bytes());
            record.extend_from_slice(&0u32.to_be_bytes());
            record.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            record.extend_from_slice(&payload);
            record
        }

        pub(crate) fn opcode_list(records: Vec<Vec<u8>>) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&(records.len() as u32).to_be_bytes());
            for r in records {
                out.extend_from_slice(&r);
            }
            out
        }

        /// Minimal little-endian TIFF: IFD0 -> SubIFDs -> IFD1 (OpcodeList2).
        pub(crate) fn tiff_with_subifd_opcode_list(list: &[u8]) -> Vec<u8> {
            let header_len = 8usize;
            let ifd0_len = 2 + 12 + 4;
            let ifd1_offset = header_len + ifd0_len;
            let ifd1_len = 2 + 12 + 4;
            let list_offset = ifd1_offset + ifd1_len;

            let mut out = Vec::new();
            out.extend_from_slice(b"II");
            out.extend_from_slice(&42u16.to_le_bytes());
            out.extend_from_slice(&(header_len as u32).to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&330u16.to_le_bytes()); // SubIFDs
            out.extend_from_slice(&4u16.to_le_bytes()); // LONG
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&(ifd1_offset as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&51009u16.to_le_bytes()); // OpcodeList2
            out.extend_from_slice(&7u16.to_le_bytes()); // UNDEFINED
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            out.extend_from_slice(&(list_offset as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            assert_eq!(out.len(), list_offset);
            out.extend_from_slice(list);
            out
        }
    }

    #[test]
    fn extract_metadata_surfaces_dng_opcode_lens_profile() {
        // Full plumbing: a synthetic TIFF-in-.dng carrying a WarpRectilinear
        // OpcodeList2 in a SubIFD must yield the mapped lens profile through
        // the same extract_metadata entry point the input path uses.
        let list = dng_fixture::opcode_list(vec![dng_fixture::warp_rectilinear_record(&[
            1.0, 0.10, 0.02, 0.0,
        ])]);
        let tiff = dng_fixture::tiff_with_subifd_opcode_list(&list);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opcode.dng");
        std::fs::write(&path, &tiff).unwrap();

        let (_summary, profile) = RawProcessor::extract_metadata(&path).unwrap();
        let profile = profile.expect("WarpRectilinear must surface as a lens profile");
        let warp = profile.rectilinear_warp.expect("exact warp");
        assert_eq!(warp.planes[0].radial, [1.0, 0.10, 0.02, 0.0]);
        assert!(profile.vignetting.is_empty());
    }
}
