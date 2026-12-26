use nalgebra::Vector3;
use serde::{Deserialize, Serialize};

/// Input lens projection model.
///
/// - [`LensModelKind::PinholeRadtan`]: rectilinear pinhole + OpenCV-style
///   radtan distortion (the legacy and default model).
/// - [`LensModelKind::FisheyeEquidistant`]: equidistant fisheye
///   (`r = f·θ`, circular or full-frame) with
///   image-circle crop semantics — see [`FisheyeCircleParams`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LensModelKind {
    PinholeRadtan,
    FisheyeEquidistant,
}

/// Image-circle semantics for [`LensModelKind::FisheyeEquidistant`].
///
/// The circle is the physical coverage boundary of the lens on the sensor:
/// pixels outside it carry no valid bearing. The `format` selects how the
/// published field of view maps onto the frame when the focal is
/// derived from factory facts:
///
/// - [`crate::lens::FisheyeFormat::Circular`]: the image circle is inscribed
///   in the sensor (radius = `min(w, h) / 2`); corners are outside the circle.
/// - [`crate::lens::FisheyeFormat::Fullframe`]: the image circle covers the
///   sensor diagonal (radius = `hypot(w, h) / 2`).
///
/// After derivation the model is fully determined by the pixel intrinsics
/// (`fx`/`fy`/`cx`/`cy`), `fov_deg` and the optional `fisheye_factor` morph:
/// the coverage boundary is `θ ≤ fov_deg / 2` (a true bearing angle), which
/// lands exactly on the inscribed circle / diagonal at the derivation
/// resolution.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct FisheyeCircleParams {
    /// Image-circle format (circular = inscribed circle, full-frame =
    /// sensor diagonal). Defaults to circular (the classic 180° circular
    /// fisheye).
    #[serde(default = "default_fisheye_format")]
    pub format: crate::lens::FisheyeFormat,
    /// Field of view (degrees) covered by the image circle DIAMETER.
    /// 180° is the canonical fisheye value; the Laowa 4mm publishes 210°.
    #[serde(default = "default_fisheye_fov_deg")]
    pub fov_deg: f64,
    /// Fisheye factor `t ∈ [-1, 1]`, a continuous morph between projections
    /// as published in the Hugin manual ("Fisheye") and the PanoTools wiki
    /// ("Fisheye Projection"): the radial mapping between the bearing angle θ
    /// and the normalized pixel radius r (in `f·θ` units, focal folded into
    /// fx/fy) is
    ///
    /// - `r(θ) = θ` for `|t| ≤ 1e-10` (equidistant — the default, and the
    ///   historical byte-identical behavior),
    /// - `r(θ) = tan(θ·t)/t` for `t > 0` (rectilinear at `t = 1`),
    /// - `r(θ) = sin(θ·t)/t` for `t < 0` (orthographic at `t = -1`),
    ///
    /// with the inverse `θ(r) = atan(r·t)/t` / `asin(clamp(r·t, ±1))/t`.
    /// The mapping is injective only for `θ·|t| < π/2`
    /// ([`Self::max_injective_angle`]); angles beyond it are outside the
    /// coverage boundary in both projection directions. Defaults to 0
    /// (pure equidistant); omitted in serialization while 0.0 so existing
    /// serialized params stay byte-identical.
    #[serde(default, skip_serializing_if = "fisheye_factor_is_equidistant")]
    pub fisheye_factor: f64,
}

/// equidistant threshold: factors with `|t|` below it use the equidistant
/// formula.
pub const FISHEYE_FACTOR_EQUIDISTANT_EPS: f64 = 1e-10;

fn default_fisheye_format() -> crate::lens::FisheyeFormat {
    crate::lens::FisheyeFormat::Circular
}

fn default_fisheye_fov_deg() -> f64 {
    180.0
}

fn fisheye_factor_is_equidistant(factor: &f64) -> bool {
    *factor == 0.0
}

impl Default for FisheyeCircleParams {
    fn default() -> Self {
        Self {
            format: default_fisheye_format(),
            fov_deg: default_fisheye_fov_deg(),
            fisheye_factor: 0.0,
        }
    }
}

impl FisheyeCircleParams {
    /// True when the params equal the serde default (used to keep legacy
    /// serialization byte-identical: the field is omitted entirely).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// True when the configured factor behaves as the pure equidistant
    /// mapping (see [`Self::fisheye_factor`]).
    pub fn is_equidistant_factor(&self) -> bool {
        self.fisheye_factor.abs() <= FISHEYE_FACTOR_EQUIDISTANT_EPS
    }

    /// Half the published field of view, in radians: the maximum angle from
    /// the optical axis that lands inside the image circle.
    pub fn theta_max_rad(&self) -> f64 {
        (self.fov_deg.clamp(1.0, 359.0) * 0.5).to_radians()
    }

    /// Largest bearing angle with a well-defined radius under the
    /// configured factor: the injective-domain limit `π / (2·|t|)` for a
    /// non-equidistant factor, `None` (unbounded within the circle) for the
    /// equidistant family.
    pub fn max_injective_angle(&self) -> Option<f64> {
        if self.is_equidistant_factor() {
            None
        } else {
            Some(std::f64::consts::FRAC_PI_2 / self.fisheye_factor.abs())
        }
    }

    /// Project-boundary validation: the factor must be finite and within
    /// `[-1, 1]`, and a non-equidistant
    /// factor needs a field of view inside its injective domain
    /// (`θ_max·|t| < 90°`), otherwise the published FOV could not span the
    /// image circle at all.
    pub fn validate(&self) -> anyhow::Result<()> {
        if !self.fisheye_factor.is_finite() {
            anyhow::bail!("fisheye_factor must be finite");
        }
        if !(-1.0..=1.0).contains(&self.fisheye_factor) {
            anyhow::bail!("fisheye_factor must be within [-1, 1]");
        }
        if let Some(limit) = self.max_injective_angle() {
            if self.theta_max_rad() >= limit {
                anyhow::bail!(
                    "fisheye_factor {} supports a maximum field of view of {} degrees, got {}",
                    self.fisheye_factor,
                    2.0 * limit.to_degrees(),
                    self.fov_deg
                );
            }
        }
        Ok(())
    }

    /// Bearing angle θ → normalized pixel radius r under the configured
    /// factor (see [`Self::fisheye_factor`]). `None` when θ is outside the
    /// injective domain of a non-equidistant factor; callers treat that as
    /// outside the image circle.
    pub fn angle_to_normalized_radius(&self, theta: f64) -> Option<f64> {
        let t = self.fisheye_factor;
        if self.is_equidistant_factor() {
            return Some(theta);
        }
        let x = theta * t;
        if !x.is_finite() || x.abs() >= std::f64::consts::FRAC_PI_2 {
            return None;
        }
        if t > 0.0 {
            Some(x.tan() / t)
        } else {
            Some(x.sin() / t)
        }
    }

    /// Normalized pixel radius r → bearing angle θ; the inverse of
    /// [`Self::angle_to_normalized_radius`] on its injective domain. For
    /// `t < 0` radii beyond the orthographic limit `1/|t|` saturate at
    /// `θ = 90°` (`r·t` is clamped to ±1 before
    /// the arcsine).
    pub fn normalized_radius_to_angle(&self, r: f64) -> f64 {
        let t = self.fisheye_factor;
        if self.is_equidistant_factor() {
            return r;
        }
        if t > 0.0 {
            (r * t).atan() / t
        } else {
            (r * t).clamp(-1.0, 1.0).asin() / t
        }
    }

    /// Radius (px) of the image circle for a frame of `w × h` under this
    /// format's circle semantics (inscribed circle vs sensor diagonal).
    pub fn circle_radius_px(&self, w: u32, h: u32) -> f64 {
        match self.format {
            crate::lens::FisheyeFormat::Circular => (w.min(h).max(1) as f64) * 0.5,
            crate::lens::FisheyeFormat::Fullframe => {
                let rx = (w.max(1) as f64) * 0.5;
                let ry = (h.max(1) as f64) * 0.5;
                (rx * rx + ry * ry).sqrt()
            }
        }
    }

    /// Equidistant focal length (px) so that the published `fov_deg` spans
    /// exactly the image circle diameter of a `w × h` frame
    /// (`f_eq = r_circle / θ_max` — the `lens::fisheye` defish convention).
    ///
    /// Exact only for the default equidistant factor; callers deriving the
    /// focal for a possibly-morphed model must use [`Self::focal_px`].
    pub fn equidistant_focal_px(&self, w: u32, h: u32) -> f64 {
        self.circle_radius_px(w, h) / self.theta_max_rad()
    }

    /// Lens focal (px) so that the published `fov_deg` — a TRUE bearing
    /// angle spanning the image-circle diameter — maps exactly onto the
    /// image circle of a `w × h` frame under the configured factor:
    /// `f = r_circle / r(θ_max)`. `None` when the factor cannot map
    /// `θ_max` (params failing [`Self::validate`]).
    pub fn focal_px(&self, w: u32, h: u32) -> Option<f64> {
        let r_norm = self.angle_to_normalized_radius(self.theta_max_rad())?;
        let r_norm = if r_norm <= 1e-12 { 1e-12 } else { r_norm };
        Some(self.circle_radius_px(w, h) / r_norm)
    }
}

