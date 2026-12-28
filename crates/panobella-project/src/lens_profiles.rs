use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

/// Lens profile schema used by Panobella projects and exchange files.
///
/// This is intentionally independent from `panobella_core::lens::LensGroup` so projects can
/// manage reusable assets without impacting the core render/BA structs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensProfileV1 {
    pub version: u32, // = 1
    pub id: String,
    pub name: String,

    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,

    #[serde(default)]
    pub tags: Vec<String>,

    #[serde(default)]
    pub source: LensProfileSourceV1,

    pub kind: panobella_core::lens::LensModelKind,
    pub params: panobella_core::lens::LensParams,

    #[serde(default)]
    pub locks: panobella_core::lens::LensLocks,
    #[serde(default)]
    pub priors: panobella_core::lens::LensPriors,

    /// Optional rolling shutter defaults.
    #[serde(default)]
    pub rolling_shutter: Option<panobella_core::lens::RollingShutterParamsV1>,

    #[serde(default)]
    pub vignetting: Option<panobella_core::photometric::vignetting::VignettingParams>,
    #[serde(default)]
    pub chromatic_aberration: Option<panobella_core::color::ChromaticAberrationParams>,
}

impl LensProfileV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!(
                "unsupported lens profile version {} (this build supports v1; downgrades are not supported)",
                self.version
            );
        }
        if self.id.trim().is_empty() {
            anyhow::bail!("lens profile id must be non-empty");
        }
        if self.name.trim().is_empty() {
            anyhow::bail!("lens profile name must be non-empty");
        }
        if !(self.params.fx.is_finite()
            && self.params.fy.is_finite()
            && self.params.fx > 0.0
            && self.params.fy > 0.0)
        {
            anyhow::bail!("lens profile params fx/fy must be finite and > 0");
        }
        if !(self.params.cx.is_finite() && self.params.cy.is_finite()) {
            anyhow::bail!("lens profile params cx/cy must be finite");
        }
        if !(self.params.k1.is_finite()
            && self.params.k2.is_finite()
            && self.params.k3.is_finite()
            && self.params.p1.is_finite()
            && self.params.p2.is_finite())
        {
            anyhow::bail!("lens profile distortion parameters must be finite");
        }
        self.params.fisheye.validate()?;
        if let Some(v) = self.vignetting {
            if !(v.b1.is_finite() && v.b2.is_finite() && v.b3.is_finite()) {
                anyhow::bail!("lens profile vignetting coefficients must be finite");
            }
        }
        if let Some(ca) = self.chromatic_aberration {
            if !(ca.s_r.is_finite() && ca.s_b.is_finite()) {
                anyhow::bail!("lens profile CA parameters must be finite");
            }
        }
        if let Some(rs) = self.rolling_shutter {
            if !(rs.yaw_rad.is_finite() && rs.pitch_rad.is_finite() && rs.roll_rad.is_finite()) {
                anyhow::bail!("lens profile rolling shutter parameters must be finite");
            }
            // Guardrails: keep defaults in a conservative range.
            let max = 0.5f64;
            if rs.yaw_rad.abs() > max || rs.pitch_rad.abs() > max || rs.roll_rad.abs() > max {
                anyhow::bail!(
                    "lens profile rolling shutter parameters must be within +/-{max} rad"
                );
            }
        }
        Ok(())
    }

    /// Hash of fields that affect renders (intrinsics + photometric).
    ///
    /// Metadata such as `name`, timestamps, tags, and `source` are intentionally excluded.
    pub fn payload_hash(&self) -> anyhow::Result<String> {
        #[derive(Serialize)]
        struct Payload<'a> {
            kind: panobella_core::lens::LensModelKind,
            params: &'a panobella_core::lens::LensParams,
            locks: &'a panobella_core::lens::LensLocks,
            priors: &'a panobella_core::lens::LensPriors,
            rolling_shutter: &'a Option<panobella_core::lens::RollingShutterParamsV1>,
            vignetting: &'a Option<panobella_core::photometric::vignetting::VignettingParams>,
            chromatic_aberration: &'a Option<panobella_core::color::ChromaticAberrationParams>,
        }
        let p = Payload {
            kind: self.kind,
            params: &self.params,
            locks: &self.locks,
            priors: &self.priors,
            rolling_shutter: &self.rolling_shutter,
            vignetting: &self.vignetting,
            chromatic_aberration: &self.chromatic_aberration,
        };
        let bytes = serde_json::to_vec(&p).context("serialize lens profile payload")?;
        let mut h = sha2::Sha256::new();
        h.update(&bytes);
        Ok(hex::encode(h.finalize()))
    }
}

