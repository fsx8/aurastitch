//! Feature detection + descriptor strategy.
//!
//! Provides keypoint detection at multiple scales. Real photographs are
//! detected by the pure-Rust ORB (`super::features_orb::detect_orb_real`);
//! the ORB/AKAZE/SIFT grid detectors are deterministic synthetic fixtures
//! for unit tests (AGENTS.md: do not simplify the mocks away).

use super::watch::Watch;
use crate::alignment::quality::{compute_image_quality_metrics, ImageQualityMetrics};
use image::{DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};

/// Feature detection configuration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FeatureConfig {
    /// Feature detector type.
    pub detector: FeatureDetector,
    /// Maximum image dimension for detection (downscale if larger).
    pub max_dimension: u32,
    /// Number of pyramid levels for multi-scale detection.
    pub pyramid_levels: u32,
    /// Scale factor between pyramid levels.
    pub scale_factor: f32,
    /// Target number of keypoints per image (0 = unlimited).
    pub target_keypoints: u32,
    /// Minimum feature response threshold (higher = fewer keypoints).
    ///
    /// This primarily gates keypoint density in very dark / low-contrast inputs.
    pub min_response: f32,
    /// Random seed for deterministic operations.
    pub seed: u64,
    /// Threads for the detector's per-level stages (0 = auto/all cores,
    /// 1 = sequential, n > 1 = n threads via the rayon pool).
    ///
    /// Output is bit-identical for any value: parallel stages collect in
    /// input order and every element is computed independently.
    pub threads: usize,
}

impl Default for FeatureConfig {
    fn default() -> Self {
        Self {
            detector: FeatureDetector::Akaze,
            max_dimension: 2048,
            pyramid_levels: 3,
            scale_factor: 1.5,
            target_keypoints: 2000,
            min_response: 5.0,
            seed: 42,
            threads: 0, // auto: deterministic parallel detection
        }
    }
}

impl FeatureConfig {
    /// Fast preset for quick alignment.
    pub fn fast() -> Self {
        Self {
            detector: FeatureDetector::Orb,
            max_dimension: 1024,
            pyramid_levels: 2,
            scale_factor: 2.0,
            target_keypoints: 1000,
            min_response: 5.0,
            seed: 42,
            threads: 0,
        }
    }

    /// Accurate preset for high-quality alignment.
    pub fn accurate() -> Self {
        Self {
            detector: FeatureDetector::Akaze,
            max_dimension: 4096,
            pyramid_levels: 4,
            scale_factor: 1.2,
            target_keypoints: 4000,
            min_response: 5.0,
            seed: 42,
            threads: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ExclusionRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl ExclusionRect {
    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        let x0 = self.x as f32;
        let y0 = self.y as f32;
        let x1 = x0 + (self.w as f32);
        let y1 = y0 + (self.h as f32);
        x >= x0 && x < x1 && y >= y0 && y < y1
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ControlPointExclusionInput<'a> {
    pub mask_red: Option<&'a crate::render::MaskImage>,
    pub mask_red_threshold: u8,
    pub rects: &'a [ExclusionRect],
}

impl<'a> ControlPointExclusionInput<'a> {
    pub(crate) fn is_excluded(&self, x_img: f32, y_img: f32) -> bool {
        for r in self.rects {
            if r.contains(x_img, y_img) {
                return true;
            }
        }
        if let Some(mask) = self.mask_red {
            if mask.width == 0 || mask.height == 0 {
                return false;
            }
            let w = mask.width as f32;
            let h = mask.height as f32;
            let mx = x_img.clamp(0.0, (w - 1.0).max(0.0)) as f64;
            let my = y_img.clamp(0.0, (h - 1.0).max(0.0)) as f64;
            let red = mask.sample_red_weight_nearest(mx, my);
            let thr = (self.mask_red_threshold as f64) / 255.0;
            if red >= thr {
                return true;
            }
        }
        false
    }
}

/// Feature detector types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureDetector {
    /// ORB: fast, binary descriptors, good for speed.
    Orb,
    /// AKAZE: good quality, reasonable speed.
    Akaze,
    /// SIFT-like: high quality, slower (mock implementation).
    Sift,
    /// Real ORB implemented in pure Rust (FAST-9 + Harris + steered BRIEF-256).
    ///
    /// The only real detector: this is the one that aligns real photographs.
    /// The other variants are deterministic grid fixtures for unit tests.
    OrbRust,
}

impl FeatureDetector {
    /// Get a human-readable name.
    pub fn name(&self) -> &'static str {
        match self {
            FeatureDetector::Orb => "ORB",
            FeatureDetector::Akaze => "AKAZE",
            FeatureDetector::Sift => "SIFT",
            FeatureDetector::OrbRust => "ORB-Rust",
        }
    }

    /// Honest label for machine-readable reports.
    ///
    /// SIFT detection is currently implemented as the AKAZE mock plus seeded
    /// jitter (see [`FeatureDetectorSuite::detect_sift`]); reports must say so
    /// instead of claiming a real SIFT implementation.
    pub fn report_label(&self) -> &'static str {
        match self {
            FeatureDetector::Sift => "akaze-mock+sift-jitter",
            FeatureDetector::Akaze => "akaze",
            FeatureDetector::Orb => "orb",
            FeatureDetector::OrbRust => "orb-rust (pure-rust FAST-9 + steered BRIEF-256)",
        }
    }
}

/// Label used in `StitchMetrics.detector` for a configured feature-detector
/// name. Only the (not yet real) SIFT implementation is relabeled; unknown
/// strings pass through unchanged.
pub fn detector_metrics_label(configured: &str) -> String {
    if configured.trim().eq_ignore_ascii_case("sift") {
        "akaze-mock+sift-jitter".to_string()
    } else {
        configured.to_string()
    }
}