fn kind_is_legacy(kind: &LensModelKind) -> bool {
    *kind == LensModelKind::PinholeRadtan
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LensParams {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    pub k1: f64,
    pub k2: f64,
    pub k3: f64,
    pub p1: f64,
    pub p2: f64,
    /// Input projection model. Serde-defaulted so existing project/DB/BA
    /// JSON keeps loading; the default preserves the legacy pinhole+radtan
    /// behavior byte-identically, and legacy serialization omits the field
    /// entirely (`skip_serializing_if`).
    #[serde(default = "default_kind", skip_serializing_if = "kind_is_legacy")]
    pub kind: LensModelKind,
    /// Image-circle parameters (consumed only when
    /// `kind == FisheyeEquidistant`). Omitted in serialization while equal to
    /// the default for the same byte-identity reason.
    #[serde(default, skip_serializing_if = "FisheyeCircleParams::is_default")]
    pub fisheye: FisheyeCircleParams,
}

impl LensParams {
    pub fn from_image_size_default(w: u32, h: u32) -> Self {
        let w = (w as f64).max(1.0);
        let h = (h as f64).max(1.0);
        let f = w.max(h) * 0.8;
        Self {
            fx: f,
            fy: f,
            cx: (w - 1.0) * 0.5,
            cy: (h - 1.0) * 0.5,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            kind: LensModelKind::PinholeRadtan,
            fisheye: FisheyeCircleParams::default(),
        }
    }

    /// Equidistant-fisheye intrinsics for a `w × h` frame: the focal derived
    /// from `fov_deg` spanning the image circle of `format` (honoring a
    /// non-default `fisheye_factor` via [`FisheyeCircleParams::focal_px`];
    /// factor params beyond their injective FOV domain fall back to the
    /// equidistant derivation — [`FisheyeCircleParams::validate`] rejects
    /// those combos at the project boundary), principal point
    /// at the frame center, no distortion. Used by the factory-DB apply path
    /// and the CLI/desktop lens-model selection.
    pub fn from_fisheye_circle(w: u32, h: u32, fisheye: FisheyeCircleParams) -> Self {
        let f = fisheye
            .focal_px(w, h)
            .unwrap_or_else(|| fisheye.equidistant_focal_px(w, h));
        Self {
            fx: f,
            fy: f,
            cx: ((w.max(1) as f64) - 1.0) * 0.5,
            cy: ((h.max(1) as f64) - 1.0) * 0.5,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            kind: LensModelKind::FisheyeEquidistant,
            fisheye,
        }
    }

    pub fn with_focal_px(mut self, f: f64) -> Self {
        self.fx = f;
        self.fy = f;
        self
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct LensLocks {
    #[serde(default)]
    pub fx: bool,
    #[serde(default)]
    pub fy: bool,
    #[serde(default = "default_lock_true")]
    pub cx: bool,
    #[serde(default = "default_lock_true")]
    pub cy: bool,
    #[serde(default)]
    pub k1: bool,
    #[serde(default)]
    pub k2: bool,
    #[serde(default)]
    pub k3: bool,
    #[serde(default)]
    pub p1: bool,
    #[serde(default)]
    pub p2: bool,
}

fn default_lock_true() -> bool {
    true
}

impl Default for LensLocks {
    fn default() -> Self {
        Self {
            fx: false,
            fy: false,
            cx: true,
            cy: true,
            k1: false,
            k2: false,
            k3: false,
            p1: false,
            p2: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LensPrior {
    pub mean: f64,
    pub sigma: f64,
}

impl LensPrior {
    pub fn penalty(self, x: f64) -> f64 {
        let s = self.sigma.abs().max(1e-9);
        let z = (x - self.mean) / s;
        z * z
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct LensPriors {
    #[serde(default)]
    pub fx: Option<LensPrior>,
    #[serde(default)]
    pub fy: Option<LensPrior>,
    #[serde(default)]
    pub cx: Option<LensPrior>,
    #[serde(default)]
    pub cy: Option<LensPrior>,
    #[serde(default)]
    pub k1: Option<LensPrior>,
    #[serde(default)]
    pub k2: Option<LensPrior>,
    #[serde(default)]
    pub k3: Option<LensPrior>,
    #[serde(default)]
    pub p1: Option<LensPrior>,
    #[serde(default)]
    pub p2: Option<LensPrior>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensGroup {
    pub id: String,
    #[serde(default = "default_kind")]
    pub kind: LensModelKind,
    pub params: LensParams,
    #[serde(default)]
    pub locks: LensLocks,
    #[serde(default)]
    pub priors: LensPriors,
    /// Optional rolling shutter model parameters.
    ///
    /// Assumptions:
    /// - Scanline readout is linear over the frame in the configured direction.
    /// - Camera angular velocity is approximately constant during readout.
    /// - The model applies a small extra rotation that varies with the normalized y position.
    #[serde(default)]
    pub rolling_shutter: Option<RollingShutterParamsV1>,
    #[serde(default)]
    pub vignetting: Option<crate::photometric::vignetting::VignettingParams>,
    #[serde(default)]
    pub chromatic_aberration: Option<crate::color::ChromaticAberrationParams>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RollingShutterScanDirectionV1 {
    TopToBottom,
    BottomToTop,
}

fn default_rs_scan_direction() -> RollingShutterScanDirectionV1 {
    RollingShutterScanDirectionV1::TopToBottom
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RollingShutterParamsV1 {
    /// Enable rolling shutter compensation.
    #[serde(default)]
    pub enabled: bool,

    /// Scanline direction.
    #[serde(default = "default_rs_scan_direction")]
    pub scan_direction: RollingShutterScanDirectionV1,

    /// Total yaw rotation (radians) accumulated from top to bottom of the frame.
    /// Positive yaw rotates the camera to the right.
    #[serde(default)]
    pub yaw_rad: f64,

    /// Total pitch rotation (radians) accumulated from top to bottom of the frame.
    #[serde(default)]
    pub pitch_rad: f64,

    /// Total roll rotation (radians) accumulated from top to bottom of the frame.
    #[serde(default)]
    pub roll_rad: f64,
}

impl RollingShutterParamsV1 {
    pub fn is_effectively_disabled(&self) -> bool {
        !self.enabled
            || (!self.yaw_rad.is_finite()
                || !self.pitch_rad.is_finite()
                || !self.roll_rad.is_finite())
            || (self.yaw_rad.abs() < 1e-12
                && self.pitch_rad.abs() < 1e-12
                && self.roll_rad.abs() < 1e-12)
    }
}

fn default_kind() -> LensModelKind {
    LensModelKind::PinholeRadtan
}

#[derive(Debug, Clone, Copy)]
pub struct LensClamps {
    pub k_abs_max: f64,
    pub f_min_px: f64,
    pub f_max_px: f64,
}

impl LensClamps {
    pub fn from_image_size(w: u32, h: u32) -> Self {
        let m = (w.max(h) as f64).max(1.0);
        Self {
            k_abs_max: 1.0,
            f_min_px: m * 0.2,
            f_max_px: m * 4.0,
        }
    }
}

pub fn clamp_lens_params(mut p: LensParams, clamps: LensClamps) -> LensParams {
    p.fx = p.fx.clamp(clamps.f_min_px, clamps.f_max_px);
    p.fy = p.fy.clamp(clamps.f_min_px, clamps.f_max_px);
    p.k1 = p.k1.clamp(-clamps.k_abs_max, clamps.k_abs_max);
    p.k2 = p.k2.clamp(-clamps.k_abs_max, clamps.k_abs_max);
    p.k3 = p.k3.clamp(-clamps.k_abs_max, clamps.k_abs_max);
    p.p1 = p.p1.clamp(-0.5, 0.5);
    p.p2 = p.p2.clamp(-0.5, 0.5);
    p
}

// ---------------------------------------------------------------------------
// Radtan valid-domain guard (radial fold-over policy)
//
// The radtan forward map `distort_radtan` is only invertible on a bounded
// domain. Writing the radial polynomial as `D(t) = 1 + k1·t + k2·t² + k3·t³`
// with `t = r²` (the UNDISTORTED planar radius squared) and the radial map as
// `r_d(r) = r·D(r²)`, the 2×2 Jacobian determinant of the pure radial map is
// `det = D(t) · d(r_d)/dr`, so the map stays locally invertible and
// orientation-preserving exactly while BOTH factors are positive:
//
//   1. D(t) > 0            — the point does not flip through the origin
//                            (D < 0 mirrors the sample to the opposite side);
//   2. d(r_d)/dr > 0, i.e. `1 + 3k1·t + 5k2·t² + 7k3·t³ > 0` — the radius
//      map is strictly monotone. Past its first positive root (the fold
//      peak) the map runs backwards: far off-axis bearings land back INSIDE
//      the frame with positive blend weight (e.g. k1 = -0.3 folds bearings
//      between ~47° and ~61° off-axis into a typical 640×480 frame, and
//      beyond ~61° they mirror to the opposite side).
//
// Adding tangential distortion, the full Jacobian
//   J = [[D + 2x²D' + 2p1·y + 6p2·x,  2xy·D' + 2p1·x + 2p2·y],
//        [2xy·D' + 2p1·x + 2p2·y,    D + 2y²D' + 6p1·y + 2p2·x]]
// (D' = dD/dt = k1 + 2k2·t + 3k3·t²) is SYMMETRIC, so requiring it positive
// definite (det > 0, J11 > 0, J22 > 0) makes it a P-matrix; by the
// Gale–Nikaido theorem the map restricted to the (convex) domain disk is
// then globally injective — a purely tangential fold cannot hide inside a
// locally invertible-looking radius bound.
//
// The practical frame bound: the distorted landing point must lie inside the
// principal-point-centered corner disk, `(cx/fx)² + (cy/fy)²` in distorted
// normalized units, times `(1 + RADTAN_DOMAIN_FRAME_MARGIN)²`. The pixel
// rectangle inscribes that disk (its farthest point IS a frame corner), so
// this NEVER rejects a sample that would land inside the frame — it only
// caps extrapolated bearings whose distorted radius exceeds any legitimate
// pixel (exact when the principal point centers the frame, the default with
// `LensLocks::cx/cy` locked; otherwise it is the documented convention).
//
// Guard contract (mirrored by the GPU kernel `warp_sample.wgsl`, the PE GLSL
// preview in `aurastitch-tauri/.../gl/shaders.ts` and the TS lens port
// `math/lens.ts`): the forward projection rejects bearings whose undistorted
// planar point fails the radial factors or the Jacobian PD test, or whose
// distorted landing leaves the practical frame disk; the inverse rejects
// pixels whose undistorted result fails the same tests (fold/dead-zone
// pixels have no invertible preimage). Rejected samples return `None` (CPU)
// / zero coverage (GPU, GL) so mirrored ghost content can never enter a
// render, a BA residual or a preview.
// ---------------------------------------------------------------------------

/// Jacobian-sign epsilon for [`radtan_undistorted_point_in_domain`]: the
/// factors must be strictly positive (values at or below this are treated as
/// degenerate/folded). Normalized units are O(1) across the frame, so the
/// epsilon is scale-free in practice.
pub const RADTAN_DOMAIN_JACOBIAN_EPS: f64 = 1e-12;

/// Practical-frame margin on the corner disk
/// ([`radtan_frame_practical_radius_sq`]): a 2% slack for floating-point
/// boundary samples. The disk already inscribes the pixel rectangle, so the
/// margin cannot admit folded content (the fold lives far beyond it) and
/// cannot reject any in-frame sample.
pub const RADTAN_DOMAIN_FRAME_MARGIN: f64 = 0.02;

/// The two radial Jacobian factors at the undistorted radius squared `r2`:
/// `(D(r2), d(r·D)/dr)` — see the module-level valid-domain notes. Both must
/// be strictly positive for the radial map to be locally invertible and
/// orientation-preserving at that radius.
pub fn radtan_radial_jacobian_factors(k1: f64, k2: f64, k3: f64, r2: f64) -> (f64, f64) {
    let r4 = r2 * r2;
    let r6 = r4 * r2;
    let d = 1.0 + k1 * r2 + k2 * r4 + k3 * r6;
    let dmono = 1.0 + 3.0 * k1 * r2 + 5.0 * k2 * r4 + 7.0 * k3 * r6;
    (d, dmono)
}

/// Entries of the full radial+tangential Jacobian at the undistorted planar
/// point `(x, y)`: `(j11, j12, j22, det)`. The matrix is symmetric; it is
/// positive definite exactly when `det > 0, j11 > 0, j22 > 0`.
pub fn radtan_jacobian_terms(p: &LensParams, x: f64, y: f64) -> (f64, f64, f64, f64) {
    let r2 = x * x + y * y;
    let dprime = p.k1 + 2.0 * p.k2 * r2 + 3.0 * p.k3 * r2 * r2;
    let d = 1.0 + p.k1 * r2 + p.k2 * r2 * r2 + p.k3 * r2 * r2 * r2;
    let j11 = d + 2.0 * x * x * dprime + 2.0 * p.p1 * y + 6.0 * p.p2 * x;
    let j12 = 2.0 * x * y * dprime + 2.0 * p.p1 * x + 2.0 * p.p2 * y;
    let j22 = d + 2.0 * y * y * dprime + 6.0 * p.p1 * y + 2.0 * p.p2 * x;
    let det = j11 * j22 - j12 * j12;
    (j11, j12, j22, det)
}

/// Undistorted-side half of the valid-domain guard (tests 1+2 of the
/// module-level contract): the radial Jacobian factors must stay positive
/// and the full radial+tangential Jacobian must be positive definite at the
/// undistorted planar point `(x, y)`.
pub fn radtan_undistorted_point_in_domain(p: &LensParams, x: f64, y: f64) -> bool {
    let r2 = x * x + y * y;
    let (d, dmono) = radtan_radial_jacobian_factors(p.k1, p.k2, p.k3, r2);
    if !(d > RADTAN_DOMAIN_JACOBIAN_EPS && dmono > RADTAN_DOMAIN_JACOBIAN_EPS) {
        return false;
    }
    let (j11, _j12, j22, det) = radtan_jacobian_terms(p, x, y);
    det > RADTAN_DOMAIN_JACOBIAN_EPS && j11 > 0.0 && j22 > 0.0
}

/// Distorted-normalized radius squared of the principal-point-centered frame
/// corner: `(cx/fx)² + (cy/fy)²`. The farthest in-frame distorted radius
/// (the pixel rectangle inscribes this disk).
pub fn radtan_frame_corner_radius_sq(fx: f64, fy: f64, cx: f64, cy: f64) -> f64 {
    let nx = cx / fx;
    let ny = cy / fy;
    nx * nx + ny * ny
}

/// Practical-frame distorted radius squared including
/// [`RADTAN_DOMAIN_FRAME_MARGIN`] — the distorted-side domain limit used by
/// the pinhole-radtan guard.
pub fn radtan_frame_practical_radius_sq(fx: f64, fy: f64, cx: f64, cy: f64) -> f64 {
    radtan_frame_corner_radius_sq(fx, fy, cx, cy) * (1.0 + RADTAN_DOMAIN_FRAME_MARGIN).powi(2)
}

/// Distorted-side half of the valid-domain guard (test 3): the distorted
/// landing `(xd, yd)` must lie inside the practical frame disk. Fisheye
/// paths do not apply this check — their coverage contract is the image
/// circle on the undistorted angle radius (`theta <= theta_max`), and the
/// render bounds cull stays the final authority for the pixel rectangle.
pub fn radtan_distorted_in_practical_frame(p: &LensParams, xd: f64, yd: f64) -> bool {
    let limit = radtan_frame_practical_radius_sq(p.fx, p.fy, p.cx, p.cy);
    xd * xd + yd * yd <= limit
}

pub fn distort_radtan(p: &LensParams, x: f64, y: f64) -> (f64, f64) {
    let r2 = x * x + y * y;
    let r4 = r2 * r2;
    let r6 = r4 * r2;
    let radial = 1.0 + p.k1 * r2 + p.k2 * r4 + p.k3 * r6;
    let x_tan = 2.0 * p.p1 * x * y + p.p2 * (r2 + 2.0 * x * x);
    let y_tan = p.p1 * (r2 + 2.0 * y * y) + 2.0 * p.p2 * x * y;
    (x * radial + x_tan, y * radial + y_tan)
}

/// Invert [`distort_radtan`] at `(xd, yd)`: damped Newton iteration on
/// `F(x) = distort(x) − (xd, yd)` using the analytic symmetric Jacobian
/// ([`radtan_jacobian_terms`]), with a residual-checked convergence contract.
///
/// Returns `None` when the iteration fails to reach the tolerance — non-finite
/// iterates, a (near-)singular local Jacobian, or a residual that cannot be
/// reduced. A pixel in a radtan fold or dead zone (beyond the valid domain of
/// the module-level notes) has no invertible preimage and lands in one of
/// those cases, so callers must treat `None` as "no bearing", not as a
/// fallback value. This replaces the previous unguarded 10-step fixed-point
/// loop, which silently returned non-converged points (the audit's
/// "Radtan undistortion is an unguarded 10-step fixed-point iteration").
///
/// With `k = p = 0` the first residual is exactly zero and the input is
/// returned unchanged (bit-identical to the legacy behavior).
pub fn undistort_radtan(p: &LensParams, xd: f64, yd: f64) -> Option<(f64, f64)> {
    if !(xd.is_finite() && yd.is_finite()) {
        return None;
    }
    // Normalized coordinates are O(1) across the frame; a 1e-12 residual is
    // ~1e-4 px at f = 1e5 and quadratic Newton converges far past it.
    const TOL: f64 = 1e-12;
    const MAX_ITERS: usize = 25;
    const DAMPING_STEPS: usize = 6;
    let mut x = xd;
    let mut y = yd;
    for _ in 0..MAX_ITERS {
        let (x_est, y_est) = distort_radtan(p, x, y);
        let ex = x_est - xd;
        let ey = y_est - yd;
        let r2 = ex * ex + ey * ey;
        if !r2.is_finite() || !x.is_finite() || !y.is_finite() {
            return None;
        }
        if r2 <= TOL * TOL {
            return Some((x, y));
        }
        let (j11, j12, j22, det) = radtan_jacobian_terms(p, x, y);
        // Singular Jacobian: the point sits on (or past) a fold of the
        // forward map — no usable Newton step exists.
        if !det.is_finite() || det.abs() <= RADTAN_DOMAIN_JACOBIAN_EPS {
            return None;
        }
        // Solve J·δ = r for the symmetric 2×2 (adjugate / det), then step
        // x − δ with a halving line search: accept the first damping that
        // strictly reduces the residual, bail when none does (oscillation /
        // divergence instead of a silently wrong answer).
        let dx = (j22 * ex - j12 * ey) / det;
        let dy = (-j12 * ex + j11 * ey) / det;
        let mut accepted = false;
        let mut lambda = 1.0f64;
        for _ in 0..DAMPING_STEPS {
            let xn = x - lambda * dx;
            let yn = y - lambda * dy;
            let (xn_est, yn_est) = distort_radtan(p, xn, yn);
            let rn2 = (xn_est - xd) * (xn_est - xd) + (yn_est - yd) * (yn_est - yd);
            if rn2.is_finite() && rn2 < r2 {
                x = xn;
                y = yn;
                accepted = true;
                break;
            }
            lambda *= 0.5;
        }
        if !accepted {
            return None;
        }
    }
    None
}

pub fn bearing_from_pixel_radtan(
    p: &LensParams,
    x_px: f64,
    y_px: f64,
) -> Option<nalgebra::Vector3<f64>> {
    if !(p.fx.is_finite() && p.fy.is_finite() && p.fx > 0.0 && p.fy > 0.0) {
        return None;
    }
    if !(x_px.is_finite() && y_px.is_finite()) {
        return None;
    }
    let xd = (x_px - p.cx) / p.fx;
    let yd = (y_px - p.cy) / p.fy;
    // Residual-checked inversion; `None` here means the pixel sits in a
    // radtan fold / dead zone (no invertible preimage) — never a guessed
    // bearing (see `undistort_radtan`).
    let (x, y) = undistort_radtan(p, xd, yd)?;
    // Fold guard on the undistorted result: a pixel on the folded sheet of a
    // barrel lens converges to a radius past the monotone domain, and a
    // purely tangential fold breaks the Jacobian PD test there.
    if !radtan_undistorted_point_in_domain(p, x, y) {
        return None;
    }
    // Practical-frame guard: the pixel itself must lie inside the
    // principal-point-centered corner disk (+margin), matching the forward
    // projection's distorted-side contract.
    if !radtan_distorted_in_practical_frame(p, xd, yd) {
        return None;
    }
    let v = nalgebra::Vector3::new(x, y, 1.0);
    let n = v.norm();
    (n.is_finite() && n > 0.0).then_some(v / n)
}

/// Camera bearing (standard CV y-down camera frame) → pixel, through the
/// pinhole + radtan model. Beyond the behind-camera cull (`b.z <= 1e-9`),
/// bearings whose undistorted planar point leaves the radtan valid domain
/// (radial fold / tangential fold, see the module-level guard notes) or
/// whose distorted landing leaves the practical frame disk return `None`:
/// a barrel lens folding far-off-axis bearings back into the frame must not
/// inject mirrored ghost content, and CPU/GPU/GL parity is preserved by the
/// same documented contract on every surface.
pub fn project_bearing_to_pixel_radtan(
    p: &LensParams,
    b: nalgebra::Vector3<f64>,
) -> Option<(f64, f64)> {
    if b.z <= 1e-9 {
        return None;
    }
    if !(p.fx.is_finite() && p.fy.is_finite() && p.fx > 0.0 && p.fy > 0.0) {
        return None;
    }
    let x = b.x / b.z;
    let y = b.y / b.z;
    // Radial fold-over guard: reject bearings past the monotone/invertible
    // radius or through the origin flip before they can land back inside
    // the frame, and the tangential Jacobian PD condition.
    if !radtan_undistorted_point_in_domain(p, x, y) {
        return None;
    }
    let (xd, yd) = distort_radtan(p, x, y);
    // Practical-frame guard: the landing must stay inside the corner disk
    // (never rejects an in-frame sample — the rectangle inscribes the disk).
    if !radtan_distorted_in_practical_frame(p, xd, yd) {
        return None;
    }
    let u = p.cx + p.fx * xd;
    let v = p.cy + p.fy * yd;
    Some((u, v))
}

/// Equidistant-fisheye source pixel → camera bearing (standard CV y-down
/// camera frame; the y-up negation happens at the ADR-0011 boundary).
///
/// Convention (matching the proven `lens::fisheye` defish tool and the
/// render-side output fisheye projections): with normalized coordinates
/// `xn = (x − cx)/fx`, `yn = (y − cy)/fy`, the angle from the optical axis is
/// `θ = √(xn² + yn²)` (equidistant: `r_px = f_eq · θ`), so the bearing is
/// `(sin θ / r)·(xn, yn), cos θ`.
///
/// Distortion composition: the SAME radial polynomial form as radtan
/// (`1 + k1·r² + k2·r⁴ + k3·r⁶` + tangential `p1`/`p2`) is applied on the
/// normalized coordinates where `r` is the ANGLE-domain radius (`r = θ` for
/// the undistorted point — the OpenCV `fisheye` convention), reusing
/// [`distort_radtan`]/[`undistort_radtan`] unchanged. With `k = p = 0` this
/// is the pure equidistant mapping. (In pinhole-radtan mode the same
/// polynomial instead acts on the planar radius `x/z`.)
///
/// Pixels outside the image circle (`θ > fov_deg/2`, i.e. beyond the
/// circular/full-frame coverage boundary) return `None`.
pub fn bearing_from_pixel_fisheye(
    p: &LensParams,
    x_px: f64,
    y_px: f64,
) -> Option<nalgebra::Vector3<f64>> {
    if !(p.fx.is_finite() && p.fy.is_finite() && p.fx > 0.0 && p.fy > 0.0) {
        return None;
    }
    if !(x_px.is_finite() && y_px.is_finite()) {
        return None;
    }
    let xd = (x_px - p.cx) / p.fx;
    let yd = (y_px - p.cy) / p.fy;
    // Residual-checked inversion (`None` = no converged preimage — the same
    // contract as the pinhole inverse; the angle-domain radius reaches θ_max
    // ≈ 1.83 rad on a 210° lens, where the fixed-point loop the audit flagged
    // used to return non-converged points silently).
    let (xu, yu) = undistort_radtan(p, xd, yd)?;
    let r = (xu * xu + yu * yu).sqrt();
    let theta_max = p.fisheye.theta_max_rad();
    // The pixel-side coverage boundary is the image circle expressed in
    // normalized units: r(θ_max) under the configured factor (== θ_max for
    // the default equidistant factor, so the historical behavior is
    // bit-identical).
    let r_boundary = p
        .fisheye
        .angle_to_normalized_radius(theta_max)
        .unwrap_or(theta_max);
    if !r.is_finite() || r > r_boundary + 1e-9 {
        return None;
    }
    // Radtan fold guard on the angle-domain undistorted point: the composed
    // polynomial folds past its monotone radius just like the pinhole case
    // (a 210° circle reaches r = θ ≈ 1.83, well past e.g. the k1 = −0.3
    // fold at r ≈ 1.05), and a tangential fold breaks the Jacobian PD test.
    // Pixels in the folded region have no injective preimage and must not
    // produce a bearing.
    if !radtan_undistorted_point_in_domain(p, xu, yu) {
        return None;
    }
    if r <= 1e-12 {
        return Some(nalgebra::Vector3::new(0.0, 0.0, 1.0));
    }
    let theta = p.fisheye.normalized_radius_to_angle(r);
    let (st, ct) = theta.sin_cos();
    let v = nalgebra::Vector3::new(st * xu / r, st * yu / r, ct);
    let n = v.norm();
    (n.is_finite() && n > 0.0).then_some(v / n)
}

/// Camera bearing (standard CV y-down camera frame) → equidistant-fisheye
/// source pixel. Counterpart of [`bearing_from_pixel_fisheye`]: `θ` from the
/// bearing maps back to the normalized radius, the radial/tangential
/// polynomial is re-applied (after the shared radtan fold guard), and
/// bearings outside the image circle (`θ > fov_deg/2`) return `None`. Unlike
/// the pinhole projection this is defined for the full sphere up to `θ_max`
/// (no behind-camera cull — a 210° lens sees past `z = 0`).
pub fn project_bearing_to_pixel_fisheye(
    p: &LensParams,
    b: nalgebra::Vector3<f64>,
) -> Option<(f64, f64)> {
    if !(p.fx.is_finite() && p.fy.is_finite() && p.fx > 0.0 && p.fy > 0.0) {
        return None;
    }
    let norm = b.norm();
    if !(norm.is_finite() && norm > 0.0) {
        return None;
    }
    let d = b / norm;
    let theta = d.z.clamp(-1.0, 1.0).acos();
    let theta_max = p.fisheye.theta_max_rad();
    if !theta.is_finite() || theta > theta_max + 1e-9 {
        return None;
    }
    // Normalized pixel radius under the configured factor; angles outside a
    // non-equidistant factor's injective domain are outside the image circle
    // (== plain θ for the default equidistant factor, so the historical
    // behavior is bit-identical).
    let r = p.fisheye.angle_to_normalized_radius(theta)?;
    let s = (d.x * d.x + d.y * d.y).sqrt();
    let (xu, yu) = if s <= 1e-12 {
        (0.0, 0.0)
    } else {
        (r * d.x / s, r * d.y / s)
    };
    // Radtan fold guard (same contract as the pinhole projection, on the
    // angle-domain radius; the image-circle θ ≤ θ_max cull above is the
    // fisheye's coverage contract, so no distorted-frame disk applies here).
    if !radtan_undistorted_point_in_domain(p, xu, yu) {
        return None;
    }
    let (xd, yd) = distort_radtan(p, xu, yu);
    let u = p.cx + p.fx * xd;
    let v = p.cy + p.fy * yd;
    Some((u, v))
}

/// Model-dispatching counterpart of [`bearing_from_pixel_radtan`]: routes
/// through the equidistant-fisheye mapping when
/// `p.kind == LensModelKind::FisheyeEquidistant`, otherwise the legacy
/// pinhole+radtan path. The ADR-0011 y-up boundary functions
/// (`bearing_from_pixel_yup`, `render::warp::bearing_from_pixel`) call
/// this so every solver/render site is model-aware without threading the
/// kind through each call site.
pub fn bearing_from_pixel(p: &LensParams, x_px: f64, y_px: f64) -> Option<nalgebra::Vector3<f64>> {
    match p.kind {
        LensModelKind::PinholeRadtan => bearing_from_pixel_radtan(p, x_px, y_px),
        LensModelKind::FisheyeEquidistant => bearing_from_pixel_fisheye(p, x_px, y_px),
    }
}

/// Model-dispatching counterpart of [`project_bearing_to_pixel_radtan`]; see
/// [`bearing_from_pixel`].
pub fn project_bearing_to_pixel(p: &LensParams, b: nalgebra::Vector3<f64>) -> Option<(f64, f64)> {
    match p.kind {
        LensModelKind::PinholeRadtan => project_bearing_to_pixel_radtan(p, b),
        LensModelKind::FisheyeEquidistant => project_bearing_to_pixel_fisheye(p, b),
    }
}

/// Source-image pixel → camera bearing in the solver world frame.
///
/// The solver world is **y-up** (matching the panorama render world: canvas
/// row 0 is +90° latitude). Source images are y-down, and the lens model
/// (`lens::bearing_from_pixel`, dispatching on `LensParams.kind` between the
/// pinhole+radtan and equidistant-fisheye mappings) is standard CV in that
/// y-down pixel frame — distortion coefficients are only defined there — so
/// the camera-y axis is negated exactly at this boundary. Before the
/// negation existed the solver world inherited the root camera's y-down
/// convention and every rendered panorama came out vertically flipped while
/// all internal reprojection metrics stayed self-consistent (the flip only
/// becomes visible where solver rotations meet the render canvas).
pub(crate) fn bearing_from_pixel_yup(
    p: &crate::lens::LensParams,
    x_px: f64,
    y_px: f64,
) -> Option<Vector3<f64>> {
    let v = crate::lens::bearing_from_pixel(p, x_px, y_px)?;
    Some(Vector3::new(v.x, -v.y, v.z))
}

/// Camera bearing (solver world, y-up) → source-image pixel. Counterpart of
/// [`bearing_from_pixel_yup`]; the y negation happens before the lens model
/// so distortion keeps its native y-down frame.
pub(crate) fn bearing_to_pixel_yup(
    p: &crate::lens::LensParams,
    b: Vector3<f64>,
) -> Option<(f64, f64)> {
    crate::lens::project_bearing_to_pixel(p, Vector3::new(b.x, -b.y, b.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radtan_distort_undistort_roundtrip_near_center() {
        let p = LensParams {
            fx: 800.0,
            fy: 801.0,
            cx: 320.0,
            cy: 240.0,
            k1: -0.12,
            k2: 0.03,
            k3: 0.0,
            p1: 0.001,
            p2: -0.002,
            ..LensParams::from_image_size_default(1, 1)
        };
        let samples = [(0.0, 0.0), (0.05, -0.02), (0.1, 0.08), (-0.15, 0.12)];
        for (x, y) in samples {
            let (xd, yd) = distort_radtan(&p, x, y);
            let (xu, yu) = undistort_radtan(&p, xd, yd).unwrap();
            assert!((xu - x).abs() < 1e-8, "x drift {x} -> {xu}");
            assert!((yu - y).abs() < 1e-8, "y drift {y} -> {yu}");
        }
    }

    #[test]
    fn bearing_and_project_roundtrip() {
        let p = LensParams::from_image_size_default(640, 480);
        let pts = [(320.0, 240.0), (100.0, 120.0), (500.0, 300.0)];
        for (x, y) in pts {
            let b = bearing_from_pixel_radtan(&p, x, y).unwrap();
            let (u, v) = project_bearing_to_pixel_radtan(&p, b).unwrap();
            assert!((u - x).abs() < 1e-6);
            assert!((v - y).abs() < 1e-6);
        }
    }

    fn fisheye_params(
        w: u32,
        h: u32,
        fov_deg: f64,
        format: crate::lens::FisheyeFormat,
    ) -> LensParams {
        fisheye_params_factor(w, h, fov_deg, format, 0.0)
    }

    fn fisheye_params_factor(
        w: u32,
        h: u32,
        fov_deg: f64,
        format: crate::lens::FisheyeFormat,
        fisheye_factor: f64,
    ) -> LensParams {
        LensParams::from_fisheye_circle(
            w,
            h,
            FisheyeCircleParams {
                format,
                fov_deg,
                fisheye_factor,
            },
        )
    }

    /// Equidistant convention pin: a bearing at angle θ from the optical
    /// axis lands at exactly `f_eq·θ` px from the principal point
    /// (`r = f·θ`), and the dispatcher routes by `kind`.
    #[test]
    fn fisheye_is_equidistant_r_equals_f_theta() {
        let p = fisheye_params(800, 600, 180.0, crate::lens::FisheyeFormat::Circular);
        assert_eq!(p.kind, LensModelKind::FisheyeEquidistant);
        // Circular 3:2 @180°: f_eq = (h/2)/(π/2) = h/π.
        let f_eq = 600.0 / std::f64::consts::PI;
        assert!((p.fx - f_eq).abs() < 1e-9);
        for theta_deg in [0.0f64, 15.0, 45.0, 89.0] {
            let theta = theta_deg.to_radians();
            let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
            let (u, v) = project_bearing_to_pixel(&p, b).unwrap();
            assert!(
                (u - (p.cx + f_eq * theta)).abs() < 1e-6,
                "theta {theta_deg}"
            );
            assert!((v - p.cy).abs() < 1e-9, "theta {theta_deg}");
            let back = bearing_from_pixel(&p, u, v).unwrap();
            let angle = back.z.clamp(-1.0, 1.0).acos();
            assert!((angle - theta).abs() < 1e-9, "theta {theta_deg}");
        }
    }

    /// Full image-circle roundtrip (pixel ↔ bearing) including non-zero
    /// radial/tangential coefficients: the fisheye mode composes the
    /// equidistant base mapping with the SAME polynomial form as radtan,
    /// acting on the angle-domain radius.
    #[test]
    fn fisheye_pixel_bearing_roundtrip_with_distortion() {
        let mut p = fisheye_params(640, 480, 180.0, crate::lens::FisheyeFormat::Circular);
        p.k1 = -0.12;
        p.k2 = 0.03;
        p.p1 = 0.001;
        p.p2 = -0.002;
        let theta_max = p.fisheye.theta_max_rad();
        for i in 0..12 {
            let theta = theta_max * (i as f64 + 0.5) / 12.0;
            let phi = 0.7 * (i as f64);
            let b = nalgebra::Vector3::new(
                theta.sin() * phi.cos(),
                theta.sin() * phi.sin(),
                theta.cos(),
            );
            let (u, v) = project_bearing_to_pixel(&p, b).unwrap();
            let back = bearing_from_pixel(&p, u, v).unwrap();
            let dot = back.dot(&b).clamp(-1.0, 1.0).acos();
            assert!(dot < 1e-6, "i={i} angle err {dot}");
        }
        // Pixels remain pixel-space roundtrips too.
        for (x, y) in [(320.0, 240.0), (400.0, 200.0), (250.0, 300.0)] {
            let b = bearing_from_pixel(&p, x, y).unwrap();
            let (u, v) = project_bearing_to_pixel(&p, b).unwrap();
            assert!((u - x).abs() < 1e-6, "({x},{y}) -> ({u},{v})");
            assert!((v - y).abs() < 1e-6, "({x},{y}) -> ({u},{v})");
        }
    }

    /// Image-circle crop semantics: a circular fisheye at 180° on a 3:2
    /// frame leaves the corners OUTSIDE the circle (rejected on both
    /// boundary directions), while a full-frame fisheye at the same FOV
    /// covers the diagonal (corners valid up to θ_max).
    #[test]
    fn fisheye_image_circle_crop_semantics() {
        let circular = fisheye_params(600, 400, 180.0, crate::lens::FisheyeFormat::Circular);
        let fullframe = fisheye_params(600, 400, 180.0, crate::lens::FisheyeFormat::Fullframe);
        // Corner pixel: on the diagonal, outside the inscribed circle.
        let corner = (599.0, 399.0);
        assert!(bearing_from_pixel(&circular, corner.0, corner.1).is_none());
        // Full-frame covers the diagonal exactly at θ_max: the corner sits
        // ON the circle boundary (half-diagonal = r_circle).
        assert!(bearing_from_pixel(&fullframe, corner.0, corner.1).is_some());
        // Circle centers are identical and valid in both.
        assert!(bearing_from_pixel(&circular, 300.0, 200.0).is_some());

        // Projection side: a 95°-off-axis bearing is outside a 180° circle.
        let theta = 95.0f64.to_radians();
        let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
        assert!(project_bearing_to_pixel(&circular, b).is_none());
        assert!(project_bearing_to_pixel(&fullframe, b).is_none());
        // An 85° bearing is inside both.
        let theta = 85.0f64.to_radians();
        let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
        assert!(project_bearing_to_pixel(&circular, b).is_some());
        assert!(project_bearing_to_pixel(&fullframe, b).is_some());
        // Beyond 180° (Laowa 210° parity): 100° is valid for a 210° lens.
        let wide = fisheye_params(600, 400, 210.0, crate::lens::FisheyeFormat::Circular);
        let theta = 100.0f64.to_radians();
        let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
        assert!(project_bearing_to_pixel(&wide, b).is_some());
    }

    /// Serde legacy pin: JSON without `kind`/`fisheye` loads as the legacy
    /// pinhole+radtan model, and legacy lens params serialize WITHOUT the
    /// new fields (byte-identical project/DB JSON).
    #[test]
    fn lens_params_serde_legacy_defaults_and_omission() {
        let legacy_json = r#"{"fx":800.0,"fy":800.0,"cx":319.5,"cy":239.5,"k1":0.0,"k2":0.0,"k3":0.0,"p1":0.0,"p2":0.0}"#;
        let p: LensParams = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(p.kind, LensModelKind::PinholeRadtan);
        assert_eq!(p.fisheye, FisheyeCircleParams::default());

        let serialized = serde_json::to_string(&p).unwrap();
        assert_eq!(serialized, legacy_json);

        // A fisheye lens carries both fields explicitly.
        let f = fisheye_params(600, 400, 210.0, crate::lens::FisheyeFormat::Fullframe);
        let fs = serde_json::to_string(&f).unwrap();
        assert!(fs.contains(r#""kind":"FisheyeEquidistant""#), "{fs}");
        assert!(fs.contains(r#""format":"Fullframe""#), "{fs}");
        assert!(fs.contains(r#""fov_deg":210.0"#), "{fs}");
        let fr: LensParams = serde_json::from_str(&fs).unwrap();
        assert_eq!(fr, f);
    }

    /// Focal derivation conventions: circular = inscribed circle,
    /// full-frame = sensor diagonal; `f_eq = r_circle / θ_max`.
    #[test]
    fn fisheye_circle_derivation_conventions() {
        let circular = FisheyeCircleParams {
            format: crate::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        };
        let fullframe = FisheyeCircleParams {
            format: crate::lens::FisheyeFormat::Fullframe,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        };
        assert!((circular.circle_radius_px(600, 400) - 200.0).abs() < 1e-9);
        assert!(
            (fullframe.circle_radius_px(600, 400) - (300.0f64 * 300.0 + 200.0 * 200.0).sqrt())
                .abs()
                < 1e-9
        );
        assert!(
            (circular.equidistant_focal_px(600, 400) - 200.0 / std::f64::consts::FRAC_PI_2).abs()
                < 1e-9
        );
        assert!((circular.theta_max_rad() - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    /// Fisheye-factor morph: t = 0 is the equidistant mapping bit-identically, t = +1
    /// is rectilinear (`r = tan θ`), t = −1 is orthographic (`r = sin θ`),
    /// and every factor in between round-trips pixel ↔ bearing.
    #[test]
    fn fisheye_factor_morph_limits_and_roundtrip() {
        // t = 0 must reproduce the historical equidistant model exactly
        // (both the derived focal and every projected pixel).
        let equidistant = fisheye_params(600, 400, 120.0, crate::lens::FisheyeFormat::Circular);
        let zero =
            fisheye_params_factor(600, 400, 120.0, crate::lens::FisheyeFormat::Circular, 0.0);
        assert_eq!(equidistant.fx, zero.fx);
        assert!(equidistant.fisheye.is_equidistant_factor());
        for theta_deg in [0.0f64, 10.0, 30.0, 55.0] {
            let theta = theta_deg.to_radians();
            let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
            let (u0, v0) = project_bearing_to_pixel(&equidistant, b).unwrap();
            let (uz, vz) = project_bearing_to_pixel(&zero, b).unwrap();
            assert_eq!(u0, uz, "t=0 must be bit-identical (theta {theta_deg})");
            assert_eq!(v0, vz, "t=0 must be bit-identical (theta {theta_deg})");
        }

        // t = +1 (rectilinear): r(θ) = tan θ, so the pixel lands at
        // cx + f·tan θ; f was derived so r(θ_max) hits the circle.
        let rect = fisheye_params_factor(600, 400, 90.0, crate::lens::FisheyeFormat::Circular, 1.0);
        let theta = 30.0f64.to_radians();
        let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
        let (u, v) = project_bearing_to_pixel(&rect, b).unwrap();
        assert!((u - (rect.cx + rect.fx * theta.tan())).abs() < 1e-9, "{u}");
        assert!((v - rect.cy).abs() < 1e-9);

        // t = −1 (orthographic): r(θ) = sin θ.
        let ortho =
            fisheye_params_factor(600, 400, 180.0, crate::lens::FisheyeFormat::Circular, -1.0);
        let theta = 40.0f64.to_radians();
        let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
        let (u, v) = project_bearing_to_pixel(&ortho, b).unwrap();
        assert!(
            (u - (ortho.cx + ortho.fx * theta.sin())).abs() < 1e-9,
            "{u}"
        );
        assert!((v - ortho.cy).abs() < 1e-9);

        // Mid morph (0 < t < 1): r(θ) = tan(θ·t)/t.
        let mid = fisheye_params_factor(600, 400, 120.0, crate::lens::FisheyeFormat::Circular, 0.5);
        let theta = 45.0f64.to_radians();
        let b = nalgebra::Vector3::new(theta.sin(), 0.0, theta.cos());
        let (u, _v) = project_bearing_to_pixel(&mid, b).unwrap();
        let r_expected = (theta * 0.5).tan() / 0.5;
        assert!((u - (mid.cx + mid.fx * r_expected)).abs() < 1e-9, "{u}");

        // Full-circle roundtrips across the whole factor range, sampling
        // angles inside the injective domain of each factor.
        for t in [-1.0f64, -0.6, -0.2, 0.0, 0.35, 0.8, 1.0] {
            let p = fisheye_params_factor(600, 400, 90.0, crate::lens::FisheyeFormat::Circular, t);
            let theta_max = p.fisheye.theta_max_rad();
            for i in 0..8u32 {
                let theta = theta_max * (f64::from(i) + 0.5) / 8.0;
                let phi = 0.9 * f64::from(i);
                let b = nalgebra::Vector3::new(
                    theta.sin() * phi.cos(),
                    theta.sin() * phi.sin(),
                    theta.cos(),
                );
                let (u, v) = project_bearing_to_pixel(&p, b)
                    .unwrap_or_else(|| panic!("t={t} theta={theta} must be covered"));
                let back = bearing_from_pixel(&p, u, v).unwrap();
                // Chord length, not `acos`: near zero `acos` turns one rounding
                // step of the dot product into an error of 1.5e-8.
                let err = (back - b).norm();
                assert!(err < 1e-9, "t={t} i={i} angular err {err}");
            }
        }
    }

    /// Beyond a non-equidistant factor's injective domain (`θ·|t| ≥ 90°`)
    /// the mapping is undefined: projection reports the angle as outside
    /// the coverage boundary and validation rejects the params outright.
    #[test]
    fn fisheye_factor_injective_domain_and_validation() {
        // fov 90°, t = 1: θ_max = 45°, injective limit 90° — valid.
        FisheyeCircleParams {
            format: crate::lens::FisheyeFormat::Circular,
            fov_deg: 90.0,
            fisheye_factor: 1.0,
        }
        .validate()
        .unwrap();
        // fov 200°, t = 1: θ_max = 100° ≥ 90° — beyond the asymptote.
        let err = FisheyeCircleParams {
            format: crate::lens::FisheyeFormat::Circular,
            fov_deg: 200.0,
            fisheye_factor: 1.0,
        }
        .validate()
        .unwrap_err();
        assert!(format!("{err:#}").contains("maximum field of view"));
        // Out-of-range and non-finite factors are rejected.
        for bad in [1.5, -1.01, f64::NAN] {
            assert!(FisheyeCircleParams {
                format: crate::lens::FisheyeFormat::Circular,
                fov_deg: 180.0,
                fisheye_factor: bad,
            }
            .validate()
            .is_err());
        }
        // The orthographic family stops mapping past θ = 90°.
        let ortho = FisheyeCircleParams {
            format: crate::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: -1.0,
        };
        assert!(ortho.angle_to_normalized_radius(2.0).is_none());
        assert!(ortho.angle_to_normalized_radius(1.0).is_some());
        assert_eq!(
            ortho.normalized_radius_to_angle(1.5),
            std::f64::consts::FRAC_PI_2
        );
    }

    /// Serde contract: the factor is omitted while equidistant (legacy JSON
    /// stays byte-identical) and round-trips when set.
    #[test]
    fn fisheye_factor_serde_omission_and_roundtrip() {
        let equidistant = fisheye_params(600, 400, 180.0, crate::lens::FisheyeFormat::Circular);
        let serialized = serde_json::to_string(&equidistant).unwrap();
        assert!(!serialized.contains("fisheye_factor"), "{serialized}");

        let morph =
            fisheye_params_factor(600, 400, 120.0, crate::lens::FisheyeFormat::Fullframe, -0.5);
        let serialized = serde_json::to_string(&morph).unwrap();
        assert!(
            serialized.contains(r#""fisheye_factor":-0.5"#),
            "{serialized}"
        );
        let parsed: LensParams = serde_json::from_str(&serialized).unwrap();
        assert_eq!(parsed, morph);
    }

    // ------------------------------------------------------------------
    // Radtan valid-domain guard: independent geometric expectations.
    // Every expectation below is derived from the analytic formulas in the
    // module-level guard notes or an independent numeric scan — NOT from
    // distort/undistort round-trips and NOT from CPU/GPU agreement.
    // ------------------------------------------------------------------

    /// 640x480 with the default derivation focal (0.8 * max(w, h) = 512):
    /// the audit's reference geometry. Fold facts for k1 = -0.3 (k2 = k3 =
    /// p = 0), t = r²: monotone factor `1 − 0.9·t` crosses zero at
    /// t = 10/9 → r_fold = √(10/9) ≈ 1.0541 (46.55° off-axis); D = 1 − 0.3t
    /// crosses zero at t = 10/3 → r ≈ 1.8257 (61.31°, the mirror flip); the
    /// distorted radius peaks at r_d = r_fold·D = 0.7027.
    fn barrel_lens() -> LensParams {
        let mut p = LensParams::from_image_size_default(640, 480);
        p.k1 = -0.3;
        p
    }

    fn bearing_at(theta_deg: f64) -> nalgebra::Vector3<f64> {
        let t = theta_deg.to_radians();
        nalgebra::Vector3::new(t.sin(), 0.0, t.cos())
    }

    /// Center and in-frame bearings project; bearings at and beyond the
    /// analytic fold (46.55°) and the D=0 mirror flip (61.31°) return None.
    #[test]
    fn radtan_fold_guard_barrel_center_edges_and_fold() {
        let p = barrel_lens();
        // Center must project exactly at the principal point.
        let (u, v) = project_bearing_to_pixel_radtan(&p, bearing_at(0.0)).unwrap();
        assert!((u - p.cx).abs() < 1e-9 && (v - p.cy).abs() < 1e-9);

        // 30°: t = tan²30° = 1/3, D = 0.9, r_d = tan30·0.9 = 0.51962 —
        // an in-frame mid-edge sample with a hand-derived pixel.
        let (u, v) = project_bearing_to_pixel_radtan(&p, bearing_at(30.0)).unwrap();
        let rd30 = 30f64.to_radians().tan() * 0.9;
        assert!((u - (p.cx + p.fx * rd30)).abs() < 1e-9, "{u}");
        assert!((v - p.cy).abs() < 1e-9, "{v}");

        // 44° stays on the monotone branch (t = 0.9326 < 10/9) and inside
        // the practical frame disk: must project.
        assert!(project_bearing_to_pixel_radtan(&p, bearing_at(44.0)).is_some());

        // 47° is past the monotone fold (t = 1.1500 > 10/9): the audit's
        // mirrored-ghost band must be rejected.
        assert!(
            project_bearing_to_pixel_radtan(&p, bearing_at(47.0)).is_none(),
            "folded bearing must not project"
        );
        // 60° (inside the ghost band) and 70° (past D = 0, the mirrored
        // flip at 61.31°) must both be rejected.
        for theta in [60.0, 70.0] {
            assert!(
                project_bearing_to_pixel_radtan(&p, bearing_at(theta)).is_none(),
                "{theta}° must be rejected"
            );
        }
    }

    /// Independent numeric oracle: the valid-domain boundary equals the
    /// largest undistorted radius where the radial map r·D(r²) is still
    /// strictly increasing (found by a fine forward scan, no analytic
    /// cubic solving involved). Bearings just below it project, just above
    /// it are rejected — for a mixed-sign k set where the fold is not
    /// hand-obvious (the strong fixture lens).
    #[test]
    fn radtan_fold_guard_matches_numeric_monotonicity_scan() {
        let mut p = LensParams::from_image_size_default(640, 480);
        p.k1 = -0.45;
        p.k2 = 0.21;
        p.k3 = -0.05;
        p.fx = 512.0;
        p.fy = 512.0;

        // Scan r_d(r) and find the first backwards step (the fold).
        let mut fold_r = f64::INFINITY;
        let mut prev = 0.0f64;
        let mut r = 1e-4f64;
        while r < 4.0 {
            let t = r * r;
            let d = 1.0 + p.k1 * t + p.k2 * t * t + p.k3 * t * t * t;
            let rd = r * d;
            if rd < prev {
                fold_r = r;
                break;
            }
            prev = rd;
            r += 1e-5;
        }
        assert!(fold_r.is_finite(), "fixture lens must fold");
        let theta_fold = fold_r.atan().to_degrees();

        let below = bearing_at(theta_fold * 0.98);
        let above = bearing_at((theta_fold * 1.02).min(89.0));
        assert!(
            project_bearing_to_pixel_radtan(&p, below).is_some(),
            "theta {theta_fold:.3}° -2% must stay in domain"
        );
        assert!(
            project_bearing_to_pixel_radtan(&p, above).is_none(),
            "theta {theta_fold:.3}° +2% must be rejected"
        );
    }

    /// Pure tangential distortion (k = 0) still needs the guard: the
    /// Jacobian of `2p1·xy + p2·(3x²+y²)`-style tangential terms loses
    /// positive definiteness at large radii. Expectations computed from the
    /// hand-expanded Jacobian in the test.
    #[test]
    fn radtan_pure_tangential_jacobian_guard() {
        let mut p = LensParams::from_image_size_default(640, 480);
        p.p1 = 0.25;
        p.p2 = -0.25;

        // Independent Jacobian evaluation at (0.3, 0.3):
        // J11 = 1 + 2p1·y + 6p2·x = 0.7, J22 = 1 + 6p1·y + 2p2·x = 1.3,
        // J12 = 2p1·x + 2p2·y = 0 → det = 0.91 > 0: inside the domain.
        let j11 = 1.0 + 2.0 * p.p1 * 0.3 + 6.0 * p.p2 * 0.3;
        let j22 = 1.0 + 6.0 * p.p1 * 0.3 + 2.0 * p.p2 * 0.3;
        let j12 = 2.0 * p.p1 * 0.3 + 2.0 * p.p2 * 0.3;
        assert!((j11 * j22 - j12 * j12) > 0.0 && j11 > 0.0 && j22 > 0.0);
        let b = nalgebra::Vector3::new(0.3, 0.3, 1.0);
        let (u, v) = project_bearing_to_pixel_radtan(&p, b).unwrap();
        // Landing: tangential-only distortion of (0.3, 0.3), r² = 0.18:
        // tx = 2p1·xy + p2·(r²+2x²) = 0.045 − 0.09 = −0.045,
        // ty = p1·(r²+2y²) + 2p2·xy = 0.09 − 0.045 = 0.045.
        assert!((u - (p.cx + p.fx * 0.255)).abs() < 1e-9, "{u}");
        assert!((v - (p.cy + p.fy * 0.345)).abs() < 1e-9, "{v}");

        // At (1.2, 1.2): J11 = 1 + 0.6 − 1.8 = −0.2 < 0 — not positive
        // definite (a tangential fold), must be rejected even though the
        // radial factors are identically 1.
        let j11_far = 1.0 + 2.0 * p.p1 * 1.2 + 6.0 * p.p2 * 1.2;
        assert!(j11_far < 0.0);
        let b_far = nalgebra::Vector3::new(1.2, 1.2, 1.0);
        assert!(
            project_bearing_to_pixel_radtan(&p, b_far).is_none(),
            "tangential fold must be rejected"
        );
    }

    /// Pincushion (k1 = +0.3): the radial polynomial is monotone for all
    /// r (both factors are positive polynomials with no positive root), so
    /// every legitimately framed ray must still project — including the
    /// exact corner preimages, found here by an independent 1D bisection
    /// of `r·(1 + 0.3·r²) = corner_radius`.
    #[test]
    fn radtan_pincushion_preserves_calibrated_fov() {
        let mut p = LensParams::from_image_size_default(640, 480);
        p.k1 = 0.3;
        let corner_r = (p.cx / p.fx).hypot(p.cy / p.fy);

        // Independent bisection for the corner preimage radius.
        let mut lo = 0.0f64;
        let mut hi = corner_r;
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            let rd = mid * (1.0 + 0.3 * mid * mid);
            if rd < corner_r {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let r_corner_preimage = 0.5 * (lo + hi);

        // Every ray whose undistorted radius is within the corner preimage
        // is legitimate FOV: none may be rejected.
        let dirs = [
            (1.0, 0.0),
            (-1.0, 0.0),
            (0.0, 1.0),
            (0.0, -1.0),
            (0.8, 0.6),
            (-0.6, 0.8),
        ];
        for steps in [1u32, 4, 16] {
            for i in 0..steps {
                let r = r_corner_preimage * (i as f64 + 1.0) / steps as f64;
                for &(dx, dy) in &dirs {
                    let b = nalgebra::Vector3::new(r * dx, r * dy, 1.0);
                    assert!(
                        project_bearing_to_pixel_radtan(&p, b).is_some(),
                        "pincushion ray r={r} dir=({dx},{dy}) must project"
                    );
                }
            }
        }
        // Beyond the corner preimage (outside any legitimate frame) the
        // distorted landing leaves the practical disk and is rejected.
        let b_out = nalgebra::Vector3::new(r_corner_preimage * 1.05, 0.0, 1.0);
        assert!(project_bearing_to_pixel_radtan(&p, b_out).is_none());
    }

    /// Inverse policy: a pixel on the folded sheet must invert to the
    /// monotone-branch bearing only, and a pixel in the dead zone beyond
    /// the distorted fold peak (r_d > 0.7027 for the barrel lens — no
    /// preimage exists) must return None instead of a guessed bearing.
    #[test]
    fn radtan_inverse_monotone_branch_and_dead_zone() {
        let p = barrel_lens();
        let r_fold = (10.0f64 / 9.0).sqrt();
        let rd_peak = r_fold * (1.0 - 0.3 * r_fold * r_fold);

        // Dual-sheet pixel at distorted radius 0.65 (< rd_peak): the
        // preimages are r ≈ 0.812 (39.1°) on the monotone branch and
        // r ≈ 1.27 (51.8°) on the folded branch. The inverse must return
        // the monotone one — independent bound: angle < atan(r_fold).
        let x_px = p.cx + p.fx * 0.65;
        let b = bearing_from_pixel_radtan(&p, x_px, p.cy).unwrap();
        let planar_radius = (b.x / b.z).hypot(b.y / b.z);
        assert!(
            planar_radius < r_fold,
            "inverse gave folded-sheet radius {planar_radius} (fold {r_fold})"
        );
        assert!(b.z / 1.0 > (46.545f64.to_radians()).cos() - 1e-6);

        // Dead zone: distorted radius 0.75 > rd_peak has NO preimage.
        assert!(rd_peak < 0.75);
        let x_dead = p.cx + p.fx * 0.75;
        assert!(
            bearing_from_pixel_radtan(&p, x_dead, p.cy).is_none(),
            "dead-zone pixel must not invent a bearing"
        );
    }

    /// `undistort_radtan` convergence contract: exact for k = p = 0,
    /// residual-verified for moderate distortion, and `None` (never a
    /// silent non-converged point) when no preimage exists.
    #[test]
    fn undistort_radtan_residual_checked() {
        let p0 = LensParams::from_image_size_default(640, 480);
        let (x, y) = undistort_radtan(&p0, 0.3, -0.7).unwrap();
        assert_eq!(x, 0.3);
        assert_eq!(y, -0.7);

        let mut pm = LensParams::from_image_size_default(640, 480);
        pm.k1 = -0.12;
        pm.k2 = 0.03;
        pm.p1 = 0.001;
        pm.p2 = -0.002;
        let (xu, yu) = undistort_radtan(&pm, 0.45, -0.35).unwrap();
        let (xe, ye) = distort_radtan(&pm, xu, yu);
        let residual = ((xe - 0.45).powi(2) + (ye - -0.35).powi(2)).sqrt();
        assert!(residual < 1e-10, "residual {residual}");

        // No preimage: the barrel fold peak is r_d = 0.7027 < 0.75.
        let pb = barrel_lens();
        assert!(undistort_radtan(&pb, 0.75, 0.0).is_none());
        assert!(undistort_radtan(&pb, 0.75, 0.0).is_none());
        // Non-finite input never returns a value.
        assert!(undistort_radtan(&pb, f64::NAN, 0.0).is_none());
    }

    /// Fisheye forward fold guard on the ANGLE-domain radius: a 210°
    /// circular lens reaches r = θ ≈ 1.83, well past the k1 = −0.3 fold at
    /// r = √(10/9) ≈ 1.054 — bearings between ≈48.4° and ≈61.3° fold back
    /// into the circle and must be rejected, while the same lens without
    /// distortion keeps them (pure equidistant is monotone everywhere).
    #[test]
    fn fisheye_fold_guard_on_angle_domain() {
        let mut wide = fisheye_params(600, 400, 210.0, crate::lens::FisheyeFormat::Circular);
        assert!((wide.fx - 200.0 / 1.8326).abs() < 1e-2);
        wide.k1 = -0.3;

        // 50°: r = 0.8727, monotone factor 1 − 0.9·0.7616 = 0.315 > 0.
        let theta_ok = 50.0f64.to_radians();
        let b_ok = nalgebra::Vector3::new(theta_ok.sin(), 0.0, theta_ok.cos());
        let (u, v) = project_bearing_to_pixel_fisheye(&wide, b_ok).unwrap();
        let rd = theta_ok * (1.0 - 0.3 * theta_ok * theta_ok);
        assert!((u - (wide.cx + wide.fx * rd)).abs() < 1e-9, "{u}");
        assert!((v - wide.cy).abs() < 1e-9);

        // 80°: r = 1.396 past the fold — rejected.
        let theta_folded = 80.0f64.to_radians();
        let b_folded = nalgebra::Vector3::new(theta_folded.sin(), 0.0, theta_folded.cos());
        assert!(project_bearing_to_pixel_fisheye(&wide, b_folded).is_none());
        // 100°: D is still positive (0.086) but the monotone factor is
        // deeply negative — the fold guard, not the flip, catches it.
        let theta_far = 100.0f64.to_radians();
        let b_far = nalgebra::Vector3::new(theta_far.sin(), 0.0, theta_far.cos());
        assert!(project_bearing_to_pixel_fisheye(&wide, b_far).is_none());

        // The same 210° lens without distortion is monotone everywhere:
        // 100° stays legal (the audit-era behavior for clean fisheyes).
        let clean = fisheye_params(600, 400, 210.0, crate::lens::FisheyeFormat::Circular);
        assert!(project_bearing_to_pixel_fisheye(&clean, b_far).is_some());
    }

    /// Fisheye inverse: the residual-checked Newton returns None for a
    /// pixel whose angle-domain distorted radius lies beyond the fold peak
    /// (no preimage) instead of a silently non-converged point.
    #[test]
    fn fisheye_inverse_rejects_no_preimage_pixels() {
        let mut wide = fisheye_params(600, 400, 210.0, crate::lens::FisheyeFormat::Circular);
        wide.k1 = -0.3;
        let rd_peak = (10.0f64 / 9.0).sqrt() * (1.0 - 0.3 * 10.0 / 9.0);
        assert!(rd_peak < 0.75);
        let x_px = wide.cx + wide.fx * 0.75;
        assert!(bearing_from_pixel_fisheye(&wide, x_px, wide.cy).is_none());
        // Inside the domain the inverse still resolves.
        let x_ok = wide.cx + wide.fx * 0.4;
        assert!(bearing_from_pixel_fisheye(&wide, x_ok, wide.cy).is_some());
    }

    /// Helper-math pins: the two radial Jacobian factors and their fold
    /// radii for the canonical barrel lens, plus the practical-frame disk.
    #[test]
    fn radtan_domain_helper_math() {
        let (d, dmono) = radtan_radial_jacobian_factors(-0.3, 0.0, 0.0, 10.0 / 9.0);
        assert!((d - 2.0 / 3.0).abs() < 1e-12, "D at fold {d}");
        assert!(dmono.abs() < 1e-9, "monotone factor at fold {dmono}");

        let p = barrel_lens();
        // Jacobian of the pure radial barrel map is diagonal: det = D·(D +
        // 2tD') = (1−0.3t)(1−0.9t); at t = 1 the entries are (0.7, ·, ·,
        // 0.7·0.1).
        let (j11, j12, j22, det) = radtan_jacobian_terms(&p, 1.0, 0.0);
        assert!((j11 - 0.1).abs() < 1e-12, "{j11}");
        assert!((j22 - 0.7).abs() < 1e-12, "{j22}");
        assert_eq!(j12, 0.0);
        assert!((det - 0.07).abs() < 1e-12, "{det}");

        // Practical frame: (cx/fx)² + (cy/fy)² times (1 + 0.02)².
        let expected = (p.cx / p.fx).powi(2) + (p.cy / p.fy).powi(2);
        let limit = radtan_frame_practical_radius_sq(p.fx, p.fy, p.cx, p.cy);
        assert!((limit - expected * 1.02 * 1.02).abs() < 1e-12);
        assert!(
            (limit - radtan_frame_corner_radius_sq(p.fx, p.fy, p.cx, p.cy) * 1.02 * 1.02).abs()
                < 1e-12
        );
    }
}