fn strip_source_paths_for_exchange(mut profile: LensProfileV1) -> LensProfileV1 {
    match &mut profile.source {
        LensProfileSourceV1::Manual => {}
        LensProfileSourceV1::OpenCv { path } => {
            *path = None;
        }
        LensProfileSourceV1::PanobellaExchange { path } => {
            *path = None;
        }
    }
    profile
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
#[derive(Default)]
pub enum LensProfileSourceV1 {
    /// Manually created in-app.
    #[default]
    Manual,
    /// Imported from an OpenCV calibration file.
    OpenCv { path: Option<PathBuf> },
    /// Imported from a file in the Panobella exchange schema.
    // kept: part of stored fingerprints and of saved lens databases.
    #[serde(rename = "aura_exchange")]
    PanobellaExchange { path: Option<PathBuf> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LensGroupProfileBindingV1 {
    pub profile_id: String,
    #[serde(default)]
    pub locked: bool,
    /// Hash of the last applied profile payload.
    #[serde(default)]
    pub applied_payload_hash: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LensProfileSyncStatus {
    Unchanged,
    Applied,
    MissingProfile,
    MissingLensGroup,
}

#[derive(Debug, Clone, Copy)]
pub struct ApplyLensProfileOptions {
    pub apply_intrinsics: bool,
    pub apply_locks_and_priors: bool,
    pub apply_photometric: bool,
}

impl Default for ApplyLensProfileOptions {
    fn default() -> Self {
        Self {
            apply_intrinsics: true,
            apply_locks_and_priors: true,
            apply_photometric: true,
        }
    }
}

pub fn apply_profile_to_lens_group(
    group: &mut panobella_core::lens::LensGroup,
    profile: &LensProfileV1,
    opts: ApplyLensProfileOptions,
) {
    if opts.apply_intrinsics {
        group.kind = profile.kind;
        group.params = profile.params;
        group.rolling_shutter = profile.rolling_shutter;
    }
    if opts.apply_locks_and_priors {
        group.locks = profile.locks;
        group.priors = profile.priors;
    }
    if opts.apply_photometric {
        group.vignetting = profile.vignetting;
        group.chromatic_aberration = profile.chromatic_aberration;
    }
}

pub fn make_profile_from_lens_group(
    group: &panobella_core::lens::LensGroup,
    id: String,
    name: String,
) -> LensProfileV1 {
    LensProfileV1 {
        version: 1,
        id,
        name,
        created_at: None,
        updated_at: None,
        tags: Vec::new(),
        source: LensProfileSourceV1::Manual,
        kind: group.kind,
        params: group.params,
        locks: group.locks,
        priors: group.priors,
        rolling_shutter: group.rolling_shutter,
        vignetting: group.vignetting,
        chromatic_aberration: group.chromatic_aberration,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensProfileExchangeFileV1 {
    pub version: u32, // = 1
    pub profile: LensProfileV1,
}

// Legacy exchange schema used only for migration testing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensProfileExchangeFileV0 {
    #[serde(default)]
    pub version: u32, // = 0 (or missing)
    pub id: String,
    pub name: String,
    pub kind: panobella_core::lens::LensModelKind,
    pub params: panobella_core::lens::LensParams,
    #[serde(default)]
    pub vignetting: Option<panobella_core::photometric::vignetting::VignettingParams>,
    #[serde(default)]
    pub chromatic_aberration: Option<panobella_core::color::ChromaticAberrationParams>,
}

impl LensProfileExchangeFileV0 {
    pub fn migrate_to_v1(self) -> LensProfileExchangeFileV1 {
        LensProfileExchangeFileV1 {
            version: 1,
            profile: LensProfileV1 {
                version: 1,
                id: self.id,
                name: self.name,
                created_at: None,
                updated_at: None,
                tags: Vec::new(),
                source: LensProfileSourceV1::PanobellaExchange { path: None },
                kind: self.kind,
                params: self.params,
                locks: panobella_core::lens::LensLocks::default(),
                priors: panobella_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: self.vignetting,
                chromatic_aberration: self.chromatic_aberration,
            },
        }
    }
}

pub fn load_exchange_profile_json(path: &Path) -> anyhow::Result<LensProfileV1> {
    let bytes =
        std::fs::read(path).with_context(|| format!("read lens profile {}", path.display()))?;
    let v: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse lens profile {}", path.display()))?;
    let ver = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0);
    let p = match ver {
        0 => {
            let f0: LensProfileExchangeFileV0 = serde_json::from_value(v)
                .with_context(|| format!("parse lens profile exchange v0 {}", path.display()))?;
            f0.migrate_to_v1().profile
        }
        1 => {
            let f1: LensProfileExchangeFileV1 = serde_json::from_value(v)
                .with_context(|| format!("parse lens profile exchange v1 {}", path.display()))?;
            f1.profile
        }
        other => anyhow::bail!("unsupported lens profile exchange version {other}"),
    };
    p.validate_basic()?;
    Ok(p)
}

pub fn save_exchange_profile_json(profile: &LensProfileV1, path: &Path) -> anyhow::Result<()> {
    profile.validate_basic()?;
    // Exchange files are designed for sharing; do not leak local filesystem paths.
    let sanitized = strip_source_paths_for_exchange(profile.clone());
    let f = LensProfileExchangeFileV1 {
        version: 1,
        profile: sanitized,
    };
    let bytes = serde_json::to_vec_pretty(&f).context("serialize lens profile")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::write(path, bytes).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpenCvCalibrationJsonV1 {
    #[serde(alias = "camera_matrix", alias = "K")]
    pub camera_matrix: [[f64; 3]; 3],
    #[serde(alias = "dist_coeffs", alias = "D")]
    pub dist_coeffs: Vec<f64>,
}

pub fn import_profile_from_opencv_json(
    bytes: &[u8],
    id: String,
    name: String,
    source_path: Option<PathBuf>,
) -> anyhow::Result<LensProfileV1> {
    let c: OpenCvCalibrationJsonV1 =
        serde_json::from_slice(bytes).context("parse OpenCV calibration JSON")?;
    if c.camera_matrix[2][2].abs() < 1e-12 {
        anyhow::bail!("invalid OpenCV camera_matrix: bottom-right must be non-zero");
    }
    let fx = c.camera_matrix[0][0];
    let fy = c.camera_matrix[1][1];
    let cx = c.camera_matrix[0][2];
    let cy = c.camera_matrix[1][2];
    if !(fx.is_finite() && fy.is_finite() && fx > 0.0 && fy > 0.0) {
        anyhow::bail!("invalid OpenCV camera_matrix: fx/fy must be finite and > 0");
    }
    if !(cx.is_finite() && cy.is_finite()) {
        anyhow::bail!("invalid OpenCV camera_matrix: cx/cy must be finite");
    }
    let d = &c.dist_coeffs;
    if d.len() < 5 {
        anyhow::bail!(
            "invalid OpenCV dist_coeffs: expected at least 5 coefficients (k1,k2,p1,p2,k3), got {}",
            d.len()
        );
    }
    let params = panobella_core::lens::LensParams {
        fx,
        fy,
        cx,
        cy,
        k1: d[0],
        k2: d[1],
        k3: d[4],
        p1: d[2],
        p2: d[3],
        ..panobella_core::lens::LensParams::from_image_size_default(1, 1)
    };
    let p = LensProfileV1 {
        version: 1,
        id,
        name,
        created_at: None,
        updated_at: None,
        tags: Vec::new(),
        source: LensProfileSourceV1::OpenCv { path: source_path },
        kind: panobella_core::lens::LensModelKind::PinholeRadtan,
        params,
        locks: panobella_core::lens::LensLocks::default(),
        priors: panobella_core::lens::LensPriors::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    p.validate_basic()?;
    Ok(p)
}

pub fn export_profile_to_opencv_json(profile: &LensProfileV1) -> anyhow::Result<Vec<u8>> {
    profile.validate_basic()?;
    if profile.kind != panobella_core::lens::LensModelKind::PinholeRadtan {
        anyhow::bail!("OpenCV export only supports kind=pinhole_radtan");
    }
    let k = [
        [profile.params.fx, 0.0, profile.params.cx],
        [0.0, profile.params.fy, profile.params.cy],
        [0.0, 0.0, 1.0],
    ];
    let d = vec![
        profile.params.k1,
        profile.params.k2,
        profile.params.p1,
        profile.params.p2,
        profile.params.k3,
    ];
    let out = OpenCvCalibrationJsonV1 {
        camera_matrix: k,
        dist_coeffs: d,
    };
    serde_json::to_vec_pretty(&out).context("serialize OpenCV calibration JSON")
}

pub fn validate_profile_set(profiles: &[LensProfileV1]) -> anyhow::Result<()> {
    let mut ids = BTreeSet::new();
    for p in profiles {
        p.validate_basic()?;
        if !ids.insert(p.id.clone()) {
            anyhow::bail!("duplicate lens profile id '{}'", p.id);
        }
    }
    Ok(())
}

pub fn index_profiles_by_id(profiles: &[LensProfileV1]) -> BTreeMap<&str, &LensProfileV1> {
    let mut m = BTreeMap::new();
    for p in profiles {
        m.insert(p.id.as_str(), p);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_profile(id: &str) -> LensProfileV1 {
        LensProfileV1 {
            version: 1,
            id: id.to_string(),
            name: "Test Profile".to_string(),
            created_at: Some("2026-02-19T00:00:00Z".to_string()),
            updated_at: None,
            tags: vec!["unit".to_string()],
            source: LensProfileSourceV1::Manual,
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams {
                fx: 800.0,
                fy: 801.0,
                cx: 320.0,
                cy: 240.0,
                k1: -0.12,
                k2: 0.03,
                k3: 0.0,
                p1: 0.001,
                p2: -0.002,
                ..panobella_core::lens::LensParams::from_image_size_default(1, 1)
            },
            locks: panobella_core::lens::LensLocks::default(),
            priors: panobella_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: Some(panobella_core::photometric::vignetting::VignettingParams {
                enabled: true,
                terms: 3,
                b1: -0.2,
                b2: 0.05,
                b3: 0.0,
                strength: 1.0,
                ..Default::default()
            }),
            chromatic_aberration: Some(panobella_core::color::ChromaticAberrationParams {
                enabled: true,
                mode: panobella_core::color::ca::ChromaticAberrationMode::Scale,
                s_r: 0.001,
                s_b: -0.0015,
            }),
        }
    }

    #[test]
    fn exchange_export_strips_source_paths() {
        let mut p = sample_profile("p1");
        p.source = LensProfileSourceV1::OpenCv {
            path: Some(PathBuf::from("/abs/private/calib.json")),
        };

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("profile.panobella-lens-profile.json");
        save_exchange_profile_json(&p, &path).unwrap();

        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let src = &v["profile"]["source"];
        assert_eq!(src["type"], "open_cv");
        assert!(src.get("path").is_some());
        assert!(src["path"].is_null());
    }

    #[test]
    fn payload_hash_ignores_metadata() {
        let mut a = sample_profile("p1");
        let mut b = sample_profile("p1");
        b.name = "Renamed".to_string();
        b.tags.push("x".to_string());
        b.created_at = None;
        b.updated_at = Some("later".to_string());
        b.source = LensProfileSourceV1::OpenCv {
            path: Some(PathBuf::from("/tmp/calib.json")),
        };
        let ha = a.payload_hash().unwrap();
        let hb = b.payload_hash().unwrap();
        assert_eq!(ha, hb);
        // Payload hash should still be stable when structs are otherwise identical.
        a.params.fx = 801.0;
        let hc = a.payload_hash().unwrap();
        assert_ne!(ha, hc);
    }

    #[test]
    fn exchange_roundtrip_v1() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("profile.panobella-lens-profile.json");
        let p = sample_profile("p1");
        save_exchange_profile_json(&p, &path).unwrap();
        let loaded = load_exchange_profile_json(&path).unwrap();
        assert_eq!(loaded, p);
    }

    #[test]
    fn exchange_migrates_v0_to_v1() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("profile_v0.json");
        let v0 = serde_json::json!({
            "id": "legacy",
            "name": "Legacy",
            "kind": "PinholeRadtan",
            "params": {"fx": 100.0, "fy": 101.0, "cx": 1.0, "cy": 2.0, "k1": 0.0, "k2": 0.0, "k3": 0.0, "p1": 0.0, "p2": 0.0},
            "vignetting": null,
            "chromatic_aberration": null
        });
        std::fs::write(&path, serde_json::to_vec_pretty(&v0).unwrap()).unwrap();
        let p = load_exchange_profile_json(&path).unwrap();
        assert_eq!(p.version, 1);
        assert_eq!(p.id, "legacy");
        assert_eq!(p.name, "Legacy");
        assert_eq!(
            p.source,
            LensProfileSourceV1::PanobellaExchange { path: None }
        );
        assert_eq!(p.locks, panobella_core::lens::LensLocks::default());
        assert_eq!(p.priors, panobella_core::lens::LensPriors::default());
    }

    #[test]
    fn opencv_export_import_roundtrip_preserves_params() {
        let p = sample_profile("p1");
        let bytes = export_profile_to_opencv_json(&p).unwrap();
        let p2 =
            import_profile_from_opencv_json(&bytes, "p2".to_string(), "Imported".to_string(), None)
                .unwrap();
        assert_eq!(p2.kind, panobella_core::lens::LensModelKind::PinholeRadtan);
        assert_eq!(p2.params, p.params);
    }

    #[test]
    fn apply_profile_to_lens_group_copies_selected_fields() {
        let p = sample_profile("p1");
        let mut g = panobella_core::lens::LensGroup {
            id: "g1".to_string(),
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams::from_image_size_default(640, 480),
            locks: panobella_core::lens::LensLocks::default(),
            priors: panobella_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        apply_profile_to_lens_group(&mut g, &p, ApplyLensProfileOptions::default());
        assert_eq!(g.params, p.params);
        assert_eq!(g.rolling_shutter, p.rolling_shutter);
        assert_eq!(g.vignetting, p.vignetting);
        assert_eq!(g.chromatic_aberration, p.chromatic_aberration);

        // Photometric-only apply should preserve intrinsics.
        let orig = g.params;
        let opts = ApplyLensProfileOptions {
            apply_intrinsics: false,
            apply_locks_and_priors: false,
            ..Default::default()
        };
        apply_profile_to_lens_group(&mut g, &p, opts);
        assert_eq!(g.params, orig);
    }

    #[test]
    fn validate_profile_set_rejects_duplicate_ids() {
        let a = sample_profile("dup");
        let mut b = sample_profile("dup");
        b.name = "B".to_string();
        let err = validate_profile_set(&[a, b]).unwrap_err();
        assert!(format!("{err:#}").contains("duplicate lens profile id"));
    }
}