/// A detected keypoint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keypoint {
    /// Unique keypoint ID within the image.
    pub id: u32,
    /// X coordinate (pixels).
    pub x: f32,
    /// Y coordinate (pixels).
    pub y: f32,
    /// Scale (pyramid level factor applied).
    pub scale: f32,
    /// Orientation in radians (if available).
    pub orientation: Option<f32>,
    /// Pyramid level this keypoint was detected at.
    pub pyramid_level: u32,
    /// Response/strength of the keypoint.
    pub response: f32,
}

/// Keypoint with its descriptor.
#[derive(Debug, Clone)]
pub struct KeypointDescriptor {
    pub keypoint: Keypoint,
    /// Binary or float descriptor vector.
    pub descriptor: Descriptor,
}

/// Descriptor types.
#[derive(Debug, Clone, PartialEq)]
pub enum Descriptor {
    /// Binary descriptor (ORB-style): bytes.
    Binary(Vec<u8>),
    /// Float descriptor (SIFT/AKAZE-style): normalized floats.
    Float(Vec<f32>),
}

impl Descriptor {
    /// Compute Hamming distance between two binary descriptors.
    pub fn hamming_distance(&self, other: &Descriptor) -> u32 {
        match (self, other) {
            (Descriptor::Binary(a), Descriptor::Binary(b)) => {
                let len = a.len().min(b.len());
                let (a, a_tail) = a[..len].as_chunks::<8>();
                let (b, b_tail) = b[..len].as_chunks::<8>();
                let words: u32 = a
                    .iter()
                    .zip(b)
                    .map(|(x, y)| (u64::from_ne_bytes(*x) ^ u64::from_ne_bytes(*y)).count_ones())
                    .sum();
                let tail: u32 = a_tail
                    .iter()
                    .zip(b_tail)
                    .map(|(x, y)| (x ^ y).count_ones())
                    .sum();
                words + tail
            }
            _ => u32::MAX,
        }
    }

    /// Compute Euclidean distance between two float descriptors.
    pub fn euclidean_distance(&self, other: &Descriptor) -> f32 {
        match (self, other) {
            (Descriptor::Float(a), Descriptor::Float(b)) => a
                .iter()
                .zip(b.iter())
                .map(|(x, y)| (x - y).powi(2))
                .sum::<f32>()
                .sqrt(),
            _ => f32::MAX,
        }
    }
}

/// Detection result for a single image.
#[derive(Debug, Clone)]
pub struct DetectionResult {
    /// Image index.
    pub image_idx: u32,
    /// Original image dimensions.
    pub dimensions: (u32, u32),
    /// Detected keypoints with descriptors.
    pub keypoints: Vec<KeypointDescriptor>,
    /// Deterministic image quality indicators.
    pub quality: ImageQualityMetrics,
    /// Pyramid scale factors used.
    pub pyramid_scales: Vec<f32>,
    /// Detection time in milliseconds.
    pub detection_ms: f64,
}

impl DetectionResult {
    /// Get keypoint count.
    pub fn count(&self) -> usize {
        self.keypoints.len()
    }

    /// Get keypoint density (keypoints per megapixel).
    pub fn density_per_megapixel(&self) -> f64 {
        let mp = (self.dimensions.0 as f64 * self.dimensions.1 as f64) / 1_000_000.0;
        if mp > 0.0 {
            self.count() as f64 / mp
        } else {
            0.0
        }
    }

    /// Create a density overlay for debugging.
    pub fn density_overlay(&self, grid_size: u32) -> Vec<Vec<u32>> {
        let (w, h) = self.dimensions;
        let grid_w = w.div_ceil(grid_size);
        let grid_h = h.div_ceil(grid_size);
        let mut grid = vec![vec![0u32; grid_w as usize]; grid_h as usize];

        for kp in &self.keypoints {
            let gx = (kp.keypoint.x as u32 / grid_size).min(grid_w - 1) as usize;
            let gy = (kp.keypoint.y as u32 / grid_size).min(grid_h - 1) as usize;
            grid[gy][gx] += 1;
        }

        grid
    }
}

/// Which keypoints survive when a frame has more than `target_keypoints`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeypointSelection {
    /// The strongest responses of the whole frame (the first pass).
    Strongest,
    /// The strongest responses of every grid cell in turn, so one busy
    /// region (sun glitter, foliage) cannot take the whole budget.
    SpatiallyEven,
}

/// Cells along the longer side of the [`KeypointSelection::SpatiallyEven`]
/// grid.
const EVEN_GRID_CELLS: f32 = 16.0;

/// Keypoint budget floor of a [`KeypointSelection::SpatiallyEven`] pass. An
/// even spread gives the overlap a smaller share than the strongest corners
/// would; at the default 2000 some real sets fall apart that 4000 connects.
pub(super) const EVEN_MIN_KEYPOINTS: u32 = 4000;

/// Keep `keep` items spread evenly over a `size` frame: the strongest item of
/// every grid cell, then every cell's second strongest, and so on. `key`
/// returns `(x, y, response)`. Ties break by position, so the kept set and its
/// order are deterministic.
pub(crate) fn keep_spatially_even<T>(
    items: &mut Vec<T>,
    keep: usize,
    size: (u32, u32),
    key: impl Fn(&T) -> (f32, f32, f32),
) {
    let cell_px = (size.0.max(size.1) as f32 / EVEN_GRID_CELLS).max(1.0);
    let by_strength = |a: &T, b: &T| {
        let ((ax, ay, ar), (bx, by, br)) = (key(a), key(b));
        br.total_cmp(&ar)
            .then_with(|| ax.total_cmp(&bx))
            .then_with(|| ay.total_cmp(&by))
    };
    items.sort_by(by_strength);
    let mut taken = std::collections::BTreeMap::<(u32, u32), u32>::new();
    let mut ranked: Vec<(u32, T)> = items
        .drain(..)
        .map(|item| {
            let (x, y, _) = key(&item);
            let rank = taken
                .entry(((x / cell_px) as u32, (y / cell_px) as u32))
                .or_insert(0);
            *rank += 1;
            (*rank, item)
        })
        .collect();
    // Stable: equal ranks stay in strength order.
    ranked.sort_by_key(|(rank, _)| *rank);
    items.extend(ranked.into_iter().take(keep).map(|(_, item)| item));
}

