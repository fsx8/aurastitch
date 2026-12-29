use std::collections::{BTreeMap, BTreeSet};

use image::GenericImageView;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    photometric::LumaCoefficients,
    types::{CameraPose, Projection},
    Error,
};

fn decode_u8(v: u8, input_decode: crate::color::InputDecodePolicy) -> f32 {
    match input_decode {
        crate::color::InputDecodePolicy::AssumeSRGB => crate::photometric::srgb_u8_to_linear_f32(v),
        crate::color::InputDecodePolicy::AssumeLinear => (v as f32) / 255.0,
    }
}

fn decode_u16(v: u16, input_decode: crate::color::InputDecodePolicy) -> f32 {
    match input_decode {
        crate::color::InputDecodePolicy::AssumeSRGB => {
            crate::color::transfer::srgb_u16_to_linear_f32(v)
        }
        crate::color::InputDecodePolicy::AssumeLinear => (v as f32) / 65535.0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExposureCompStrength {
    Off,
    On,
    Strong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExposureMode {
    Scalar,
    Rgb,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExposureCompParams {
    #[serde(default = "ExposureCompStrength::default_off")]
    pub strength: ExposureCompStrength,
    #[serde(default = "ExposureMode::default_scalar")]
    pub mode: ExposureMode,
    #[serde(default)]
    pub reference_image_idx: Option<u32>,
    #[serde(default)]
    pub per_image_gains: BTreeMap<u32, ImageGain>,
    /// Near-saturation exclusion threshold: overlap samples with any linear-RGB
    /// channel >= this are skipped so clipped pixels cannot bias the gain
    /// solve. Default 0.999 — the previously hard-coded value, so the default
    /// is behavior-neutral. Use >= 1.0 (e.g. 2.0) to disable the exclusion.
    #[serde(default = "ExposureCompParams::default_saturation_threshold")]
    pub saturation_threshold: f64,
}

impl ExposureCompParams {
    fn default_saturation_threshold() -> f64 {
        0.999
    }
}

impl Default for ExposureCompParams {
    fn default() -> Self {
        Self {
            strength: ExposureCompStrength::Off,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: Self::default_saturation_threshold(),
        }
    }
}

impl ExposureCompStrength {
    fn default_off() -> Self {
        ExposureCompStrength::Off
    }
}

impl ExposureMode {
    fn default_scalar() -> Self {
        ExposureMode::Scalar
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]

pub struct ImageGain {
    pub gain_rgb: [f32; 3],

    pub enabled: bool,

    #[serde(default)]
    pub group_id: Option<String>,
}

impl Default for ImageGain {
    fn default() -> Self {
        Self {
            gain_rgb: [1.0, 1.0, 1.0],

            enabled: true,

            group_id: None,
        }
    }
}

#[derive(Debug)]
pub struct ExposureContext<'a> {
    pub images: &'a [image::DynamicImage],
    pub cameras: &'a [CameraPose],
    pub masks: &'a BTreeMap<u32, crate::render::MaskImage>,
    pub projection: Projection,
    pub params: &'a ExposureCompParams,
    pub image_group_ids: Option<&'a BTreeMap<u32, String>>,
    /// Overlap-estimate sampling budget root: roughly `sample_grid²` grid
    /// points per pair are examined by the shared even grid
    /// sampler. Historically the root of an n×n
    /// cell-center grid; the budget reading keeps existing values (e.g. 32
    /// -> ~1024 points) meaningful.
    pub sample_grid: u32,
    /// Cap on kept correspondence samples per overlap edge (stride-thinned
    /// deterministic grid samples, never RNG).
    pub samples_per_edge: u32,
    pub overlap_threshold: f64,
    pub input_decode: crate::color::InputDecodePolicy,
    /// Viewpoint plane axis ("x"/"y"/"z") used to map world directions back to
    /// pixels; must match the axis the render itself uses.
    pub viewpoint_plane_axis: String,
    /// Image positions held out of the solve (the per-image "optimize
    /// exposure" checklist): they contribute no overlap edges and keep an
    /// identity gain, so they cannot influence the gains of included images.
    /// Positions (== image ids at the point the pipeline builds this), not
    /// project-session ids.
    pub excluded_images: Option<&'a [u32]>,
    /// Legacy working-space thresholds for callers without sensor flags.
    pub sensor_clip_levels: Option<&'a [Option<[f64; 3]>]>,
    /// Per-source sensor flags recorded at the requested saturation threshold.
    pub sensor_clipping: Option<&'a [Option<std::sync::Arc<crate::raw::SensorClipping>>]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExposureResult {
    pub gains: Vec<ImageGain>,
    pub warnings: Vec<String>,
    pub edges_used: Vec<(usize, usize)>,
}

pub trait ExposureCompensator {
    fn compute_gains(&self, ctx: &ExposureContext) -> Result<ExposureResult, Error>;
}

#[derive(Debug, Default)]
pub struct CpuExposureCompensator;

#[derive(Debug, Clone)]
struct Edge {
    a: usize,
    b: usize,
    w: f64,
    log_r: [f64; 4], // [scalar, r, g, b] in log space; scalar stored in [0]
}

/// Grid points examined per kept sample cap when enumerating correspondence
/// samples (see `sampling::pair_correspondence_samples`). High enough that
/// the cap is normally reached even for narrow overlaps / fisheye circles,
/// low enough to bound the reprojection work.
pub const PAIR_GRID_OVERSAMPLE: usize = 16;

fn clamp_range(strength: ExposureCompStrength) -> (f64, f64) {
    match strength {
        ExposureCompStrength::Off => (1.0, 1.0),
        ExposureCompStrength::On => (0.5, 2.0),
        ExposureCompStrength::Strong => (0.25, 4.0),
    }
}

/// Apply per-image gain overrides as final absolute gains (they replace the
/// solved value wholesale, including the group label carried by the override
/// entry). An explicit per-image gain is user-authored render state (like a
/// pose edit) and intentionally wins over an exclusion: exclusion holds the
/// image out of the SOLVE (it neither influences nor receives solved gains),
/// while an override is a direct instruction for that image's gain.
fn apply_per_image_gains(gains: &mut [ImageGain], per_image_gains: &BTreeMap<u32, ImageGain>) {
    for (idx, gain) in gains.iter_mut().enumerate() {
        if let Some(override_gain) = per_image_gains.get(&(idx as u32)) {
            *gain = override_gain.clone();
        }
    }
}

/// Bilinear linear-RGB sampler over a `DynamicImage` under an input decode
/// policy. `pub(crate)` so the EMoR response fitter (`response_fit.rs`)
/// reuses the exact same per-format sampling arms (decode-before-interpolate)
/// instead of a diverging copy.
pub(crate) fn sample_linear_rgb(
    img: &image::DynamicImage,
    x: f64,
    y: f64,
    input_decode: crate::color::InputDecodePolicy,
) -> [f64; 3] {
    let (w, h) = img.dimensions();
    if x < 0.0 || y < 0.0 || x > (w as f64) - 1.0 || y > (h as f64) - 1.0 {
        return [0.0, 0.0, 0.0];
    }
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = (x - x0 as f64) as f32;
    let ty = (y - y0 as f64) as f32;

    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;

    match img {
        image::DynamicImage::ImageRgba8(rgba) => {
            let p00 = rgba.get_pixel(x0, y0).0;
            let p10 = rgba.get_pixel(x1, y0).0;
            let p01 = rgba.get_pixel(x0, y1).0;
            let p11 = rgba.get_pixel(x1, y1).0;

            let mut out = [0.0f64; 3];
            for c in 0..3 {
                let a0 = lerp(
                    decode_u8(p00[c], input_decode),
                    decode_u8(p10[c], input_decode),
                    tx,
                );
                let a1 = lerp(
                    decode_u8(p01[c], input_decode),
                    decode_u8(p11[c], input_decode),
                    tx,
                );
                out[c] = lerp(a0, a1, ty) as f64;
            }
            out
        }
        image::DynamicImage::ImageRgb32F(rgb32f) => {
            let p00 = rgb32f.get_pixel(x0, y0).0;
            let p10 = rgb32f.get_pixel(x1, y0).0;
            let p01 = rgb32f.get_pixel(x0, y1).0;
            let p11 = rgb32f.get_pixel(x1, y1).0;

            let mut out = [0.0f64; 3];
            for c in 0..3 {
                let a0 = lerp(p00[c], p10[c], tx);
                let a1 = lerp(p01[c], p11[c], tx);
                out[c] = lerp(a0, a1, ty) as f64;
            }
            out
        }
        image::DynamicImage::ImageRgb8(rgb8) => {
            let p00 = rgb8.get_pixel(x0, y0).0;
            let p10 = rgb8.get_pixel(x1, y0).0;
            let p01 = rgb8.get_pixel(x0, y1).0;
            let p11 = rgb8.get_pixel(x1, y1).0;

            let mut out = [0.0f64; 3];
            for c in 0..3 {
                let a0 = lerp(
                    decode_u8(p00[c], input_decode),
                    decode_u8(p10[c], input_decode),
                    tx,
                );
                let a1 = lerp(
                    decode_u8(p01[c], input_decode),
                    decode_u8(p11[c], input_decode),
                    tx,
                );
                out[c] = lerp(a0, a1, ty) as f64;
            }
            out
        }
        image::DynamicImage::ImageRgb16(rgb16) => {
            let p00 = rgb16.get_pixel(x0, y0).0;
            let p10 = rgb16.get_pixel(x1, y0).0;
            let p01 = rgb16.get_pixel(x0, y1).0;
            let p11 = rgb16.get_pixel(x1, y1).0;

            let mut out = [0.0f64; 3];
            for c in 0..3 {
                let a0 = lerp(
                    decode_u16(p00[c], input_decode),
                    decode_u16(p10[c], input_decode),
                    tx,
                );
                let a1 = lerp(
                    decode_u16(p01[c], input_decode),
                    decode_u16(p11[c], input_decode),
                    tx,
                );
                out[c] = lerp(a0, a1, ty) as f64;
            }
            out
        }
        image::DynamicImage::ImageRgba16(rgba16) => {
            let p00 = rgba16.get_pixel(x0, y0).0;
            let p10 = rgba16.get_pixel(x1, y0).0;
            let p01 = rgba16.get_pixel(x0, y1).0;
            let p11 = rgba16.get_pixel(x1, y1).0;

            let mut out = [0.0f64; 3];
            for c in 0..3 {
                let a0 = lerp(
                    decode_u16(p00[c], input_decode),
                    decode_u16(p10[c], input_decode),
                    tx,
                );
                let a1 = lerp(
                    decode_u16(p01[c], input_decode),
                    decode_u16(p11[c], input_decode),
                    tx,
                );
                out[c] = lerp(a0, a1, ty) as f64;
            }
            out
        }
        _ => {
            // Fetch only four pixels. Converting the entire source here made
            // grayscale sampling O(image area) per sample and quantized float
            // RGBA before applying a second sRGB decode.
            let fetch = |px, py| -> [f32; 3] {
                match img {
                    image::DynamicImage::ImageRgba32F(rgba) => {
                        let p = rgba.get_pixel(px, py).0;
                        [p[0], p[1], p[2]]
                    }
                    image::DynamicImage::ImageLuma16(gray) => {
                        [decode_u16(gray.get_pixel(px, py).0[0], input_decode); 3]
                    }
                    image::DynamicImage::ImageLumaA16(gray) => {
                        [decode_u16(gray.get_pixel(px, py).0[0], input_decode); 3]
                    }
                    _ => {
                        let p = img.get_pixel(px, py).0;
                        [
                            decode_u8(p[0], input_decode),
                            decode_u8(p[1], input_decode),
                            decode_u8(p[2], input_decode),
                        ]
                    }
                }
            };
            let p00 = fetch(x0, y0);
            let p10 = fetch(x1, y0);
            let p01 = fetch(x0, y1);
            let p11 = fetch(x1, y1);
            let mut out = [0.0; 3];
            for c in 0..3 {
                out[c] = lerp(lerp(p00[c], p10[c], tx), lerp(p01[c], p11[c], tx), ty) as f64;
            }
            out
        }
    }
}

/// Per-image channel saturation thresholds: with sensor clip levels present
/// the exclusion scales per channel (`v[c] >= sat * clip[c]`); without them
/// the historical global threshold applies unchanged to every channel.
pub(crate) fn channel_saturation_thresholds(
    clip_levels: Option<&[Option<[f64; 3]>]>,
    image: usize,
    saturation_threshold: f64,
) -> [f64; 3] {
    match clip_levels.and_then(|cl| cl.get(image).and_then(|c| c.as_ref())) {
        Some(clips) => [
            saturation_threshold * clips[0],
            saturation_threshold * clips[1],
            saturation_threshold * clips[2],
        ],
        None => [saturation_threshold; 3],
    }
}

/// True when any channel of `rgb` reaches its per-channel saturation
/// threshold (see [`channel_saturation_thresholds`]).
pub(crate) fn any_channel_saturated(rgb: [f64; 3], thresholds: [f64; 3]) -> bool {
    rgb[0] >= thresholds[0] || rgb[1] >= thresholds[1] || rgb[2] >= thresholds[2]
}

/// A sensor flag takes precedence over a working-space channel threshold.
pub(crate) fn sample_saturated(
    clipping: Option<&[Option<std::sync::Arc<crate::raw::SensorClipping>>]>,
    levels: Option<&[Option<[f64; 3]>]>,
    image: usize,
    position: (f64, f64),
    rgb: [f64; 3],
    threshold: f64,
) -> bool {
    if let Some(Some(mask)) = clipping.and_then(|maps| maps.get(image)) {
        return mask.sample(position.0, position.1);
    }
    any_channel_saturated(rgb, channel_saturation_thresholds(levels, image, threshold))
}

fn luma(rgb: [f64; 3]) -> f64 {
    let k = LumaCoefficients::default();
    (rgb[0] * k.r as f64) + (rgb[1] * k.g as f64) + (rgb[2] * k.b as f64)
}

fn median_log_ratio(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some(0.5 * (values[mid - 1] + values[mid]))
    }
}

fn connected_components(n: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in edges {
        adj[a].push(b);
        adj[b].push(a);
    }
    let mut seen = vec![false; n];
    let mut comps = Vec::new();
    for i in 0..n {
        if seen[i] {
            continue;
        }
        let mut stack = vec![i];
        seen[i] = true;
        let mut comp = Vec::new();
        while let Some(v) = stack.pop() {
            comp.push(v);
            for &u in &adj[v] {
                if !seen[u] {
                    seen[u] = true;
                    stack.push(u);
                }
            }
        }
        comp.sort();
        comps.push(comp);
    }
    comps
}

fn solve_component(
    component: &[usize],
    edges: &[Edge],
    channel: usize,
    image_to_node: &[usize],
    node_count: usize,
) -> Result<Vec<f64>, Error> {
    // Solve for x = log(gain) for each node.
    let mut a = nalgebra::DMatrix::<f64>::zeros(node_count, node_count);
    let mut b = nalgebra::DVector::<f64>::zeros(node_count);

    for e in edges {
        let na = image_to_node[e.a];
        let nb = image_to_node[e.b];
        let w = e.w.max(0.0);
        if w == 0.0 {
            continue;
        }
        if na == nb {
            continue; // Internal to a group, doesn't help solve relative gain
        }
        a[(na, na)] += w;
        a[(nb, nb)] += w;
        a[(na, nb)] -= w;
        a[(nb, na)] -= w;
        b[na] += w * e.log_r[channel];
        b[nb] -= w * e.log_r[channel];
    }

    // Anchor the first node to log(gain)=0.
    let anchor = 0usize;
    for j in 0..node_count {
        a[(anchor, j)] = 0.0;
        a[(j, anchor)] = 0.0;
    }
    a[(anchor, anchor)] = 1.0;
    b[anchor] = 0.0;

    let x = a
        .lu()
        .solve(&b)
        .ok_or_else(|| Error::InvalidControlPoints {
            message: "exposure solve failed (singular matrix)".to_string(),
        })?;

    // Return the log-gain for each IMAGE in the component.
    let mut res = Vec::with_capacity(component.len());
    for &global_idx in component {
        let node_idx = image_to_node[global_idx];
        res.push(x[node_idx]);
    }
    Ok(res)
}

impl ExposureCompensator for CpuExposureCompensator {
    /// Gain assembly precedence (see the in-body comment at the assembly
    /// site for the full contract): per-component solve → log-space gauge
    /// normalization to the reference/anchor → one strength clamp →
    /// per-image overrides as final absolute gains. `Off` short-circuits to
    /// identity gains (no solve, no normalization, no overrides) — white
    /// balance is a separate stage and still applies on top.
    fn compute_gains(&self, ctx: &ExposureContext) -> Result<ExposureResult, Error> {
        self.compute(ctx, false)
    }
}

impl CpuExposureCompensator {
    /// Protect an ordinary developed capture against a dark implicit
    /// reference that would darken the majority of its source images.
    pub fn compute_gains_for_developed_capture(
        &self,
        ctx: &ExposureContext,
    ) -> Result<ExposureResult, Error> {
        self.compute(ctx, true)
    }

    fn compute(
        &self,
        ctx: &ExposureContext,
        protect_developed_exposure: bool,
    ) -> Result<ExposureResult, Error> {
        let n = ctx.images.len().min(ctx.cameras.len());
        if n == 0 {
            return Ok(ExposureResult {
                gains: Vec::new(),
                warnings: Vec::new(),
                edges_used: Vec::new(),
            });
        }
        if matches!(ctx.params.strength, ExposureCompStrength::Off) {
            return Ok(ExposureResult {
                gains: vec![ImageGain::default(); n],
                warnings: Vec::new(),
                edges_used: Vec::new(),
            });
        }

        let excluded: BTreeSet<usize> = ctx
            .excluded_images
            .unwrap_or(&[])
            .iter()
            .copied()
            .filter(|id| (*id as usize) < n)
            .map(|id| id as usize)
            .collect();

        let dims: Vec<(u32, u32)> = ctx.images.iter().map(|img| img.dimensions()).collect();

        // Build overlap edges. Excluded images contribute no edges: the solve
        // never sees their samples, so they cannot bias included gains.
        let mut overlap_pairs = Vec::new();
        for i in 0..n {
            if excluded.contains(&i) {
                continue;
            }
            for j in (i + 1)..n {
                if excluded.contains(&j) {
                    continue;
                }
                let o = crate::photometric::overlap::estimate_pairwise_overlap_sized(
                    &ctx.cameras[i],
                    &ctx.cameras[j],
                    dims[i],
                    dims[j],
                    ctx.projection,
                    ctx.sample_grid,
                    &ctx.viewpoint_plane_axis,
                )?;
                if o > ctx.overlap_threshold {
                    overlap_pairs.push((i, j, o));
                }
            }
        }

        let edge_for = |&(a, b, overlap): &(usize, usize, f64)| -> Result<Option<Edge>, Error> {
            let (aw, ah) = dims[a];
            let (bw, bh) = dims[b];
            if aw == 0 || ah == 0 || bw == 0 || bh == 0 {
                return Ok(None);
            }

            let mut logs_scalar = Vec::<f64>::new();
            let mut logs_r = Vec::<f64>::new();
            let mut logs_g = Vec::<f64>::new();
            let mut logs_b = Vec::<f64>::new();

            // Shared deterministic grid sampler:
            // even grid over image A, sphere-direction reprojection
            // into B, capped by stride thinning to `samples_per_edge`. No
            // RNG anywhere; fisheye out-of-circle points are skipped before
            // any cap is spent. Masks and the near-black/near-saturation
            // filters below still run per kept sample.
            let pair = crate::photometric::sampling::pair_correspondence_samples(
                &ctx.cameras[a],
                &ctx.cameras[b],
                (aw, ah),
                (bw, bh),
                (ctx.samples_per_edge.max(1) as usize) * PAIR_GRID_OVERSAMPLE,
                ctx.samples_per_edge.max(1) as usize,
                &ctx.viewpoint_plane_axis,
            );

            let sat = ctx.params.saturation_threshold.max(0.0);
            for (x, y, xb, yb) in &pair.samples {
                if let Some(mask) = ctx.masks.get(&(a as u32)) {
                    if mask.width != aw || mask.height != ah {
                        return Err(Error::InvalidControlPoints {
                            message: format!(
                                "mask for image {a} has wrong dimensions: {}x{} expected {aw}x{ah}",
                                mask.width, mask.height
                            ),
                        });
                    }
                    if mask.sample_nearest(*x, *y) <= 1e-6 {
                        continue;
                    }
                }
                if let Some(mask) = ctx.masks.get(&(b as u32)) {
                    if mask.width != bw || mask.height != bh {
                        return Err(Error::InvalidControlPoints {
                            message: format!(
                                "mask for image {b} has wrong dimensions: {}x{} expected {bw}x{bh}",
                                mask.width, mask.height
                            ),
                        });
                    }
                    if mask.sample_nearest(*xb, *yb) <= 1e-6 {
                        continue;
                    }
                }

                let area = |image: usize, x: f64, y: f64| {
                    crate::photometric::sampling::sample_area(dims[image], x, y, |x, y| {
                        sample_linear_rgb(&ctx.images[image], x, y, ctx.input_decode)
                    })
                };
                let (ca, ca_peak) = area(a, *x, *y);
                let (cb, cb_peak) = area(b, *xb, *yb);
                let ya = luma(ca);
                let luma_b = luma(cb);

                if ya <= 1e-4
                    || luma_b <= 1e-4
                    || sample_saturated(
                        ctx.sensor_clipping,
                        ctx.sensor_clip_levels,
                        a,
                        (*x, *y),
                        ca_peak,
                        sat,
                    )
                    || sample_saturated(
                        ctx.sensor_clipping,
                        ctx.sensor_clip_levels,
                        b,
                        (*xb, *yb),
                        cb_peak,
                        sat,
                    )
                {
                    continue;
                }
                let r = ya / luma_b;
                if !r.is_finite() || r <= 0.0 {
                    continue;
                }
                logs_scalar.push(r.ln());

                if matches!(ctx.params.mode, ExposureMode::Rgb) {
                    for (va, vb, out) in [
                        (ca[0], cb[0], &mut logs_r),
                        (ca[1], cb[1], &mut logs_g),
                        (ca[2], cb[2], &mut logs_b),
                    ] {
                        if va <= 1e-4 || vb <= 1e-4 {
                            continue;
                        }
                        let rr = va / vb;
                        if rr.is_finite() && rr > 0.0 {
                            out.push(rr.ln());
                        }
                    }
                }
            }

            // Only accepted observations support this edge. Counting the
            // requested cap gives a nearly clipped or masked-out overlap the
            // same influence as a densely sampled one in graph cycles.
            let usable_samples = logs_scalar.len();
            let Some(med_scalar_raw) = median_log_ratio(&mut logs_scalar) else {
                return Ok(None);
            };
            // We want gains such that: g_a * Y_a ~= g_b * Y_b
            // => log(g_a) - log(g_b) ~= log(Y_b) - log(Y_a) = -log(Y_a / Y_b)
            let med_scalar = -med_scalar_raw;
            let mut log_r = [med_scalar, 0.0, 0.0, 0.0];
            if matches!(ctx.params.mode, ExposureMode::Rgb) {
                if let Some(m) = median_log_ratio(&mut logs_r) {
                    log_r[1] = -m;
                } else {
                    log_r[1] = med_scalar;
                }
                if let Some(m) = median_log_ratio(&mut logs_g) {
                    log_r[2] = -m;
                } else {
                    log_r[2] = med_scalar;
                }
                if let Some(m) = median_log_ratio(&mut logs_b) {
                    log_r[3] = -m;
                } else {
                    log_r[3] = med_scalar;
                }
            } else {
                log_r[1] = med_scalar;
                log_r[2] = med_scalar;
                log_r[3] = med_scalar;
            }

            Ok(Some(Edge {
                a,
                b,
                w: overlap.max(0.0) * usable_samples as f64,
                log_r,
            }))
        };
        // Pairs are independent; collecting keeps their order, so the solve
        // does not depend on the thread count.
        let edges: Vec<Edge> = overlap_pairs
            .par_iter()
            .map(edge_for)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect();
        let edges_used: Vec<(usize, usize)> = edges.iter().map(|e| (e.a, e.b)).collect();

        let comps = connected_components(n, &edges_used);
        // RAW sets can span several stops even without brackets. If every
        // source supplies real sensor clipping information and the solve is
        // connected, the absolute exposure is free to move when the default
        // anchor would otherwise cause the clamp to break relative gains.
        let connected_scalar = comps.len() == 1 && matches!(ctx.params.mode, ExposureMode::Scalar);
        let adjust_automatic_raw_anchor = connected_scalar
            && ctx
                .sensor_clipping
                .is_some_and(|masks| masks.len() == n && masks.iter().all(Option::is_some));
        let mut warnings = Vec::new();
        if comps.len() > 1 {
            warnings.push(format!(
                "exposure compensation overlap graph is disconnected ({} components)",
                comps.len()
            ));
        }

        let (min_g, max_g) = clamp_range(ctx.params.strength);
        let (mut ln_min, mut ln_max) = (min_g.ln(), max_g.ln());

        // Map images to nodes for grouping.
        let mut image_to_node = vec![0usize; n];
        let mut group_to_node = BTreeMap::new();
        let mut node_count = 0usize;

        for (i, image_to_node_i) in image_to_node.iter_mut().enumerate() {
            if let Some(gid) = ctx.image_group_ids.and_then(|m| m.get(&(i as u32))) {
                if let Some(&node_idx) = group_to_node.get(gid) {
                    *image_to_node_i = node_idx;
                } else {
                    *image_to_node_i = node_count;
                    group_to_node.insert(gid.clone(), node_count);
                    node_count += 1;
                }
            } else {
                *image_to_node_i = node_count;
                node_count += 1;
            }
        }

        // Solve each connected component independently, keeping the raw
        // per-image LOG gains. Each component's solution is gauged to its
        // own first node; the gauge offset is removed below, against the
        // reference (or anchor) image, BEFORE the strength clamp is applied.
        let mut log_gains = vec![[0.0f64; 3]; n];
        for comp in comps {
            if comp.is_empty() {
                continue;
            }

            // We need to know which nodes are present in this component to solve correctly.
            // For simplicity in a Laplacian solve, we re-index nodes locally for this component.
            let mut comp_nodes = BTreeSet::new();
            for &i in &comp {
                comp_nodes.insert(image_to_node[i]);
            }
            let comp_node_count = comp_nodes.len();
            let mut node_map = BTreeMap::new(); // global node idx -> local node idx
            for (local, &global) in comp_nodes.iter().enumerate() {
                node_map.insert(global, local);
            }
            let mut comp_image_to_node = vec![0usize; n];
            for &i in &comp {
                comp_image_to_node[i] = node_map[&image_to_node[i]];
            }

            let x_scalar = solve_component(&comp, &edges, 0, &comp_image_to_node, comp_node_count)?;
            let mut x_r = x_scalar.clone();
            let mut x_g = x_scalar.clone();
            let mut x_b = x_scalar.clone();

            if matches!(ctx.params.mode, ExposureMode::Rgb) {
                x_r = solve_component(&comp, &edges, 1, &comp_image_to_node, comp_node_count)?;
                x_g = solve_component(&comp, &edges, 2, &comp_image_to_node, comp_node_count)?;
                x_b = solve_component(&comp, &edges, 3, &comp_image_to_node, comp_node_count)?;
            }

            // Map local solution back to global indices.
            for (local, &global) in comp.iter().enumerate() {
                log_gains[global] = [x_r[local], x_g[local], x_b[local]];
            }
        }

        // Gain assembly precedence (documented contract; the EMoR
        // replacement stage in panobella-pipeline composes with the same
        // order):
        //
        //   1. solved log gains, gauged per component (above);
        //   2. gauge normalization to the reference image or an automatic
        //      anchor, in log space per channel;
        //   3. ONE strength clamp in log space, against that reference
        //      frame;
        //   4. per-image `exposure_gain_rgb` overrides as FINAL ABSOLUTE
        //      gains (user-authored render state, like a pose edit: they
        //      intentionally win over an exclusion and over the solved
        //      values, and are never rescaled by the gauge);
        //   5. (pipeline-level) white-balance multipliers applied last.
        //
        // Normalizing before clamping matters for drifted sets: clamping
        // against the per-component node-0 gauge and only then rescaling by
        // the reference gain distorted relative gains whenever the
        // reference sat outside the strength range relative to node 0, and
        // rescaled an override placed on the reference/anchor image itself.
        let mut norm_log: [f64; 3] = match ctx.params.reference_image_idx {
            Some(ref_idx) => {
                let r = ref_idx as usize;
                if r < n {
                    log_gains[r]
                } else {
                    warnings.push(format!(
                        "reference image index {} is out of bounds ({} images)",
                        ref_idx, n
                    ));
                    [0.0; 3]
                }
            }
            None => {
                // No reference image: anchor on the first solved
                // (non-excluded) image. An all-excluded set has nothing to
                // normalize; overrides still apply as absolute gains.
                let Some(anchor) = (0..n).find(|i| !excluded.contains(i)) else {
                    let mut gains = vec![ImageGain::default(); n];
                    for (idx, lg) in log_gains.iter().enumerate() {
                        gains[idx] = ImageGain {
                            gain_rgb: [
                                lg[0].clamp(ln_min, ln_max).exp() as f32,
                                lg[1].clamp(ln_min, ln_max).exp() as f32,
                                lg[2].clamp(ln_min, ln_max).exp() as f32,
                            ],
                            enabled: true,
                            group_id: ctx
                                .image_group_ids
                                .and_then(|m| m.get(&(idx as u32)))
                                .cloned(),
                        };
                    }
                    apply_per_image_gains(&mut gains, &ctx.params.per_image_gains);
                    return Ok(ExposureResult {
                        gains,
                        warnings,
                        edges_used,
                    });
                };
                log_gains[anchor]
            }
        };
        if adjust_automatic_raw_anchor && ctx.params.reference_image_idx.is_none() {
            let (low, high) = log_gains
                .iter()
                .map(|gain| gain[0])
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), gain| {
                    (low.min(gain), high.max(gain))
                });
            // Fits spanning more than the standard two-stop window would
            // still have visible steps after rebasing. Open the window only
            // as far as the verified RAW ratios require, bounded by Strong.
            if ctx.params.strength == ExposureCompStrength::On && high - low > ln_max - ln_min {
                let half_span = ((high - low) * 0.5).min(4.0_f64.ln());
                (ln_min, ln_max) = (-half_span, half_span);
            }
            norm_log = [fit_automatic_anchor(norm_log[0], low, high, ln_min, ln_max); 3];
        } else if protect_developed_exposure
            && connected_scalar
            && ctx.params.reference_image_idx.is_none()
            && ctx.params.per_image_gains.is_empty()
            && node_count >= 2
        {
            // Exposure groups represent one shooting exposure each. Give
            // them equal weight, even when one has many more frames.
            let mut included = BTreeSet::new();
            let mut levels: Vec<_> = image_to_node
                .iter()
                .zip(&log_gains)
                .filter_map(|(&node, levels)| included.insert(node).then_some(levels[0]))
                .collect();
            levels.sort_unstable_by(f64::total_cmp);
            let n = levels.len();
            let median = (levels[(n - 1) / 2] + levels[n / 2]) * 0.5;
            // Hold the median exposure group at its own level, so the
            // panorama's brightness does not depend on which frame comes
            // first. Measured against reference renders of 14 developed sets,
            // this cut the mean absolute luma error from 4.9 to 3.4 levels
            // (ADR-0042). RAW sets keep their own anchor rule.
            let anchor = fit_automatic_anchor(median, levels[0], levels[n - 1], ln_min, ln_max);
            norm_log = [anchor; 3];
        }

        let mut gains = vec![ImageGain::default(); n];
        for (idx, lg) in log_gains.iter().enumerate() {
            if excluded.contains(&idx) {
                // Held out of the solve: identity gain (never normalized —
                // the image receives no correction), but keep the group
                // label so grouped renders stay consistent.
                gains[idx] = ImageGain {
                    gain_rgb: [1.0, 1.0, 1.0],
                    enabled: true,
                    group_id: ctx
                        .image_group_ids
                        .and_then(|m| m.get(&(idx as u32)))
                        .cloned(),
                };
                continue;
            }
            gains[idx] = ImageGain {
                gain_rgb: [
                    (lg[0] - norm_log[0]).clamp(ln_min, ln_max).exp() as f32,
                    (lg[1] - norm_log[1]).clamp(ln_min, ln_max).exp() as f32,
                    (lg[2] - norm_log[2]).clamp(ln_min, ln_max).exp() as f32,
                ],
                enabled: true,
                group_id: ctx
                    .image_group_ids
                    .and_then(|m| m.get(&(idx as u32)))
                    .cloned(),
            };
        }

        // Per-image overrides last: final absolute gains (step 4 above).
        apply_per_image_gains(&mut gains, &ctx.params.per_image_gains);

        // Warn if we didn't manage to use edges for any image. Excluded
        // images are not "unusable" — they were held out on purpose.
        let used: BTreeSet<usize> = edges_used.iter().flat_map(|(a, b)| [*a, *b]).collect();
        if used.len() + excluded.len() < n {
            warnings.push(format!(
                "exposure compensation: only {} of {} images had usable overlap samples",
                used.len(),
                n
            ));
        }

        Ok(ExposureResult {
            gains,
            warnings,
            edges_used,
        })
    }
}

/// Shift the implicit reference by the smallest amount that keeps all
/// relative gains. If the requested strength cannot cover the solved range,
/// center the range so the extremes lose equal exposure in opposite directions.
fn fit_automatic_anchor(anchor: f64, low: f64, high: f64, ln_min: f64, ln_max: f64) -> f64 {
    let lower = high - ln_max;
    let upper = low - ln_min;
    if lower <= upper {
        anchor.clamp(lower, upper)
    } else {
        (lower + upper) * 0.5
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn automatic_raw_anchor_minimizes_gauge_shift_and_preserves_relative_gains() {
        let stop = 2.0_f64.ln();
        let fit = |lo, hi| super::fit_automatic_anchor(0.0, lo, hi, -stop, stop);
        assert_eq!(fit(-0.2, 0.4), 0.0);
        assert!((fit(-1.1, 0.0) - (stop - 1.1)).abs() < 1e-9);
        assert!((fit(-1.8, 0.0) + 0.9).abs() < 1e-9);
    }

    #[test]
    fn rgba_float_and_gray16_sampling_preserves_linear_values_and_precision() {
        use crate::color::InputDecodePolicy;
        let rgba = image::DynamicImage::ImageRgba32F(image::Rgba32FImage::from_pixel(
            2,
            2,
            image::Rgba([2.0, 0.25, 0.5, 1.0]),
        ));
        assert_eq!(
            super::sample_linear_rgb(&rgba, 0.5, 0.5, InputDecodePolicy::AssumeSRGB),
            [2.0, 0.25, 0.5]
        );
        let gray = image::DynamicImage::ImageLuma16(image::ImageBuffer::from_pixel(
            2,
            2,
            image::Luma([12345u16]),
        ));
        let expected = 12345.0f32 / 65535.0;
        assert_eq!(
            super::sample_linear_rgb(&gray, 0.5, 0.5, InputDecodePolicy::AssumeLinear),
            [expected as f64; 3]
        );
    }
    use super::*;

    fn cam_identity(focal: f64) -> CameraPose {
        CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    /// The 16-bit arms must agree with the shared `SampleImage` sampler
    /// (decode-before-interpolate, same policy). Regression for the ADR-0012
    /// perf fix: 16-bit TIFF sources used to fall into the whole-image
    /// `to_rgba8` fallback PER SAMPLE (the dominant slovenia-set render cost)
    /// — and the fallback additionally quantizes through 8 bits, which these
    /// dedicated arms avoid.
    #[test]
    fn rgb16_sampling_matches_shared_sampler() {
        let mut rgb16: image::ImageBuffer<image::Rgb<u16>, Vec<u16>> =
            image::ImageBuffer::new(17, 9);
        for y in 0..9u32 {
            for x in 0..17u32 {
                let v = ((x * 13 + y * 7) % 251) as u16 * 257;
                rgb16.put_pixel(x, y, image::Rgb([v, v.wrapping_add(3 * 257), 65535 - v]));
            }
        }
        let as_rgb16 = image::DynamicImage::ImageRgb16(rgb16.clone());
        let via_shared = crate::sample::SampleImage::from_dynamic(&as_rgb16);
        for i in 0..200u32 {
            let x = (i % 17) as f64 * 0.9;
            let y = (i % 9) as f64 * 0.8;
            for decode in [
                crate::color::InputDecodePolicy::AssumeSRGB,
                crate::color::InputDecodePolicy::AssumeLinear,
            ] {
                let got = sample_linear_rgb(&as_rgb16, x, y, decode);
                let want = via_shared.sample_bilinear_linear_rgb(x, y, decode);
                for c in 0..3 {
                    assert!(
                        (got[c] - want[c] as f64).abs() < 1e-6,
                        "mismatch at ({x},{y}) decode {decode:?} channel {c}: {} vs {}",
                        got[c],
                        want[c]
                    );
                }
            }
        }
    }

    /// The ImageRgb8 arm must produce exactly what the to_rgba8 fallback
    /// produced for Rgb8 inputs (the fallback appends alpha only), so real-JPEG
    /// renders stay pixel-identical while skipping a full-image conversion per
    /// sample.
    #[test]
    fn rgb8_sampling_matches_rgba8_bit_for_bit() {
        let mut rgb = image::RgbImage::new(17, 9);
        for y in 0..9u32 {
            for x in 0..17u32 {
                let v = ((x * 13 + y * 7) % 251) as u8;
                rgb.put_pixel(x, y, image::Rgb([v, v.wrapping_add(3), 250 - v]));
            }
        }
        let mut rgba = image::RgbaImage::new(17, 9);
        for y in 0..9u32 {
            for x in 0..17u32 {
                let p = rgb.get_pixel(x, y).0;
                rgba.put_pixel(x, y, image::Rgba([p[0], p[1], p[2], 255]));
            }
        }
        let as_rgb8 = image::DynamicImage::ImageRgb8(rgb);
        let as_rgba8 = image::DynamicImage::ImageRgba8(rgba);
        for decode in [
            crate::color::InputDecodePolicy::AssumeSRGB,
            crate::color::InputDecodePolicy::AssumeLinear,
        ] {
            for i in 0..200u32 {
                let x = (i % 17) as f64 * 0.9;
                let y = (i % 9) as f64 * 0.8;
                assert_eq!(
                    sample_linear_rgb(&as_rgb8, x, y, decode),
                    sample_linear_rgb(&as_rgba8, x, y, decode),
                    "mismatch at sample {i} decode {decode:?}"
                );
            }
        }
    }
    #[test]
    fn recovers_known_gain_on_two_images() {
        let w = 64u32;
        let h = 32u32;
        let mut a = image::RgbaImage::new(w, h);
        let mut b = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32) / (w as f32 - 1.0);
                let lin = 0.1 + 0.3 * t;
                let lin2 = lin * 0.5;
                let v = crate::photometric::linear_to_srgb_u8(lin);
                let v2 = crate::photometric::linear_to_srgb_u8(lin2);
                a.put_pixel(x, y, image::Rgba([v, v, v, 255]));
                b.put_pixel(x, y, image::Rgba([v2, v2, v2, 255]));
            }
        }
        let images = vec![
            image::DynamicImage::ImageRgba8(a),
            image::DynamicImage::ImageRgba8(b),
        ];
        let cameras = vec![cam_identity(50.0), cam_identity(50.0)];

        let params = ExposureCompParams {
            strength: ExposureCompStrength::Strong,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: 0.999,
        };

        let ctx = ExposureContext {
            excluded_images: None,
            images: &images,
            cameras: &cameras,
            masks: &BTreeMap::new(),
            projection: Projection::Spherical,
            params: &params,
            image_group_ids: None,
            sample_grid: 16,
            samples_per_edge: 500,
            overlap_threshold: 0.01,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            viewpoint_plane_axis: "z".to_string(),

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        let res = CpuExposureCompensator.compute_gains(&ctx).unwrap();
        assert_eq!(res.gains.len(), 2);
        // Image 1 is darker -> gain should be about 2.0.
        assert!((res.gains[1].gain_rgb[0] - 2.0).abs() < 0.15);
    }

    /// Glittering texture seen sharp in one frame and slightly soft in the
    /// other: the levels differ by exactly 0.7, and the solve must find that.
    /// Comparing single pixels sees the dark gaps between the glints in the sharp frame but
    /// their average in the soft one, and misses the ratio by a wide margin.
    #[test]
    fn a_difference_in_sharpness_is_not_mistaken_for_exposure() {
        let (w, h) = (640u32, 480u32);
        let level = |x: i64, y: i64| -> f32 {
            let (x, y) = (x.rem_euclid(w.into()), y.rem_euclid(h.into()));
            let mut v = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
            v = (v ^ (v >> 15)).wrapping_mul(0x2C1B_3C6D);
            v = (v ^ (v >> 12)).wrapping_mul(0x297A_2D39);
            0.05 + 0.6 * ((v >> 16) as f32 / 65536.0).powi(4)
        };
        let gray = |f: &dyn Fn(i64, i64) -> f32| {
            image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(w, h, |x, y| {
                image::Rgb([f(x.into(), y.into()); 3])
            }))
        };
        let soft = |x: i64, y: i64| {
            let sum: f32 = (-1..=1)
                .flat_map(|j| (-1..=1).map(move |i| (i, j)))
                .map(|(i, j)| level(x + i, y + j))
                .sum();
            0.7 * sum / 9.0
        };
        let images = vec![gray(&level), gray(&soft)];
        let cameras = vec![cam_identity(500.0), cam_identity(500.0)];
        let params = ExposureCompParams {
            strength: ExposureCompStrength::Strong,
            ..Default::default()
        };
        let masks = BTreeMap::new();
        let ctx = exposure_ctx(&images, &cameras, &params, &masks);
        let gains = CpuExposureCompensator.compute_gains(&ctx).unwrap().gains;
        let measured = gains[0].gain_rgb[0] / gains[1].gain_rgb[0];
        assert!((measured / 0.7).ln().abs() < 0.12, "ratio {measured}");
    }

    /// Constant-linear-RGB fixture (float passthrough keeps values exact;
    /// u8 would quantize the small levels). Identity cameras give every
    /// pair full overlap, so the solve is exact on consistent data.
    fn gray_float_fixture(levels: &[f32]) -> (Vec<image::DynamicImage>, Vec<CameraPose>) {
        let (w, h) = (64u32, 32u32);
        let images = levels
            .iter()
            .map(|&v| {
                image::DynamicImage::ImageRgba32F(image::Rgba32FImage::from_pixel(
                    w,
                    h,
                    image::Rgba([v, v, v, 1.0]),
                ))
            })
            .collect();
        let cameras = (0..levels.len())
            .map(|_| CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 50.0,
                lens: None,
                ca: None,
                translation: None,
            })
            .collect();
        (images, cameras)
    }

    #[test]
    fn developed_capture_reanchors_before_clamping_when_first_frame_is_dark() {
        let levels = [0.20, 0.40, 0.36, 0.45];
        let (images, cameras) = gray_float_fixture(&levels);
        let masks = BTreeMap::new();
        let params = ExposureCompParams {
            strength: ExposureCompStrength::On,
            ..Default::default()
        };
        let solve = |params: &ExposureCompParams| {
            let ctx = exposure_ctx(&images, &cameras, params, &masks);
            (
                CpuExposureCompensator.compute_gains(&ctx).unwrap(),
                CpuExposureCompensator
                    .compute_gains_for_developed_capture(&ctx)
                    .unwrap(),
            )
        };
        let (previous, automatic) = solve(&params);
        assert_eq!(previous.gains[0].gain_rgb[0], 1.0);
        assert_eq!(previous.gains[3].gain_rgb[0], 0.5);
        let reference = (levels[1] * levels[2]).sqrt();
        for (gain, level) in automatic.gains.iter().zip(levels) {
            assert!((gain.gain_rgb[0] * level - reference).abs() < 1e-5);
        }
        let pinned = ExposureCompParams {
            reference_image_idx: Some(0),
            ..params.clone()
        };
        let (old, new) = solve(&pinned);
        assert_eq!(old.gains, new.gains);
        assert_eq!(old.edges_used, new.edges_used);
        assert_eq!(old.warnings, new.warnings);
    }

    #[test]
    fn developed_capture_anchors_on_the_median_in_both_directions() {
        // The first frame is the brightest: the old one-sided rule kept it
        // as the reference and lifted every other frame.
        let levels = [0.50, 0.30, 0.34, 0.32, 0.28];
        let (images, cameras) = gray_float_fixture(&levels);
        let masks = BTreeMap::new();
        let params = ExposureCompParams {
            strength: ExposureCompStrength::On,
            ..Default::default()
        };
        let ctx = exposure_ctx(&images, &cameras, &params, &masks);
        let developed = CpuExposureCompensator
            .compute_gains_for_developed_capture(&ctx)
            .unwrap();
        let mut sorted = levels;
        sorted.sort_by(f32::total_cmp);
        let median = sorted[2];
        for (gain, level) in developed.gains.iter().zip(levels) {
            assert!((gain.gain_rgb[0] * level - median).abs() < 1e-5);
        }
        // Two frames meet in the middle.
        let pair = [0.25, 0.4];
        let (images, cameras) = gray_float_fixture(&pair);
        let ctx = exposure_ctx(&images, &cameras, &params, &masks);
        let developed = CpuExposureCompensator
            .compute_gains_for_developed_capture(&ctx)
            .unwrap();
        let middle = (pair[0] * pair[1]).sqrt();
        for (gain, level) in developed.gains.iter().zip(pair) {
            assert!((gain.gain_rgb[0] * level - middle).abs() < 1e-5);
        }
    }

    #[test]
    fn sparsely_usable_overlap_cannot_outvote_well_supported_edges() {
        // Images 0 and 2 overlap in only a narrow unclipped strip, where a
        // moving object produces a 4:1 mismatch. Both overlap image 1 over
        // much larger clean regions and should stay close to its gain.
        let mut images = Vec::new();
        for i in 0..3 {
            let mut image = image::Rgba32FImage::new(128, 64);
            for (x, _, pixel) in image.enumerate_pixels_mut() {
                let value = match (i, x) {
                    (0, 0..=61) | (2, 66..=127) | (1, _) => 0.2,
                    (0, 62..=65) => 0.4,
                    (2, 62..=65) => 0.1,
                    _ => 1.0,
                };
                *pixel = image::Rgba([value, value, value, 1.0]);
            }
            images.push(image::DynamicImage::ImageRgba32F(image));
        }
        let cameras = vec![cam_identity(50.0); 3];
        let params = ExposureCompParams {
            strength: ExposureCompStrength::Strong,
            ..ExposureCompParams::default()
        };
        let masks = BTreeMap::new();
        let result = CpuExposureCompensator
            .compute_gains(&exposure_ctx(&images, &cameras, &params, &masks))
            .unwrap();
        assert_eq!(result.edges_used.len(), 3);
        for gain in result.gains {
            assert!(
                (gain.gain_rgb[0] - 1.0).abs() < 0.2,
                "weak overlap shifted a gain to {}",
                gain.gain_rgb[0]
            );
        }
    }

    fn exposure_ctx<'a>(
        images: &'a [image::DynamicImage],
        cameras: &'a [CameraPose],
        params: &'a ExposureCompParams,
        masks: &'a BTreeMap<u32, crate::render::MaskImage>,
    ) -> ExposureContext<'a> {
        ExposureContext {
            excluded_images: None,
            images,
            cameras,
            masks,
            projection: Projection::Spherical,
            params,
            image_group_ids: None,
            sample_grid: 16,
            samples_per_edge: 500,
            overlap_threshold: 0.01,
            input_decode: crate::color::InputDecodePolicy::AssumeLinear,
            viewpoint_plane_axis: "z".to_string(),

            sensor_clip_levels: None,

            sensor_clipping: None,
        }
    }

    /// Regression: "gains clamped before reference
    /// normalization": a reference far from the component gauge must not
    /// distort the relative gains. With reference = image 1, the true
    /// reference-frame gains are [0.25, 1, 4] (image 0 is 4x brighter than
    /// the reference, image 2 4x darker). The old order clamped image 2's
    /// gain against the node-0 gauge (16 -> 4) and then divided by the
    /// reference gain, collapsing the relative structure to [0.25, 1, 1].
    #[test]
    fn reference_gauge_normalizes_in_log_space_before_clamping() {
        let levels = [0.2f32, 0.05, 0.0125]; // 1.0, 0.25, 0.0625 relative
        let (images, cameras) = gray_float_fixture(&levels);
        let params = ExposureCompParams {
            strength: ExposureCompStrength::Strong,
            mode: ExposureMode::Scalar,
            reference_image_idx: Some(1),
            per_image_gains: BTreeMap::new(),
            saturation_threshold: 0.999,
        };
        let masks = BTreeMap::new();
        let ctx = exposure_ctx(&images, &cameras, &params, &masks);
        let res = CpuExposureCompensator.compute_gains(&ctx).unwrap();
        let want = [0.25f32, 1.0, 4.0];
        for (i, g) in res.gains.iter().enumerate() {
            for (c, &gain) in g.gain_rgb.iter().enumerate() {
                assert!(
                    (gain - want[i]).abs() < 1e-3,
                    "image {i} ch {c}: {} vs {}",
                    gain,
                    want[i]
                );
            }
        }
    }

    /// A per-image override is a final absolute gain applied
    /// AFTER gauge normalization — an override on the reference image must
    /// not be undone by the normalization (the old order inserted it before
    /// normalization, dividing it away and instead rescaling every other
    /// image).
    #[test]
    fn override_on_reference_is_not_undone() {
        let levels = [0.2f32, 0.1]; // image 1 is half as bright -> gain 2
        let (images, cameras) = gray_float_fixture(&levels);
        let mut per_image_gains = BTreeMap::new();
        per_image_gains.insert(
            0u32,
            ImageGain {
                gain_rgb: [2.0, 2.0, 2.0],
                enabled: true,
                group_id: None,
            },
        );
        let params = ExposureCompParams {
            strength: ExposureCompStrength::On,
            mode: ExposureMode::Scalar,
            reference_image_idx: Some(0),
            per_image_gains,
            saturation_threshold: 0.999,
        };
        let masks = BTreeMap::new();
        let ctx = exposure_ctx(&images, &cameras, &params, &masks);
        let res = CpuExposureCompensator.compute_gains(&ctx).unwrap();
        for c in 0..3 {
            assert!(
                (res.gains[0].gain_rgb[c] - 2.0).abs() < 1e-6,
                "override on the reference must survive: {}",
                res.gains[0].gain_rgb[c]
            );
            // Image 1 keeps its solved, reference-normalized correction
            // (2.0 relative to the node-0 gauge, unchanged by the
            // reference on image 0) — NOT halved by the override.
            assert!(
                (res.gains[1].gain_rgb[c] - 2.0).abs() < 1e-3,
                "other image must keep its solved correction: {}",
                res.gains[1].gain_rgb[c]
            );
        }
    }

    /// Default-path pin: with no reference, the anchor is the first
    /// non-excluded image, which is the component gauge node, so the
    /// normalization is a no-op and gains stay the raw solve values (the
    /// gauge/clamp reorder must be byte-identical here).
    #[test]
    fn no_reference_anchor0_gauge_is_a_noop() {
        let levels = [0.2f32, 0.1, 0.4]; // gains [1, 2, 0.5], On clamp
        let (images, cameras) = gray_float_fixture(&levels);
        let params = ExposureCompParams {
            strength: ExposureCompStrength::On,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: 0.999,
        };
        let masks = BTreeMap::new();
        let ctx = exposure_ctx(&images, &cameras, &params, &masks);
        let res = CpuExposureCompensator.compute_gains(&ctx).unwrap();
        let want = [1.0f32, 2.0, 0.5];
        for (i, g) in res.gains.iter().enumerate() {
            for (c, &gain) in g.gain_rgb.iter().enumerate() {
                assert!(
                    (gain - want[i]).abs() < 1e-3,
                    "image {i} ch {c}: {} vs {}",
                    gain,
                    want[i]
                );
            }
        }
    }

    #[test]
    fn excluded_images_do_not_influence_included_gains() {
        // 08b per-image exclusion: a third image with a spatially varying,
        // pairwise-inconsistent brightness mismatch must be removable from
        // the solve — the included images' gains must come out as if the
        // excluded image did not exist, and the excluded image must keep an
        // identity gain.
        let w = 64u32;
        let h = 32u32;
        let mut a = image::RgbaImage::new(w, h);
        let mut b = image::RgbaImage::new(w, h);
        let mut c = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32) / (w as f32 - 1.0);
                let lin = 0.1 + 0.3 * t;
                // Image 2's mismatch vs image 0 depends on the column (4x on
                // the left, 1x on the right), so its pairwise log-gains are
                // mutually inconsistent with the (0,1) edge — a joint solve
                // over all three cannot satisfy every edge and must instead
                // compromise across all images.
                let lin2 = lin * if t < 0.5 { 4.0 } else { 1.0 };
                let v = crate::photometric::linear_to_srgb_u8(lin);
                a.put_pixel(x, y, image::Rgba([v, v, v, 255]));
                b.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        crate::photometric::linear_to_srgb_u8(lin * 0.5),
                        crate::photometric::linear_to_srgb_u8(lin * 0.5),
                        crate::photometric::linear_to_srgb_u8(lin * 0.5),
                        255,
                    ]),
                );
                c.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        crate::photometric::linear_to_srgb_u8(lin2),
                        crate::photometric::linear_to_srgb_u8(lin2),
                        crate::photometric::linear_to_srgb_u8(lin2),
                        255,
                    ]),
                );
            }
        }
        let images = vec![
            image::DynamicImage::ImageRgba8(a),
            image::DynamicImage::ImageRgba8(b),
            image::DynamicImage::ImageRgba8(c),
        ];
        let cameras = vec![cam_identity(50.0), cam_identity(50.0), cam_identity(50.0)];
        let params = ExposureCompParams {
            strength: ExposureCompStrength::Strong,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: 0.999,
        };

        let empty: Vec<u32> = Vec::new();
        let excluded_ids = vec![2u32];
        let (with_excluded, all_included) = {
            let ctx_excluded = ExposureContext {
                excluded_images: Some(&excluded_ids),
                images: &images,
                cameras: &cameras,
                masks: &BTreeMap::new(),
                projection: Projection::Spherical,
                params: &params,
                image_group_ids: None,
                sample_grid: 16,
                samples_per_edge: 500,
                overlap_threshold: 0.01,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                viewpoint_plane_axis: "z".to_string(),

                sensor_clip_levels: None,

                sensor_clipping: None,
            };
            let ctx_all = ExposureContext {
                excluded_images: Some(&empty),
                images: &images,
                cameras: &cameras,
                masks: &BTreeMap::new(),
                projection: Projection::Spherical,
                params: &params,
                image_group_ids: None,
                sample_grid: 16,
                samples_per_edge: 500,
                overlap_threshold: 0.01,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                viewpoint_plane_axis: "z".to_string(),

                sensor_clip_levels: None,

                sensor_clipping: None,
            };
            (
                CpuExposureCompensator.compute_gains(&ctx_excluded).unwrap(),
                CpuExposureCompensator.compute_gains(&ctx_all).unwrap(),
            )
        };

        // Excluded image: identity gain, exactly (never normalized).
        assert_eq!(with_excluded.gains[2].gain_rgb, [1.0, 1.0, 1.0]);
        // Image 0 is the anchor (non-excluded): identity after normalization.
        assert!((with_excluded.gains[0].gain_rgb[0] - 1.0).abs() < 1e-4);
        // Image 1's solved gain is the clean 2x of the two-image case.
        assert!((with_excluded.gains[1].gain_rgb[0] - 2.0).abs() < 0.15);

        // Exclusion must reproduce the clean two-image solve exactly: the
        // excluded image contributes no edges, and the deterministic grid
        // sampler gives the (0,1) edge the same samples it would have on its
        // own.
        let two_image = {
            let ctx_two = ExposureContext {
                excluded_images: Some(&empty),
                images: &images[..2],
                cameras: &cameras[..2],
                masks: &BTreeMap::new(),
                projection: Projection::Spherical,
                params: &params,
                image_group_ids: None,
                sample_grid: 16,
                samples_per_edge: 500,
                overlap_threshold: 0.01,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                viewpoint_plane_axis: "z".to_string(),

                sensor_clip_levels: None,

                sensor_clipping: None,
            };
            CpuExposureCompensator.compute_gains(&ctx_two).unwrap()
        };
        assert_eq!(with_excluded.gains[..2], two_image.gains[..]);

        // Without the exclusion, the column-inconsistent third image
        // perturbs the solve (the edge medians over the shared sample set
        // are no longer consistent with a single per-image gain).
        let dev_included = (all_included.gains[1].gain_rgb[0] - 2.0).abs();
        assert!(
            dev_included > 1e-3,
            "expected the joint solve to be perturbed by image 2 (dev={dev_included})"
        );
        // ...and the included image keeps a real (non-identity) gain.
        assert!((all_included.gains[2].gain_rgb[0] - 1.0).abs() > 1e-3);
    }

    #[test]
    fn disconnected_graph_anchors_each_component_and_warns() {
        let w = 32u32;
        let h = 16u32;
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([100, 100, 100, 255]),
        ));
        let images = vec![img.clone(), img.clone(), img.clone(), img];
        let cameras = vec![
            cam_identity(50.0),
            cam_identity(50.0),
            cam_identity(50.0),
            cam_identity(50.0),
        ];

        // Force no overlaps by thresholding above 1.0.
        let params = ExposureCompParams {
            strength: ExposureCompStrength::On,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: 0.999,
        };

        let ctx = ExposureContext {
            excluded_images: None,
            images: &images,
            cameras: &cameras,
            masks: &BTreeMap::new(),
            projection: Projection::Spherical,
            params: &params,
            image_group_ids: None,
            sample_grid: 8,
            samples_per_edge: 50,
            overlap_threshold: 2.0,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            viewpoint_plane_axis: "z".to_string(),

            sensor_clip_levels: None,

            sensor_clipping: None,
        };

        let res = CpuExposureCompensator.compute_gains(&ctx).unwrap();
        assert!(!res.warnings.is_empty());
        assert_eq!(res.gains.len(), 4);
        for g in res.gains {
            assert!(g.gain_rgb[0].is_finite());
        }
    }

    #[test]
    fn exposure_comp_honors_groups() {
        let w = 32u32;
        let h = 16u32;
        // Two images with different content but we group them.
        let img0 = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([100, 100, 100, 255]),
        ));
        let img1 = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([200, 200, 200, 255]),
        ));
        let images = vec![img0, img1];
        let cameras = vec![cam_identity(50.0), cam_identity(50.0)];

        let params = ExposureCompParams {
            strength: ExposureCompStrength::On,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: 0.999,
        };

        let mut groups = BTreeMap::new();
        groups.insert(0, "group1".to_string());
        groups.insert(1, "group1".to_string());

        let ctx = ExposureContext {
            excluded_images: None,
            images: &images,
            cameras: &cameras,
            masks: &BTreeMap::new(),
            projection: Projection::Spherical,
            params: &params,
            image_group_ids: Some(&groups),
            sample_grid: 8,
            samples_per_edge: 50,
            overlap_threshold: 0.01,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            viewpoint_plane_axis: "z".to_string(),

            sensor_clip_levels: None,

            sensor_clipping: None,
        };

        let res = CpuExposureCompensator.compute_gains(&ctx).unwrap();
        assert_eq!(res.gains.len(), 2);
        // Both images should have the SAME gain because they are in the same group.
        assert_eq!(res.gains[0].gain_rgb, res.gains[1].gain_rgb);
        assert_eq!(res.gains[0].group_id, Some("group1".to_string()));
    }

    /// Saturation-threshold knob: the default 0.999 is
    /// byte-for-byte the historical hard-coded value (behavior-neutral), a
    /// lower threshold actually excludes clipped overlap samples, and a
    /// threshold of 0 excludes everything.
    #[test]
    fn saturation_threshold_default_neutral_and_knob_effective() {
        let w = 64u32;
        let h = 32u32;
        // Bright gradient scene (linear 0.6..0.95, straddling the strict
        // 0.55 threshold but under the default 0.999), with the right
        // quarter of BOTH images pure white (clipped at any threshold) —
        // the knob decides which samples survive.
        let mk = |darken: f32| {
            let mut img = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let t = (x as f32) / (w as f32 - 1.0);
                    if t >= 0.75 {
                        img.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
                    } else {
                        let lin = (0.6 + 0.35 * t) * darken;
                        let v = crate::photometric::linear_to_srgb_u8(lin);
                        img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
                    }
                }
            }
            image::DynamicImage::ImageRgba8(img)
        };
        let images = vec![mk(1.0), mk(0.5)];
        let cameras = vec![cam_identity(50.0), cam_identity(50.0)];
        let no_masks: BTreeMap<u32, crate::render::MaskImage> = BTreeMap::new();
        let mk_params = |sat: f64| ExposureCompParams {
            strength: ExposureCompStrength::Strong,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: sat,
        };
        let compute = |params: &ExposureCompParams| {
            CpuExposureCompensator
                .compute_gains(&ExposureContext {
                    excluded_images: None,
                    images: &images,
                    cameras: &cameras,
                    masks: &no_masks,
                    projection: Projection::Spherical,
                    params,
                    image_group_ids: None,
                    sample_grid: 16,
                    samples_per_edge: 500,
                    overlap_threshold: 0.01,
                    input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                    viewpoint_plane_axis: "z".to_string(),

                    sensor_clip_levels: None,

                    sensor_clipping: None,
                })
                .unwrap()
        };
        let default = compute(&mk_params(0.999));
        let explicit_default = compute(&mk_params(0.999));
        assert_eq!(default.gains, explicit_default.gains);

        // Lower threshold: samples whose linear channels reach 0.55 (nearly
        // the whole bright gradient) are excluded too, so the solved gains
        // must differ from the default run.
        let strict = compute(&mk_params(0.55));
        assert_ne!(default.gains, strict.gains);

        // Zero threshold: every sample carries a channel >= 0, so all are
        // excluded and no edges survive.
        let zero = compute(&mk_params(0.0));
        assert!(
            zero.warnings
                .iter()
                .any(|wn| wn.contains("usable overlap samples")),
            "expected a warning when everything is excluded: {:?}",
            zero.warnings
        );
        for g in &zero.gains {
            assert_eq!(g.gain_rgb, [1.0, 1.0, 1.0]);
        }

        // Sensor clip levels: `Some([1,1,1])` on an sRGB-range pair is
        // behavior-identical to `None` (the decode range already clips at
        // 1.0), and RAW-like clip levels ([2,1,1.5]) must NOT change a
        // pair that stays inside [0,1] — the exclusion only relaxes for
        // channels whose clip level genuinely exceeds 1.0.
        let levels_unit = vec![Some([1.0, 1.0, 1.0]), Some([1.0, 1.0, 1.0])];
        let compute_with_levels =
            |params: &ExposureCompParams, levels: Option<&[Option<[f64; 3]>]>| {
                CpuExposureCompensator
                    .compute_gains(&ExposureContext {
                        excluded_images: None,
                        images: &images,
                        cameras: &cameras,
                        masks: &no_masks,
                        projection: Projection::Spherical,
                        params,
                        image_group_ids: None,
                        sample_grid: 16,
                        samples_per_edge: 500,
                        overlap_threshold: 0.01,
                        input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                        viewpoint_plane_axis: "z".to_string(),
                        sensor_clip_levels: levels,
                        sensor_clipping: None,
                    })
                    .unwrap()
            };
        let with_unit_levels = compute_with_levels(&mk_params(0.999), Some(levels_unit.as_slice()));
        assert_eq!(
            default.gains, with_unit_levels.gains,
            "unit clip levels must be behavior-identical to none"
        );
        let raw_levels = vec![Some([2.0, 1.0, 1.5]), Some([2.0, 1.0, 1.5])];
        let with_raw_levels = compute_with_levels(&mk_params(0.999), Some(raw_levels.as_slice()));
        assert_eq!(
            default.gains, with_raw_levels.gains,
            "clip levels above the data range must not change the solve"
        );
    }

    /// The grid sampler must be bit-deterministic across runs (corrections
    /// item 7): identical gains and identical edge sets, where the legacy
    /// uniform-random rectangle sampler only ever guaranteed this by RNG
    /// seeding.
    #[test]
    fn grid_sampling_is_deterministic_across_runs() {
        let w = 96u32;
        let h = 48u32;
        let mk = |darken: f32| {
            let mut img = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let t = (x as f32) / (w as f32 - 1.0);
                    let lin = (0.1 + 0.3 * t) * darken;
                    let v = crate::photometric::linear_to_srgb_u8(lin);
                    img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
                }
            }
            image::DynamicImage::ImageRgba8(img)
        };
        let images = vec![mk(1.0), mk(0.5)];
        let cameras = vec![cam_identity(50.0), cam_identity(50.0)];
        let no_masks: BTreeMap<u32, crate::render::MaskImage> = BTreeMap::new();
        let params = ExposureCompParams {
            strength: ExposureCompStrength::Strong,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: 0.999,
        };
        let compute = || {
            CpuExposureCompensator
                .compute_gains(&ExposureContext {
                    excluded_images: None,
                    images: &images,
                    cameras: &cameras,
                    masks: &no_masks,
                    projection: Projection::Spherical,
                    params: &params,
                    image_group_ids: None,
                    sample_grid: 16,
                    samples_per_edge: 500,
                    overlap_threshold: 0.01,
                    input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                    viewpoint_plane_axis: "z".to_string(),

                    sensor_clip_levels: None,

                    sensor_clipping: None,
                })
                .unwrap()
        };
        let a = compute();
        let b = compute();
        assert_eq!(a.gains, b.gains);
        assert_eq!(a.edges_used, b.edges_used);
        // And the solve still recovers the known 2x gain.
        assert!((a.gains[1].gain_rgb[0] - 2.0).abs() < 0.15);
    }
}