/// Multi-scale feature detector.
pub struct FeatureExtractor {
    config: FeatureConfig,
    normalize_contrast: bool,
    selection: KeypointSelection,
}

/// An image at detection size, filled by the first pass that needs it.
pub(crate) type ScaledImage = std::sync::OnceLock<DynamicImage>;

impl FeatureExtractor {
    /// Create a new feature extractor with the given configuration.
    pub fn new(config: FeatureConfig) -> Self {
        Self {
            config,
            normalize_contrast: false,
            selection: KeypointSelection::Strongest,
        }
    }

    pub(crate) fn with_selection(mut self, selection: KeypointSelection) -> Self {
        self.selection = selection;
        // 0 means unlimited: nothing to spread, nothing to raise.
        if selection == KeypointSelection::SpatiallyEven && self.config.target_keypoints > 0 {
            self.config.target_keypoints = self.config.target_keypoints.max(EVEN_MIN_KEYPOINTS);
        }
        self
    }

    pub(crate) fn for_linear_recovery(mut config: FeatureConfig) -> Self {
        super::MatchingSensitivityPreset::DarkLowTexture.apply_to_feature_config(&mut config);
        Self {
            config,
            normalize_contrast: true,
            selection: KeypointSelection::Strongest,
        }
    }

    /// Detect features in a single image.
    pub fn detect(
        &self,
        image: &DynamicImage,
        image_idx: u32,
        exclusion: Option<ControlPointExclusionInput<'_>>,
    ) -> crate::alignment::Result<DetectionResult> {
        self.detect_scaled(image, image_idx, exclusion, None, &Watch::default())
    }

    fn detect_scaled(
        &self,
        image: &DynamicImage,
        image_idx: u32,
        exclusion: Option<ControlPointExclusionInput<'_>>,
        scaled_cache: Option<&ScaledImage>,
        watch: &Watch,
    ) -> crate::alignment::Result<DetectionResult> {
        let start = std::time::Instant::now();
        let (orig_w, orig_h) = image.dimensions();

        // Downscale if needed
        let (scaled_w, scaled_h, scale_factor) = self.compute_scale(orig_w, orig_h);
        let own = ScaledImage::new();
        let scaled = if scaled_w != orig_w || scaled_h != orig_h {
            // `DynamicImage::resize` semantics (aspect-preserving target
            // dimensions), through the parallel bit-identical Lanczos3.
            scaled_cache.unwrap_or(&own).get_or_init(|| {
                super::fast_resize::resize(
                    image,
                    scaled_w,
                    scaled_h,
                    super::fast_resize::Filter::Lanczos3,
                )
            })
        } else {
            image
        };

        watch.check()?;

        // Convert to grayscale
        let gray = if self.normalize_contrast {
            recovery_luma(scaled)
        } else {
            scaled.to_luma8()
        };

        // Deterministic quality indicators on the detection image.
        let quality = compute_image_quality_metrics(&gray);

        // Multi-scale detection
        let mut all_keypoints = Vec::new();
        let mut pyramid_scales = Vec::new();

        for level in 0..self.config.pyramid_levels {
            watch.check()?;
            let level_scale = self.config.scale_factor.powi(level as i32);
            let level_w = (scaled_w as f32 / level_scale).max(32.0) as u32;
            let level_h = (scaled_h as f32 / level_scale).max(32.0) as u32;

            let level_img = if level == 0 {
                image::DynamicImage::ImageLuma8(gray.clone())
            } else {
                image::DynamicImage::ImageLuma8(super::fast_resize::resize_gray(
                    &gray,
                    level_w,
                    level_h,
                    super::fast_resize::Filter::Lanczos3,
                ))
            };

            let kps = self.detect_at_scale(
                &level_img,
                image_idx,
                level,
                level_scale,
                &scale_factor,
                exclusion,
            )?;
            all_keypoints.extend(kps);
            pyramid_scales.push(level_scale);
        }

        // Sort by response for deterministic ordering, then limit
        all_keypoints.sort_by(|a, b| {
            b.keypoint
                .response
                .partial_cmp(&a.keypoint.response)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    a.keypoint
                        .x
                        .partial_cmp(&b.keypoint.x)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| {
                    a.keypoint
                        .y
                        .partial_cmp(&b.keypoint.y)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });

        if self.config.target_keypoints > 0
            && all_keypoints.len() > self.config.target_keypoints as usize
        {
            let keep = self.config.target_keypoints as usize;
            match self.selection {
                KeypointSelection::Strongest => all_keypoints.truncate(keep),
                KeypointSelection::SpatiallyEven => {
                    keep_spatially_even(&mut all_keypoints, keep, (orig_w, orig_h), |k| {
                        (k.keypoint.x, k.keypoint.y, k.keypoint.response)
                    })
                }
            }
        }

        // Reassign deterministic IDs after sorting
        for (id, kp) in all_keypoints.iter_mut().enumerate() {
            kp.keypoint.id = id as u32;
        }

        let detection_ms = start.elapsed().as_secs_f64() * 1000.0;

        Ok(DetectionResult {
            image_idx,
            dimensions: (orig_w, orig_h),
            keypoints: all_keypoints,
            quality,
            pyramid_scales,
            detection_ms,
        })
    }

    /// Detect features in multiple images (deterministic order).
    pub fn detect_batch(
        &self,
        images: &[DynamicImage],
    ) -> crate::alignment::Result<Vec<DetectionResult>> {
        self.detect_batch_with_exclusions(images, None)
    }

    pub fn detect_batch_with_exclusions(
        &self,
        images: &[DynamicImage],
        exclusions: Option<&std::collections::BTreeMap<u32, ControlPointExclusionInput<'_>>>,
    ) -> crate::alignment::Result<Vec<DetectionResult>> {
        self.detect_batch_scaled(images, exclusions, None, &Watch::default())
    }

    /// `scaled` keeps the detection-size images for a later pass over the same
    /// `images` with the same `max_dimension`.
    pub(crate) fn detect_batch_scaled(
        &self,
        images: &[DynamicImage],
        exclusions: Option<&std::collections::BTreeMap<u32, ControlPointExclusionInput<'_>>>,
        scaled: Option<&[ScaledImage]>,
        watch: &Watch,
    ) -> crate::alignment::Result<Vec<DetectionResult>> {
        let counter = watch.start("detect", images.len());
        // Images are independent: detect them in parallel and collect in
        // input order (the output does not depend on the thread count).
        use rayon::prelude::*;
        let detect = |(idx, img): (usize, &DynamicImage)| {
            let image_idx = idx as u32;
            let excl = exclusions.and_then(|m| m.get(&image_idx).copied());
            watch.check()?;
            let detected =
                self.detect_scaled(img, image_idx, excl, scaled.map(|s| &s[idx]), watch)?;
            counter.one_done();
            Ok(detected)
        };
        if self.config.threads == 1 {
            images.iter().enumerate().map(detect).collect()
        } else {
            images.par_iter().enumerate().map(detect).collect()
        }
    }

    /// Compute scale factors based on max_dimension.
    fn compute_scale(&self, w: u32, h: u32) -> (u32, u32, f32) {
        let max_dim = w.max(h);
        if max_dim <= self.config.max_dimension {
            return (w, h, 1.0);
        }

        let scale = self.config.max_dimension as f32 / max_dim as f32;
        // Clamp to >= 1 px per axis so extreme aspect ratios cannot produce a
        // zero-sized resize destination (which would panic in `image::resize`).
        let new_w = ((w as f32 * scale) as u32).max(1).min(w);
        let new_h = ((h as f32 * scale) as u32).max(1).min(h);
        (new_w, new_h, scale)
    }

    /// Detect features at a specific pyramid level.
    fn detect_at_scale(
        &self,
        image: &DynamicImage,
        image_idx: u32,
        pyramid_level: u32,
        level_scale: f32,
        global_scale: &f32,
        exclusion: Option<ControlPointExclusionInput<'_>>,
    ) -> crate::alignment::Result<Vec<KeypointDescriptor>> {
        // The pure-Rust ORB is the only real detector; the remaining variants
        // dispatch to the deterministic grid fixtures.
        if matches!(self.config.detector, FeatureDetector::OrbRust) {
            let gray = image.to_luma8();
            return Ok(super::features_orb::detect_orb_real(
                &self.config,
                &gray,
                pyramid_level,
                level_scale,
                *global_scale,
                exclusion,
                self.selection,
            ));
        }

        match self.config.detector {
            FeatureDetector::Orb => self.detect_orb(
                image,
                image_idx,
                pyramid_level,
                level_scale,
                global_scale,
                exclusion,
            ),
            FeatureDetector::Akaze => self.detect_akaze(
                image,
                image_idx,
                pyramid_level,
                level_scale,
                global_scale,
                exclusion,
            ),
            FeatureDetector::Sift => self.detect_sift(
                image,
                image_idx,
                pyramid_level,
                level_scale,
                global_scale,
                exclusion,
            ),
            // Handled above by the pure-Rust ORB path.
            FeatureDetector::OrbRust => unreachable!("OrbRust is dispatched before this match"),
        }
    }

    /// ORB-style detection (mock implementation for determinism).
    fn detect_orb(
        &self,
        image: &DynamicImage,
        _image_idx: u32,
        pyramid_level: u32,
        level_scale: f32,
        global_scale: &f32,
        exclusion: Option<ControlPointExclusionInput<'_>>,
    ) -> crate::alignment::Result<Vec<KeypointDescriptor>> {
        let gray = image.to_luma8();
        let (w, h) = gray.dimensions();

        // Deterministic grid-based detection for mock
        // Clamp to >= 1 so `step_by` never receives 0 (panics) for degenerate configs.
        let grid_spacing = (32.0 * level_scale).max(1.0);
        let mut keypoints = Vec::new();
        let mut id_counter = 0u32;

        // Use a fixed seed for descriptor pattern so it's translation invariant
        let descriptor_seed = self.config.seed.wrapping_add(0xCAFEBABE);

        // Use a spatially varying but deterministic seed for orientation if needed,
        // but for pure grid mock, we can just use 0 or something derived from content.
        // For simplicity in this mock, we'll just use a fixed orientation or random based on position (which isn't invariant but ok for isotropic features).
        // Let's use 0.0 for orientation to be safe.

        for y in (0..h).step_by(grid_spacing as usize) {
            for x in (0..w).step_by(grid_spacing as usize) {
                // No random skipping - regular grid is better for matching

                let px = x as f32; // Exact grid alignment
                let py = y as f32;

                if px >= w as f32 || py >= h as f32 {
                    continue;
                }

                if let Some(excl) = exclusion {
                    // Convert level pixel -> original image pixel for exclusion evaluation.
                    let gs = (*global_scale).max(1e-9);
                    let ox = (px * level_scale) / gs;
                    let oy = (py * level_scale) / gs;
                    if excl.is_excluded(ox, oy) {
                        continue;
                    }
                }

                // Compute response based on local gradient
                let response = self.compute_gradient_response(&gray, px as u32, py as u32);

                // Only keep if there's some texture
                if response < self.config.min_response {
                    continue;
                }

                // Level pixel -> original image pixel: level coords are relative to the
                // downscaled detection image, so divide by the global downscale factor.
                let gs = (*global_scale).max(1e-9);
                let kp = Keypoint {
                    id: id_counter,
                    x: (px * level_scale) / gs,
                    y: (py * level_scale) / gs,
                    scale: level_scale / gs,
                    orientation: Some(0.0),
                    pyramid_level,
                    response,
                };

                // Generate binary descriptor with FIXED pattern
                let desc =
                    self.generate_orb_descriptor(&gray, px as u32, py as u32, descriptor_seed);

                keypoints.push(KeypointDescriptor {
                    keypoint: kp,
                    descriptor: Descriptor::Binary(desc),
                });
                id_counter += 1;
            }
        }

        Ok(keypoints)
    }

    /// AKAZE-style detection (mock implementation).
    fn detect_akaze(
        &self,
        image: &DynamicImage,
        _image_idx: u32,
        pyramid_level: u32,
        level_scale: f32,
        global_scale: &f32,
        exclusion: Option<ControlPointExclusionInput<'_>>,
    ) -> crate::alignment::Result<Vec<KeypointDescriptor>> {
        let gray = image.to_luma8();
        let (w, h) = gray.dimensions();

        // Finer grid for AKAZE (clamped to >= 1 to keep `step_by` valid).
        let grid_spacing = (24.0 * level_scale).max(1.0);
        let mut keypoints = Vec::new();
        let mut id_counter = 0u32;

        for y in (0..h).step_by(grid_spacing as usize) {
            for x in (0..w).step_by(grid_spacing as usize) {
                let px = x as f32;
                let py = y as f32;

                if px >= w as f32 || py >= h as f32 {
                    continue;
                }

                if let Some(excl) = exclusion {
                    let gs = (*global_scale).max(1e-9);
                    let ox = (px * level_scale) / gs;
                    let oy = (py * level_scale) / gs;
                    if excl.is_excluded(ox, oy) {
                        continue;
                    }
                }

                let response = self.compute_gradient_response(&gray, px as u32, py as u32) * 1.5;

                if response < self.config.min_response {
                    continue;
                }

                let gs = (*global_scale).max(1e-9);
                let kp = Keypoint {
                    id: id_counter,
                    x: (px * level_scale) / gs,
                    y: (py * level_scale) / gs,
                    scale: (level_scale * 1.6) / gs,
                    orientation: Some(0.0),
                    pyramid_level,
                    response,
                };

                // Generate float descriptor (simpler than real AKAZE)
                let desc = self.generate_float_descriptor(&gray, px as u32, py as u32);

                keypoints.push(KeypointDescriptor {
                    keypoint: kp,
                    descriptor: Descriptor::Float(desc),
                });
                id_counter += 1;
            }
        }

        Ok(keypoints)
    }

    /// SIFT-style detection (mock implementation).
    fn detect_sift(
        &self,
        image: &DynamicImage,
        image_idx: u32,
        pyramid_level: u32,
        level_scale: f32,
        global_scale: &f32,
        exclusion: Option<ControlPointExclusionInput<'_>>,
    ) -> crate::alignment::Result<Vec<KeypointDescriptor>> {
        // SIFT is similar to AKAZE but with more keypoints
        // We reuse akaze mock but with a different seed modifier in spatial_hash implicitly if we wanted,
        // but here we just call detect_akaze.
        let mut kps = self.detect_akaze(
            image,
            image_idx,
            pyramid_level,
            level_scale,
            global_scale,
            exclusion,
        )?;

        // Increase density by adding sub-pixel offsets
        let mut extra = Vec::new();
        for kp in &kps {
            let mut rng =
                DeterministicRng::new(self.config.seed.wrapping_add(kp.keypoint.id as u64));
            for _ in 0..2 {
                let offset_x = (rng.next_f32() - 0.5) * 4.0;
                let offset_y = (rng.next_f32() - 0.5) * 4.0;

                let mut new_kp = kp.clone();
                new_kp.keypoint.id = kps.len() as u32 + extra.len() as u32;
                new_kp.keypoint.x += offset_x;
                new_kp.keypoint.y += offset_y;
                new_kp.keypoint.response *= 0.9;
                extra.push(new_kp);
            }
        }

        kps.extend(extra);
        Ok(kps)
    }

    /// Compute a simple gradient-based response.
    fn compute_gradient_response(&self, gray: &image::GrayImage, x: u32, y: u32) -> f32 {
        let w = gray.width();
        let h = gray.height();

        if x == 0 || y == 0 || x >= w - 1 || y >= h - 1 {
            return 0.0;
        }

        let dx = gray.get_pixel(x + 1, y).0[0] as i32 - gray.get_pixel(x - 1, y).0[0] as i32;
        let dy = gray.get_pixel(x, y + 1).0[0] as i32 - gray.get_pixel(x, y - 1).0[0] as i32;

        ((dx * dx + dy * dy) as f32).sqrt().min(255.0)
    }

    /// Generate a binary ORB-like descriptor.
    fn generate_orb_descriptor(
        &self,
        gray: &image::GrayImage,
        cx: u32,
        cy: u32,
        seed: u64,
    ) -> Vec<u8> {
        let mut rng = DeterministicRng::new(seed);
        let mut desc = vec![0u8; 32]; // 256 bits
        let w = gray.width() as i32;
        let h = gray.height() as i32;
        let cx = cx as i32;
        let cy = cy as i32;

        for slot in desc.iter_mut() {
            let mut byte = 0u8;
            for bit in 0..8 {
                // Random offset pairs
                let offset1 = (rng.next_f32() - 0.5) * 30.0;
                let offset2 = (rng.next_f32() - 0.5) * 30.0;
                let offset3 = (rng.next_f32() - 0.5) * 30.0;
                let offset4 = (rng.next_f32() - 0.5) * 30.0;
                let x1 = ((cx as f32 + offset1) as i32).clamp(0, w - 1);
                let y1 = ((cy as f32 + offset2) as i32).clamp(0, h - 1);
                let x2 = ((cx as f32 + offset3) as i32).clamp(0, w - 1);
                let y2 = ((cy as f32 + offset4) as i32).clamp(0, h - 1);

                let p1 = gray.get_pixel(x1 as u32, y1 as u32).0[0];
                let p2 = gray.get_pixel(x2 as u32, y2 as u32).0[0];

                if p1 < p2 {
                    byte |= 1 << bit;
                }
            }
            *slot = byte;
        }

        desc
    }

    /// Generate a float descriptor.
    fn generate_float_descriptor(&self, gray: &image::GrayImage, cx: u32, cy: u32) -> Vec<f32> {
        let mut desc = Vec::with_capacity(64);
        let w = gray.width();
        let h = gray.height();

        // Sample gradient histograms in a 4x4 grid
        for gy in 0..4 {
            for gx in 0..4 {
                let region_x = (cx + gx * 4).min(w - 1);
                let region_y = (cy + gy * 4).min(h - 1);

                let mut sum_dx = 0.0f32;
                let mut sum_dy = 0.0f32;

                for dy in 0..4 {
                    for dx in 0..4 {
                        let px = (region_x + dx).min(w - 1);
                        let py = (region_y + dy).min(h - 1);

                        if px > 0 && px < w - 1 && py > 0 && py < h - 1 {
                            let dpx = gray.get_pixel(px + 1, py).0[0] as f32
                                - gray.get_pixel(px - 1, py).0[0] as f32;
                            let dpy = gray.get_pixel(px, py + 1).0[0] as f32
                                - gray.get_pixel(px, py - 1).0[0] as f32;
                            sum_dx += dpx;
                            sum_dy += dpy;
                        }
                    }
                }

                desc.push(sum_dx / 16.0);
                desc.push(sum_dy / 16.0);
                desc.push(sum_dx.abs() / 16.0);
                desc.push(sum_dy.abs() / 16.0);
            }
        }

        // Normalize
        let norm: f32 = desc.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-7);
        for v in &mut desc {
            *v /= norm;
        }

        desc
    }
}

/// Deterministic pseudo-RNG for reproducible results.
pub(crate) struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub(crate) fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        // SplitMix64
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    pub(crate) fn next_f32(&mut self) -> f32 {
        // Generate in [0, 1)
        ((self.next_u64() >> 11) as f32) / ((1u64 << 53) as f32)
    }

    pub(crate) fn next_usize(&mut self, max: usize) -> usize {
        if max == 0 {
            return 0;
        }
        (self.next_u64() as usize) % max
    }
}

/// Give the detector more code values for shadows and compensate for large
/// differences in exposure between the two feature images. The source
/// pixels and control-point coordinates are unaffected.
pub(super) fn recovery_luma(image: &DynamicImage) -> image::GrayImage {
    use rayon::prelude::*;
    fn linear_luma<const C: usize>(pixels: &[f32], w: u32, h: u32) -> image::GrayImage {
        let mut gray = image::GrayImage::new(w, h);
        gray.par_iter_mut()
            .with_min_len(4096)
            .zip(pixels.as_chunks::<C>().0)
            .for_each(|(out, pixel)| {
                *out = crate::color::transfer::linear_f32_to_srgb_u8(
                    0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2],
                );
            });
        gray
    }
    let (w, h) = image.dimensions();
    let mut gray = match image {
        DynamicImage::ImageRgb32F(rgb) => linear_luma::<3>(rgb.as_raw(), w, h),
        DynamicImage::ImageRgba32F(rgb) => linear_luma::<4>(rgb.as_raw(), w, h),
        _ => image.to_luma8(),
    };
    let mut hist = [0usize; 256];
    for &v in gray.as_raw() {
        hist[v as usize] += 1;
    }
    let omitted = gray.len() / 50;
    let percentile = |from_high_end| {
        let mut count = 0;
        (0..256)
            .map(|i| if from_high_end { 255 - i } else { i })
            .find(|&i| {
                count += hist[i];
                count > omitted
            })
    };
    if let (Some(low), Some(high)) = (percentile(false), percentile(true)) {
        let mut lut = [0u8; 256];
        let range = high.saturating_sub(low).max(64);
        for (i, v) in lut.iter_mut().enumerate() {
            *v = ((i.saturating_sub(low) * 255) / range).min(255) as u8;
        }
        for v in gray.as_mut() {
            *v = lut[*v as usize];
        }
    }
    gray
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hamming_distance_counts_every_byte_at_any_length() {
        let mut rng = DeterministicRng::new(3);
        for len in [0usize, 1, 7, 8, 9, 31, 32, 61, 64] {
            let mut bytes = || (0..len).map(|_| rng.next_u64() as u8).collect::<Vec<u8>>();
            let (a, b) = (bytes(), bytes());
            let expected: u32 = a.iter().zip(&b).map(|(x, y)| (x ^ y).count_ones()).sum();
            assert_eq!(
                Descriptor::Binary(a).hamming_distance(&Descriptor::Binary(b)),
                expected
            );
        }
    }

    #[test]
    fn a_kept_detection_image_gives_the_same_keypoints() {
        let mut rng = DeterministicRng::new(11);
        let image = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(400, 300, |x, y| {
            let block = if (x / 23 + y / 17) % 2 == 0 {
                0.3
            } else {
                0.05
            };
            image::Rgb([block + rng.next_f32() * 0.02; 3])
        }));
        let config = FeatureConfig {
            detector: FeatureDetector::OrbRust,
            max_dimension: 256,
            ..Default::default()
        };
        let kept = ScaledImage::new();
        for extractor in [
            FeatureExtractor::new(config),
            FeatureExtractor::for_linear_recovery(config),
        ] {
            let fresh = extractor.detect(&image, 0, None).unwrap();
            let reused = extractor
                .detect_scaled(&image, 0, None, Some(&kept), &Watch::default())
                .unwrap();
            assert!(fresh.count() > 20);
            assert_eq!(fresh.count(), reused.count());
            for (a, b) in fresh.keypoints.iter().zip(&reused.keypoints) {
                assert_eq!((a.keypoint, &a.descriptor), (b.keypoint, &b.descriptor));
            }
        }
        assert_eq!(kept.get().map(|image| image.width()), Some(256));
    }

    #[test]
    fn recovery_luma_expands_linear_shadow_detail_without_resizing() {
        let ramp = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(128, 64, |x, _| {
            image::Rgb([0.01 + x as f32 * 0.00005; 3])
        }));
        let encoded = recovery_luma(&ramp);
        assert_eq!(encoded.dimensions(), (128, 64));
        assert!(encoded[(127, 0)][0] - encoded[(0, 0)][0] > 20);
        assert!(ramp.to_luma8()[(127, 0)][0] - ramp.to_luma8()[(0, 0)][0] <= 2);
    }

    #[test]
    fn feature_config_default() {
        let cfg = FeatureConfig::default();
        assert_eq!(cfg.detector, FeatureDetector::Akaze);
        assert_eq!(cfg.max_dimension, 2048);
        assert_eq!(cfg.pyramid_levels, 3);
    }

    #[test]
    fn feature_config_presets() {
        let fast = FeatureConfig::fast();
        assert_eq!(fast.detector, FeatureDetector::Orb);
        assert_eq!(fast.target_keypoints, 1000);

        let accurate = FeatureConfig::accurate();
        assert_eq!(accurate.detector, FeatureDetector::Akaze);
        assert_eq!(accurate.target_keypoints, 4000);
    }

    #[test]
    fn deterministic_rng_produces_consistent_values() {
        let mut rng1 = DeterministicRng::new(12345);
        let mut rng2 = DeterministicRng::new(12345);

        for _ in 0..100 {
            assert_eq!(rng1.next_u64(), rng2.next_u64());
        }
    }

    #[test]
    fn descriptor_distances() {
        let d1 = Descriptor::Binary(vec![0b10101010, 0b11110000]);
        let d2 = Descriptor::Binary(vec![0b01010101, 0b00001111]);
        // Hamming distance: 8 + 8 = 16
        assert_eq!(d1.hamming_distance(&d2), 16);

        let f1 = Descriptor::Float(vec![1.0, 0.0, 0.0]);
        let f2 = Descriptor::Float(vec![0.0, 1.0, 0.0]);
        // Euclidean distance: sqrt(2)
        assert!((f1.euclidean_distance(&f2) - std::f32::consts::SQRT_2).abs() < 0.0001);
    }

    #[test]
    fn feature_extraction_produces_stable_counts() {
        // Create a simple test image
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            256,
            256,
            image::Rgba([128, 128, 128, 255]),
        ));

        let config = FeatureConfig::fast();
        let extractor = FeatureExtractor::new(config);

        let result1 = extractor.detect(&img, 0, None).unwrap();
        let result2 = extractor.detect(&img, 0, None).unwrap();

        // Should be deterministic
        assert_eq!(result1.count(), result2.count());
        assert_eq!(result1.keypoints.len(), result2.keypoints.len());
    }

    #[test]
    fn even_selection_keeps_weak_corners_outside_a_busy_region() {
        // 5000 strong points in one corner, 40 weak ones spread elsewhere.
        let mut points: Vec<(f32, f32, f32)> = (0..5000)
            .map(|i| ((i % 100) as f32, (i / 100) as f32, 1000.0 + i as f32))
            .collect();
        let weak: Vec<_> = (0..40)
            .map(|i| {
                (
                    200.0 + (i % 8) as f32 * 90.0,
                    150.0 + (i / 8) as f32 * 90.0,
                    1.0,
                )
            })
            .collect();
        points.extend(&weak);
        let mut reversed: Vec<_> = points.iter().rev().copied().collect();

        keep_spatially_even(&mut points, 400, (1000, 750), |p| *p);
        assert_eq!(points.len(), 400);
        assert!(weak.iter().all(|w| points.contains(w)));
        // The strongest point of the busy region still leads.
        assert_eq!(points[0].2, 5999.0);
        // The result does not depend on the input order.
        keep_spatially_even(&mut reversed, 400, (1000, 750), |p| *p);
        assert_eq!(points, reversed);
    }

    #[test]
    fn detection_result_density_overlay() {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            100,
            100,
            image::Rgba([128, 128, 128, 255]),
        ));

        let config = FeatureConfig::fast();
        let extractor = FeatureExtractor::new(config);
        let result = extractor.detect(&img, 0, None).unwrap();

        let overlay = result.density_overlay(10);
        // 100x100 image with 10x10 grid = 10x10 grid cells
        assert_eq!(overlay.len(), 10);
        assert_eq!(overlay[0].len(), 10);
    }

    fn make_vertical_edge_image(w: u32, h: u32, edge_x: u32) -> image::DynamicImage {
        let mut g = image::GrayImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = if x < edge_x { 0u8 } else { 255u8 };
                g.put_pixel(x, y, image::Luma([v]));
            }
        }
        image::DynamicImage::ImageLuma8(g)
    }

    #[test]
    fn exclusion_rect_filters_keypoints_deterministically() {
        let img = make_vertical_edge_image(64, 64, 32);

        let mut cfg = FeatureConfig::fast();
        // Keep this test simple: single pyramid level, no truncation.
        cfg.pyramid_levels = 1;
        cfg.target_keypoints = 0;
        cfg.min_response = 1.0;
        let extractor = FeatureExtractor::new(cfg);

        let baseline = extractor.detect(&img, 0, None).unwrap();
        assert!(baseline.count() > 0);

        // Ensure there is at least one keypoint in the region we will exclude.
        assert!(baseline
            .keypoints
            .iter()
            .any(|k| (k.keypoint.x - 32.0).abs() < 1e-3));

        let rects = [ExclusionRect {
            x: 24,
            y: 0,
            w: 32,
            h: 64,
        }];
        let excl = ControlPointExclusionInput {
            mask_red: None,
            mask_red_threshold: 128,
            rects: &rects,
        };

        let filtered = extractor.detect(&img, 0, Some(excl)).unwrap();
        assert_eq!(filtered.count(), 0);
    }

    #[test]
    fn mask_red_exclusion_filters_keypoints_deterministically() {
        let img = make_vertical_edge_image(64, 64, 32);

        let mut cfg = FeatureConfig::fast();
        cfg.pyramid_levels = 1;
        cfg.target_keypoints = 0;
        cfg.min_response = 1.0;
        let extractor = FeatureExtractor::new(cfg);

        let baseline = extractor.detect(&img, 0, None).unwrap();
        assert!(baseline
            .keypoints
            .iter()
            .any(|k| (k.keypoint.x - 32.0).abs() < 1e-3));

        let mut mask = crate::render::MaskImage::new_empty(64, 64);
        // Mark the expected keypoint location as excluded via Red.
        let x = 32usize;
        let y = 32usize;
        let idx = (y * 64 + x) * 3;
        mask.values[idx] = 255;

        let excl = ControlPointExclusionInput {
            mask_red: Some(&mask),
            mask_red_threshold: 128,
            rects: &[],
        };

        let filtered = extractor.detect(&img, 0, Some(excl)).unwrap();
        assert_eq!(filtered.count(), 0);
    }

    #[test]
    fn keypoint_coords_map_back_to_original_image_when_downscaled() {
        // Regression test: detection downsizes images larger than `max_dimension`;
        // keypoints must be reported in ORIGINAL image pixel coordinates.
        let img = make_vertical_edge_image(4096, 512, 2048);

        let mut cfg = FeatureConfig::fast();
        cfg.pyramid_levels = 1;
        cfg.target_keypoints = 0;
        cfg.min_response = 1.0;
        cfg.max_dimension = 1024; // global downscale factor 0.25
        let extractor = FeatureExtractor::new(cfg);

        let result = extractor.detect(&img, 0, None).unwrap();
        assert!(!result.keypoints.is_empty());

        // All keypoints must lie inside original-image bounds and sit along the
        // edge at x = 2048 (gradient columns 2047/2048 in the source image).
        for k in &result.keypoints {
            assert!(
                k.keypoint.x >= 0.0 && k.keypoint.x <= 4096.0,
                "keypoint x {} out of original bounds",
                k.keypoint.x
            );
            assert!(
                k.keypoint.y >= 0.0 && k.keypoint.y <= 512.0,
                "keypoint y {} out of original bounds",
                k.keypoint.y
            );
        }
        assert!(
            result
                .keypoints
                .iter()
                .any(|k| (k.keypoint.x - 2048.0).abs() < 2.0),
            "expected keypoints near the vertical edge at x=2048, got {:?}",
            result
                .keypoints
                .iter()
                .map(|k| k.keypoint.x)
                .take(8)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn detect_does_not_panic_on_degenerate_scale_configs() {
        // Extreme aspect ratio + many pyramid levels must not panic in step_by/resize.
        let img = make_vertical_edge_image(100000, 8, 50000);

        let mut cfg = FeatureConfig::fast();
        cfg.pyramid_levels = 12;
        cfg.target_keypoints = 0;
        cfg.min_response = 0.0;
        cfg.max_dimension = 2048;
        let extractor = FeatureExtractor::new(cfg);

        let result = extractor.detect(&img, 0, None).unwrap();
        // compute_scale must keep both dimensions >= 1 px.
        assert!(result.keypoints.iter().all(|k| k.keypoint.x >= 0.0));
    }
}

#[cfg(test)]
mod detector_label_tests {
    use super::detector_metrics_label;

    #[test]
    fn sift_is_labeled_as_the_mock_it_is() {
        assert_eq!(detector_metrics_label("sift"), "akaze-mock+sift-jitter");
        assert_eq!(detector_metrics_label("SIFT"), "akaze-mock+sift-jitter");
        assert_eq!(detector_metrics_label(" akaze "), " akaze ");
        assert_eq!(detector_metrics_label("orb"), "orb");
        assert_eq!(detector_metrics_label("custom"), "custom");
    }
}
