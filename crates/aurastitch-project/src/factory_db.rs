//! Bundled factory camera/lens profile database.
//!
//! The factory data ships as deterministic JSON embedded at compile time
//! (`factory_db/lenses.json`, `factory_db/cameras.json`) and is CLEAN-ROOM:
//! every entry is sourced from public manufacturer/community documentation
//! (each entry carries its `source` string). Unknown facts (e.g. an unpublished
//! image-circle diameter) stay `null` in the data files — never invented.
//!
//! # Merge semantics (ADR note)
//!
//! [`merged_lens_db`] / [`merged_camera_db`] build the lookup view used by the
//! auto-match and metadata-resolution paths:
//!
//! 1. **User entries always win.** A factory entry is dropped from the merged
//!    view when a user entry overrides it, either by identical `stable_id` or
//!    by *identity-key conflict* (see below). The user DB itself is never
//!    mutated, and user-file serialization is unchanged — the merged view is a
//!    fresh, deterministic value.
//! 2. **Identity-key conflicts are conservative.** A factory lens entry is
//!    dropped when *any* of its lens identity strings (primary `lens_model` or
//!    an alias) collides with *any* user lens identity string; a factory
//!    camera entry is dropped when any of its model identity strings (primary
//!    or alias) collides with any user model string (case-insensitively for
//!    cameras, exactly for lenses — mirroring how each store matches). The
//!    conservative string-level rule guarantees that a factory entry can never
//!    produce an additional candidate for an identity a user entry already
//!    covers, so lookups for DBs with user entries behave exactly as they did
//!    before the factory DB existed (no new ambiguity).
//! 3. **Factory entries carry provenance.** `LensDbEntryV1::provenance` /
//!    `CameraSensorDbEntryV1::provenance` are set to
//!    [`FACTORY_PROVENANCE`] for factory entries and stay `None` for user
//!    entries, so dialogs and CLI list commands can show the origin.
//!
//! # Maintenance cadence
//!
//! New entries are added by editing the JSON data files and running the
//! validation tests in this module (`factory_db::*_is_valid`), which
//! schema-check every factory entry against the store entry types, enforce
//! unique stable ids and globally-unique identity strings, and require a
//! non-empty `source` per entry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use anyhow::Context as _;
use serde::Deserialize;

use crate::camera_db::{CameraIdentityAliasV1, CameraSensorDbEntryV1, CameraSensorDbV1};
use crate::lens_db::{
    LensDatabaseV1, LensDbEntryV1, LensDbQualityMetricsV1, LensDbVariantKeyV1, LensDbVariantV1,
    CAMERA_MODEL_ANY_PLACEHOLDER,
};

const FACTORY_LENS_JSON: &str = include_str!("factory_db/lenses.json");
const FACTORY_CAMERA_JSON: &str = include_str!("factory_db/cameras.json");

/// Value stored in the `provenance` field of bundled factory entries.
pub const FACTORY_PROVENANCE: &str = "factory";

/// True when the entry provenance marks a bundled factory entry.
pub fn is_factory_provenance(provenance: Option<&str>) -> bool {
    provenance == Some(FACTORY_PROVENANCE)
}

#[derive(Debug, Deserialize)]
struct FactoryLensFile {
    version: u32,
    #[serde(default)]
    lenses: Vec<FactoryLensEntry>,
}

#[derive(Debug, Deserialize)]
struct FactoryLensEntry {
    stable_id: String,
    display_name: String,
    #[serde(default)]
    camera_make: Option<String>,
    #[serde(default)]
    camera_model_any: bool,
    lens_model: String,
    #[serde(default)]
    lens_aliases: Vec<String>,
    source: String,
    variants: Vec<FactoryLensVariant>,
}

#[derive(Debug, Deserialize)]
struct FactoryLensVariant {
    stable_id: String,
    #[serde(default)]
    label: Option<String>,
    focal_length_mm: f64,
    #[serde(default = "default_focal_tolerance_mm")]
    focal_length_tolerance_mm: f64,
    /// Public fact carried for provenance/display AND applied to the lens
    /// model: `circular_fisheye` / `full_frame_fisheye` select the
    /// equidistant-fisheye `LensModelKind` with the matching image-circle
    /// format; anything else stays pinhole+radtan.
    #[serde(default)]
    lens_type: Option<String>,
    /// Public fact (diagonal/circular field of view in degrees). Consumed as
    /// the fisheye `FisheyeCircleParams::fov_deg` for fisheye lens types.
    #[serde(default)]
    fov_deg: Option<f64>,
    /// Public fact; null when the manufacturer does not publish it.
    #[serde(default)]
    image_circle_diameter_mm: Option<f64>,
    sensor_width_mm: f64,
    sensor_height_mm: f64,
    #[serde(default)]
    sensor_format: Option<String>,
    nominal_image_size: [u32; 2],
}

fn default_focal_tolerance_mm() -> f64 {
    crate::lens_db::LensDbVariantKeyV1::default().focal_length_tolerance_mm
}

/// Map a factory `lens_type` fact onto the runtime lens model:
/// circular/full-frame fisheye become
/// [`aurastitch_core::lens::LensModelKind::FisheyeEquidistant`] with the
/// matching image-circle format and the published FOV; every other (or absent)
/// fact stays the legacy pinhole+radtan model.
fn factory_lens_model(
    variant: &FactoryLensVariant,
) -> (
    aurastitch_core::lens::LensModelKind,
    aurastitch_core::lens::FisheyeCircleParams,
) {
    use aurastitch_core::lens::{FisheyeCircleParams, LensModelKind};
    let fov_deg = variant.fov_deg.unwrap_or(180.0);
    match variant.lens_type.as_deref() {
        Some("circular_fisheye") => (
            LensModelKind::FisheyeEquidistant,
            FisheyeCircleParams {
                format: aurastitch_core::lens::FisheyeFormat::Circular,
                fov_deg,
                fisheye_factor: 0.0,
            },
        ),
        Some("full_frame_fisheye") => (
            LensModelKind::FisheyeEquidistant,
            FisheyeCircleParams {
                format: aurastitch_core::lens::FisheyeFormat::Fullframe,
                fov_deg,
                fisheye_factor: 0.0,
            },
        ),
        _ => (LensModelKind::PinholeRadtan, FisheyeCircleParams::default()),
    }
}

#[derive(Debug, Deserialize)]
struct FactoryCameraFile {
    version: u32,
    #[serde(default)]
    cameras: Vec<FactoryCameraEntry>,
}

#[derive(Debug, Deserialize)]
struct FactoryCameraEntry {
    stable_id: String,
    make: String,
    model: String,
    #[serde(default)]
    aliases: Vec<CameraIdentityAliasV1>,
    sensor_width_mm: f64,
    sensor_height_mm: f64,
    #[serde(default)]
    sensor_format: Option<String>,
    /// Public fact ("dual_fisheye_oneshot" for the one-shot 360 rigs).
    #[serde(default)]
    lens_type: Option<String>,
    #[serde(default)]
    fov_deg: Option<f64>,
    source: String,
}

struct FactoryData {
    lens_db: LensDatabaseV1,
    camera_db: CameraSensorDbV1,
    lens_facts: BTreeMap<String, FactoryLensFacts>,
    camera_facts: BTreeMap<String, FactoryCameraFacts>,
}

/// Public, sourced facts for a factory lens entry (display/provenance; the
/// runtime lens schema consumes the focal length today).
#[derive(Debug, Clone, serde::Serialize)]
pub struct FactoryLensFacts {
    pub source: String,
    pub variants: Vec<FactoryLensVariantFacts>,
}

/// Public, sourced facts for one factory lens variant.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FactoryLensVariantFacts {
    pub stable_id: String,
    pub lens_type: Option<String>,
    pub fov_deg: Option<f64>,
    pub image_circle_diameter_mm: Option<f64>,
    pub sensor_format: Option<String>,
}

/// Public, sourced facts for a factory camera entry.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FactoryCameraFacts {
    pub source: String,
    pub lens_type: Option<String>,
    pub fov_deg: Option<f64>,
    pub sensor_format: Option<String>,
}

fn factory_data() -> &'static FactoryData {
    static CELL: OnceLock<FactoryData> = OnceLock::new();
    CELL.get_or_init(|| {
        let (lens_db, lens_facts) = build_factory_lens_db()
            .context("build bundled factory lens DB")
            .unwrap_or_else(|err| panic!("{err:#}"));
        let (camera_db, camera_facts) = build_factory_camera_db()
            .context("build bundled factory camera DB")
            .unwrap_or_else(|err| panic!("{err:#}"));
        FactoryData {
            lens_db,
            camera_db,
            lens_facts,
            camera_facts,
        }
    })
}

/// The bundled factory lens database (deterministic; embedded at compile
/// time). Entries carry `provenance = Some(FACTORY_PROVENANCE)`.
pub fn factory_lens_db() -> &'static LensDatabaseV1 {
    &factory_data().lens_db
}

/// The bundled factory camera database (deterministic; embedded at compile
/// time). Entries carry `provenance = Some(FACTORY_PROVENANCE)`.
pub fn factory_camera_db() -> &'static CameraSensorDbV1 {
    &factory_data().camera_db
}

/// Public source reference + optical facts per factory lens entry stable_id.
pub fn factory_lens_facts() -> &'static BTreeMap<String, FactoryLensFacts> {
    &factory_data().lens_facts
}

/// Public source reference + optical facts per factory camera entry stable_id.
pub fn factory_camera_facts() -> &'static BTreeMap<String, FactoryCameraFacts> {
    &factory_data().camera_facts
}

/// Build the merged user+factory lens DB lookup view. See the module docs for
/// the merge semantics; the user DB is not mutated and user-file
/// serialization is unchanged.
pub fn merged_lens_db(user: &LensDatabaseV1) -> LensDatabaseV1 {
    let mut merged = factory_lens_db().clone();
    let user_lens_identities = user_lens_identity_strings(user);
    merged.entries.retain(|entry| {
        // stable_id conflict, or any lens identity string the user DB covers.
        user.entry_by_id(&entry.stable_id).is_none()
            && !entry_lens_identity_strings(entry)
                .iter()
                .any(|identity| user_lens_identities.contains(identity))
    });
    merged.entries.extend(user.entries.iter().cloned());
    merged.backups = user.backups.clone();
    merged.normalize_for_save();
    merged
}

/// Build the merged user+factory camera DB lookup view. See the module docs
/// for the merge semantics; the user DB is not mutated and user-file
/// serialization is unchanged.
pub fn merged_camera_db(user: &CameraSensorDbV1) -> CameraSensorDbV1 {
    let mut merged = factory_camera_db().clone();
    let user_models = user_camera_model_strings(user);
    merged.entries.retain(|entry| {
        user.entries
            .iter()
            .all(|user_entry| user_entry.stable_id != entry.stable_id)
            && !entry_camera_model_strings(entry)
                .iter()
                .any(|model| user_models.contains(model))
    });
    merged.entries.extend(user.entries.iter().cloned());
    merged.normalize_for_save();
    merged
}

fn normalized_lens_string(value: &str) -> String {
    aurastitch_core::exif::normalize_lens_model(value.to_string())
}

/// Every lens identity string an entry can match on (primary + aliases),
/// normalized the same way the matcher normalizes it.
fn entry_lens_identity_strings(entry: &LensDbEntryV1) -> BTreeSet<String> {
    let mut identities = BTreeSet::new();
    identities.insert(normalized_lens_string(&entry.lens_model));
    for alias in &entry.lens_aliases {
        identities.insert(normalized_lens_string(alias));
    }
    identities
}

fn user_lens_identity_strings(db: &LensDatabaseV1) -> BTreeSet<String> {
    db.entries
        .iter()
        .flat_map(entry_lens_identity_strings)
        .collect()
}

/// Every camera model string an entry can match on (primary + aliases),
/// lower-cased the same way the camera matcher normalizes it.
fn entry_camera_model_strings(entry: &CameraSensorDbEntryV1) -> BTreeSet<String> {
    let mut models = BTreeSet::new();
    models.insert(normalized_camera_model_token(&entry.model));
    for alias in &entry.aliases {
        models.insert(normalized_camera_model_token(&alias.model));
    }
    models
}

fn user_camera_model_strings(db: &CameraSensorDbV1) -> BTreeSet<String> {
    db.entries
        .iter()
        .flat_map(entry_camera_model_strings)
        .collect()
}

fn normalized_camera_model_token(value: &str) -> String {
    aurastitch_core::exif::normalize_optional_string(value)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn build_factory_lens_db() -> anyhow::Result<(LensDatabaseV1, BTreeMap<String, FactoryLensFacts>)> {
    let file: FactoryLensFile =
        serde_json::from_str(FACTORY_LENS_JSON).context("parse embedded factory lens DB JSON")?;
    anyhow::ensure!(
        file.version == 1,
        "unsupported factory lens DB data version {} (supports 1)",
        file.version
    );
    let mut facts_by_id = BTreeMap::new();
    let mut entries = Vec::new();
    for lens in file.lenses {
        anyhow::ensure!(
            !lens.source.trim().is_empty(),
            "factory lens entry '{}' must carry a non-empty source",
            lens.stable_id
        );
        let mut variants = Vec::new();
        let mut variant_facts = Vec::new();
        for variant in lens.variants {
            let (width, height) = (variant.nominal_image_size[0], variant.nominal_image_size[1]);
            anyhow::ensure!(
                width > 0 && height > 0,
                "factory lens variant '{}/{}' nominal_image_size must be positive",
                lens.stable_id,
                variant.stable_id
            );
            anyhow::ensure!(
                variant.focal_length_mm.is_finite() && variant.focal_length_mm > 0.0,
                "factory lens variant '{}/{}' focal_length_mm must be finite and > 0",
                lens.stable_id,
                variant.stable_id
            );
            anyhow::ensure!(
                variant.sensor_width_mm.is_finite()
                    && variant.sensor_width_mm > 0.0
                    && variant.sensor_height_mm.is_finite()
                    && variant.sensor_height_mm > 0.0,
                "factory lens variant '{}/{}' sensor dimensions must be finite and > 0",
                lens.stable_id,
                variant.stable_id
            );
            // Nominal intrinsics derived from the public optical facts at the
            // nominal resolution recorded in `image_size` so
            // `apply_variant_to_lens_group` rescales to the actual image size.
            // Fisheye lens types get the equidistant model with `f_eq`
            // derived from the published FOV spanning the image circle
            // (circular = inscribed circle, full-frame = sensor diagonal);
            // pinhole types keep the focal/sensor-format derivation.
            // Distortion starts at zero and every lock stays open: factory
            // values are overridable defaults, never locked values.
            let width_f = f64::from(width);
            let height_f = f64::from(height);
            let (kind, fisheye) = factory_lens_model(&variant);
            let params = if kind == aurastitch_core::lens::LensModelKind::FisheyeEquidistant {
                aurastitch_core::lens::LensParams::from_fisheye_circle(width, height, fisheye)
            } else {
                aurastitch_core::lens::LensParams {
                    fx: variant.focal_length_mm / variant.sensor_width_mm * width_f,
                    fy: variant.focal_length_mm / variant.sensor_height_mm * height_f,
                    cx: (width_f - 1.0) * 0.5,
                    cy: (height_f - 1.0) * 0.5,
                    k1: 0.0,
                    k2: 0.0,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    kind,
                    fisheye,
                }
            };
            variants.push(LensDbVariantV1 {
                stable_id: variant.stable_id.clone(),
                label: variant.label,
                key: LensDbVariantKeyV1 {
                    focal_length_mm: Some(variant.focal_length_mm),
                    focal_length_tolerance_mm: variant.focal_length_tolerance_mm,
                    orientation: None,
                    focus_distance_m: None,
                    focus_distance_tolerance_m: crate::lens_db::LensDbVariantKeyV1::default()
                        .focus_distance_tolerance_m,
                },
                kind,
                params,
                locks: unlocked_lens_locks(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
                quality: LensDbQualityMetricsV1::default(),
                image_size: Some((width, height)),
            });
            variant_facts.push(FactoryLensVariantFacts {
                stable_id: variant.stable_id,
                lens_type: variant.lens_type,
                fov_deg: variant.fov_deg,
                image_circle_diameter_mm: variant.image_circle_diameter_mm,
                sensor_format: variant.sensor_format,
            });
        }
        let entry = LensDbEntryV1 {
            stable_id: lens.stable_id,
            display_name: lens.display_name,
            camera_make: lens.camera_make,
            camera_model: if lens.camera_model_any {
                CAMERA_MODEL_ANY_PLACEHOLDER.to_string()
            } else {
                anyhow::bail!("factory lens entries must be camera-agnostic (camera_model_any)");
            },
            camera_aliases: Vec::new(),
            lens_model: lens.lens_model,
            lens_aliases: lens.lens_aliases,
            camera_model_any: lens.camera_model_any,
            provenance: Some(FACTORY_PROVENANCE.to_string()),
            variants,
        };
        entry.validate_basic()?;
        facts_by_id.insert(
            entry.stable_id.clone(),
            FactoryLensFacts {
                source: lens.source,
                variants: variant_facts,
            },
        );
        entries.push(entry);
    }
    let mut db = LensDatabaseV1 {
        version: 1,
        entries,
        backups: Vec::new(),
    };
    db.validate_basic()?;
    db.normalize_for_save();
    Ok((db, facts_by_id))
}

/// Factory variants are pure defaults: every parameter stays user-overridable,
/// including the principal point (whose `LensLocks::default()` is locked).
fn unlocked_lens_locks() -> aurastitch_core::lens::LensLocks {
    aurastitch_core::lens::LensLocks {
        fx: false,
        fy: false,
        cx: false,
        cy: false,
        k1: false,
        k2: false,
        k3: false,
        p1: false,
        p2: false,
    }
}

fn build_factory_camera_db(
) -> anyhow::Result<(CameraSensorDbV1, BTreeMap<String, FactoryCameraFacts>)> {
    let file: FactoryCameraFile = serde_json::from_str(FACTORY_CAMERA_JSON)
        .context("parse embedded factory camera DB JSON")?;
    anyhow::ensure!(
        file.version == 1,
        "unsupported factory camera DB data version {} (supports 1)",
        file.version
    );
    let mut facts_by_id = BTreeMap::new();
    let mut entries = Vec::new();
    for camera in file.cameras {
        anyhow::ensure!(
            !camera.source.trim().is_empty(),
            "factory camera entry '{}' must carry a non-empty source",
            camera.stable_id
        );
        let entry = CameraSensorDbEntryV1 {
            stable_id: camera.stable_id.clone(),
            make: camera.make,
            model: camera.model,
            sensor_width_mm: camera.sensor_width_mm,
            sensor_height_mm: camera.sensor_height_mm,
            aliases: camera.aliases,
            provenance: Some(FACTORY_PROVENANCE.to_string()),
        };
        entry.validate_basic()?;
        facts_by_id.insert(
            entry.stable_id.clone(),
            FactoryCameraFacts {
                source: camera.source,
                lens_type: camera.lens_type,
                fov_deg: camera.fov_deg,
                sensor_format: camera.sensor_format,
            },
        );
        entries.push(entry);
    }
    let mut db = CameraSensorDbV1 {
        version: 1,
        entries,
    };
    db.validate_basic()?;
    db.normalize_for_save();
    Ok((db, facts_by_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_lens_db_data_is_valid_and_self_consistent() {
        let db = factory_lens_db();
        assert_eq!(db.version, 1);
        assert!(!db.entries.is_empty());
        let mut seen_ids = BTreeSet::new();
        let mut seen_identities = BTreeMap::<String, String>::new();
        for entry in &db.entries {
            entry.validate_basic().unwrap();
            assert!(seen_ids.insert(entry.stable_id.clone()));
            assert!(entry.stable_id.starts_with("factory:"));
            assert!(is_factory_provenance(entry.provenance.as_deref()));
            assert!(entry.camera_model_any);
            assert_eq!(entry.camera_model, CAMERA_MODEL_ANY_PLACEHOLDER);
            let facts = factory_lens_facts().get(&entry.stable_id).unwrap();
            assert_eq!(facts.variants.len(), entry.variants.len());
            assert!(!facts.source.trim().is_empty());
            for variant in &entry.variants {
                variant
                    .validate_basic(&format!("{}/{}", entry.stable_id, variant.stable_id))
                    .unwrap();
                // Factory defaults must never be locked.
                assert!(!variant.locks.fx && !variant.locks.cx && !variant.locks.cy);
                assert!(!variant.locks.k1 && !variant.locks.k2 && !variant.locks.p2);
                let (w, h) = variant
                    .image_size
                    .expect("factory variants record image_size");
                assert!(w > 0 && h > 0);
                assert!(variant.params.fx.is_finite() && variant.params.fx > 0.0);
                assert!(variant.key.focal_length_mm.is_some());
            }
            // Lens identity strings are globally unique across factory
            // entries, so a factory query can never be ambiguous between two
            // factory entries.
            for identity in entry_lens_identity_strings(entry) {
                assert_eq!(
                    seen_identities.insert(identity.clone(), entry.stable_id.clone()),
                    None,
                    "duplicate factory lens identity {identity}"
                );
            }
        }
    }

    #[test]
    fn factory_camera_db_data_is_valid_and_self_consistent() {
        let db = factory_camera_db();
        assert_eq!(db.version, 1);
        assert!(!db.entries.is_empty());
        let mut seen_ids = BTreeSet::new();
        let mut seen_models = BTreeMap::<String, String>::new();
        for entry in &db.entries {
            entry.validate_basic().unwrap();
            assert!(seen_ids.insert(entry.stable_id.clone()));
            assert!(entry.stable_id.starts_with("factory:"));
            assert!(is_factory_provenance(entry.provenance.as_deref()));
            let facts = factory_camera_facts().get(&entry.stable_id).unwrap();
            assert!(!facts.source.trim().is_empty());
            assert!(facts.lens_type.is_some());
            for model in entry_camera_model_strings(entry) {
                assert_eq!(
                    seen_models.insert(model.clone(), entry.stable_id.clone()),
                    None,
                    "duplicate factory camera identity {model}"
                );
            }
        }
        // No factory camera identity collides with the seed entries the user
        // file bootstraps from.
        let seed = crate::camera_db::seed_camera_sensor_db();
        let seed_models = user_camera_model_strings(&seed);
        for entry in &db.entries {
            for model in entry_camera_model_strings(entry) {
                assert!(
                    !seed_models.contains(&model),
                    "factory camera identity {model} collides with seed DB"
                );
            }
        }
    }

    #[test]
    fn factory_lens_db_matches_a_known_exif_query() {
        let db = factory_lens_db();
        let query = crate::lens_db::LensDbMatchQueryV1 {
            camera_make: Some("Canon".to_string()),
            camera_model: Some("Canon EOS 5D Mark IV".to_string()),
            lens_model: Some("Sigma 8mm F3.5 EX DG".to_string()),
            focal_length_mm: Some(8.0),
            orientation: Some(1),
            focus_distance_m: None,
        }
        .normalized();
        match db.auto_match(&query).unwrap() {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(resolved) => {
                assert_eq!(
                    resolved.candidate.entry_stable_id,
                    "factory:lens-sigma-8mm-f3-5-ex-dg-circular-fisheye"
                );
                assert_eq!(resolved.candidate.score.camera_score, 0);
            }
            other => panic!("expected factory match, got {other:?}"),
        }
    }

    #[test]
    fn merged_lens_db_user_entries_override_factory_by_id_and_identity() {
        let factory = factory_lens_db();
        let factory_first = &factory.entries[0];
        // Same stable_id: factory entry replaced by the user entry.
        let mut user_entry = factory_first.clone();
        user_entry.provenance = None;
        let same_id_db = LensDatabaseV1 {
            version: 1,
            entries: vec![user_entry.clone()],
            backups: Vec::new(),
        };
        let merged = merged_lens_db(&same_id_db);
        let matches: Vec<_> = merged
            .entries
            .iter()
            .filter(|entry| entry.stable_id == user_entry.stable_id)
            .collect();
        assert_eq!(matches.len(), 1);
        assert!(!is_factory_provenance(matches[0].provenance.as_deref()));

        // Same lens identity under a different stable_id: factory dropped.
        let mut renamed = user_entry.clone();
        renamed.stable_id = "user-sigma-8mm".to_string();
        let same_identity_db = LensDatabaseV1 {
            version: 1,
            entries: vec![renamed],
            backups: Vec::new(),
        };
        let merged = merged_lens_db(&same_identity_db);
        assert!(merged
            .entries
            .iter()
            .all(|entry| entry.stable_id != factory_first.stable_id));
        assert!(merged
            .entries
            .iter()
            .any(|entry| entry.stable_id == "user-sigma-8mm"));
    }

    #[test]
    fn merged_lens_db_keeps_user_db_untouched_and_sorted_deterministically() {
        let mut user_db = LensDatabaseV1 {
            version: 1,
            entries: Vec::new(),
            backups: Vec::new(),
        };
        user_db.entries.push(crate::lens_db::LensDbEntryV1 {
            stable_id: "z-user-entry".to_string(),
            display_name: "User entry".to_string(),
            camera_make: None,
            camera_model: "Unknown camera".to_string(),
            camera_aliases: Vec::new(),
            lens_model: "Custom 10mm".to_string(),
            lens_aliases: Vec::new(),
            camera_model_any: false,
            provenance: None,
            variants: vec![],
        });
        let before = serde_json::to_string(&user_db).unwrap();
        let merged = merged_lens_db(&user_db);
        let after = serde_json::to_string(&user_db).unwrap();
        assert_eq!(before, after);
        // Factory entries join the view; the user entry stays verbatim.
        assert!(merged.entries.len() > 1);
        assert!(merged
            .entries
            .iter()
            .any(|entry| entry.stable_id == "z-user-entry"));
        let ids: Vec<_> = merged.entries.iter().map(|e| e.stable_id.clone()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
    }

    #[test]
    fn merged_lens_db_fills_gaps_so_auto_match_resolves_factory_entries() {
        // A user DB that only carries an unrelated lens: the Sigma 8mm EXIF
        // query now matches the factory entry instead of NoMatch.
        let user_db = LensDatabaseV1 {
            version: 1,
            entries: Vec::new(),
            backups: Vec::new(),
        };
        let merged = merged_lens_db(&user_db);
        let query = crate::lens_db::LensDbMatchQueryV1 {
            camera_make: Some("Canon".to_string()),
            camera_model: Some("Canon EOS 5D Mark III".to_string()),
            lens_model: Some("8mm F3.5 EX DG".to_string()),
            focal_length_mm: Some(8.0),
            orientation: None,
            focus_distance_m: None,
        }
        .normalized();
        match merged.auto_match(&query).unwrap() {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(resolved) => {
                assert_eq!(
                    resolved.candidate.entry_stable_id,
                    "factory:lens-sigma-8mm-f3-5-ex-dg-circular-fisheye"
                );
            }
            other => panic!("expected factory fill-in match, got {other:?}"),
        }
    }

    #[test]
    fn user_camera_specific_entry_outranks_factory_camera_agnostic_entry() {
        let mut user_db = LensDatabaseV1 {
            version: 1,
            entries: Vec::new(),
            backups: Vec::new(),
        };
        user_db.entries.push(crate::lens_db::LensDbEntryV1 {
            stable_id: "user-sigma-8mm".to_string(),
            display_name: "My calibrated Sigma 8mm".to_string(),
            camera_make: Some("Canon".to_string()),
            camera_model: "Canon EOS 5D Mark III".to_string(),
            camera_aliases: Vec::new(),
            lens_model: "8mm F3.5 EX DG".to_string(),
            lens_aliases: Vec::new(),
            camera_model_any: false,
            provenance: None,
            variants: vec![crate::lens_db::LensDbVariantV1 {
                stable_id: "8mm".to_string(),
                label: None,
                key: crate::lens_db::LensDbVariantKeyV1 {
                    focal_length_mm: Some(8.0),
                    focal_length_tolerance_mm: 0.75,
                    orientation: None,
                    focus_distance_m: None,
                    focus_distance_tolerance_m: 0.25,
                },
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams::from_image_size_default(6000, 4000),
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
                quality: crate::lens_db::LensDbQualityMetricsV1::default(),
                image_size: None,
            }],
        });
        let merged = merged_lens_db(&user_db);
        let query = crate::lens_db::LensDbMatchQueryV1 {
            camera_make: Some("Canon".to_string()),
            camera_model: Some("Canon EOS 5D Mark III".to_string()),
            lens_model: Some("8mm F3.5 EX DG".to_string()),
            focal_length_mm: Some(8.0),
            orientation: None,
            focus_distance_m: None,
        }
        .normalized();
        match merged.auto_match(&query).unwrap() {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(resolved) => {
                assert_eq!(resolved.candidate.entry_stable_id, "user-sigma-8mm");
                assert!(resolved.alternatives.iter().all(
                    |candidate| candidate.entry_stable_id != resolved.candidate.entry_stable_id
                ));
            }
            other => panic!("expected user entry to outrank factory, got {other:?}"),
        }
    }

    #[test]
    fn merged_camera_db_overrides_and_extends() {
        // User entry with the same stable_id wins.
        let mut user_entry = factory_camera_db()
            .entries
            .iter()
            .find(|entry| entry.stable_id == "factory:cam-ricoh-theta-v")
            .unwrap()
            .clone();
        user_entry.provenance = None;
        user_entry.sensor_width_mm = 1.0;
        user_entry.sensor_height_mm = 1.0;
        let user_db = CameraSensorDbV1 {
            version: 1,
            entries: vec![user_entry],
        };
        let merged = merged_camera_db(&user_db);
        let same_id: Vec<_> = merged
            .entries
            .iter()
            .filter(|entry| entry.stable_id == "factory:cam-ricoh-theta-v")
            .collect();
        assert_eq!(same_id.len(), 1);
        assert_eq!(same_id[0].sensor_width_mm, 1.0);

        // An unrelated user DB still sees the factory entries.
        let seed = crate::camera_db::seed_camera_sensor_db();
        let merged = merged_camera_db(&seed);
        let matched = merged
            .lookup(Some("RICOH"), Some("THETA V"))
            .unwrap()
            .expect("factory camera entry resolves the Theta V EXIF identity");
        assert_eq!(matched.entry.stable_id, "factory:cam-ricoh-theta-v");
        assert_eq!(matched.entry.sensor_width_mm, 6.17);
    }

    #[test]
    fn factory_variant_params_rescale_to_the_target_image_size() {
        let factory = factory_lens_db();
        let entry = factory
            .entry_by_id("factory:lens-sigma-8mm-f3-5-ex-dg-circular-fisheye")
            .unwrap();
        let variant = &entry.variants[0];
        let (nw, nh) = variant.image_size.unwrap();
        let mut group = aurastitch_core::lens::LensGroup {
            id: "g".to_string(),
            kind: variant.kind,
            params: aurastitch_core::lens::LensParams::from_image_size_default(nw, nh),
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        // Applying at half the nominal resolution halves the pixel
        // intrinsics; the equidistant focal keeps its derivation ratio
        // (f_eq = inscribed-circle radius / θ_max at each resolution).
        crate::lens_db::apply_variant_to_lens_group(&mut group, variant, Some((nw / 2, nh / 2)));
        let expected_fx = variant.params.fx * 0.5;
        assert!((group.params.fx - expected_fx).abs() < 1e-9);
        let f_eq_half = aurastitch_core::lens::FisheyeCircleParams {
            format: aurastitch_core::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        }
        .equidistant_focal_px(nw / 2, nh / 2);
        assert!((group.params.fx - f_eq_half).abs() < 1e-9);
        // The applied group carries the factory lens type end to end.
        assert_eq!(
            group.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
        assert_eq!(
            group.params.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
        assert_eq!(
            group.params.fisheye.format,
            aurastitch_core::lens::FisheyeFormat::Circular
        );
        assert!((group.params.fisheye.fov_deg - 180.0).abs() < 1e-9);
    }

    /// Factory lens_type/fov facts flow into the runtime lens model:
    /// circular + full-frame fisheye kinds with the published FOV, and the
    /// equidistant focal derived from the image circle at nominal size.
    #[test]
    fn factory_lens_type_facts_apply_to_the_lens_model() {
        let factory = factory_lens_db();

        // Sigma 8mm: circular fisheye, 180°, full-frame sensor format.
        let sigma = factory
            .entry_by_id("factory:lens-sigma-8mm-f3-5-ex-dg-circular-fisheye")
            .unwrap();
        let v = &sigma.variants[0];
        assert_eq!(
            v.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
        assert_eq!(v.params.kind, v.kind);
        assert_eq!(
            v.params.fisheye.format,
            aurastitch_core::lens::FisheyeFormat::Circular
        );
        assert!((v.params.fisheye.fov_deg - 180.0).abs() < 1e-9);
        // Circular on 6000x4000: f_eq = (4000/2) / (π/2).
        let f_eq = (2000.0f64) / (std::f64::consts::FRAC_PI_2);
        assert!((v.params.fx - f_eq).abs() < 1e-9);
        assert!((v.params.fy - f_eq).abs() < 1e-9);

        // Canon EF 8-15mm: two variants, circular @8mm AND full-frame @15mm
        // (variants are sorted by stable_id after normalize_for_save, so
        // look them up by id).
        let canon = factory
            .entry_by_id("factory:lens-canon-ef-8-15mm-f4l-fisheye-usm")
            .unwrap();
        let variant_by_id = |id: &str| {
            canon
                .variants
                .iter()
                .find(|v| v.stable_id == id)
                .unwrap_or_else(|| panic!("variant {id} missing"))
        };
        let circular = variant_by_id("8mm-circular");
        let fullframe = variant_by_id("15mm-full-frame");
        assert_eq!(
            circular.params.fisheye.format,
            aurastitch_core::lens::FisheyeFormat::Circular
        );
        assert_eq!(
            fullframe.params.fisheye.format,
            aurastitch_core::lens::FisheyeFormat::Fullframe
        );
        // Full-frame on 6000x4000: f_eq = half-diagonal / (π/2).
        let f_diag = (3000.0f64 * 3000.0 + 2000.0 * 2000.0).sqrt() / (std::f64::consts::FRAC_PI_2);
        assert!((fullframe.params.fx - f_diag).abs() < 1e-9);

        // The Laowa 4mm publishes a 210° FOV.
        let laowa = factory
            .entry_by_id("factory:lens-laowa-4mm-f2-8-circular-fisheye")
            .unwrap();
        assert!((laowa.variants[0].params.fisheye.fov_deg - 210.0).abs() < 1e-9);
    }

    /// Unknown/absent factory lens_type facts stay on the legacy
    /// pinhole+radtan model (never invent a fisheye classification).
    #[test]
    fn factory_lens_model_defaults_to_pinhole_for_unknown_types() {
        let mk = |lens_type: Option<&str>, fov: Option<f64>| {
            factory_lens_model(&FactoryLensVariant {
                stable_id: "v".to_string(),
                label: None,
                focal_length_mm: 8.0,
                focal_length_tolerance_mm: 0.75,
                lens_type: lens_type.map(|s| s.to_string()),
                fov_deg: fov,
                image_circle_diameter_mm: None,
                sensor_width_mm: 36.0,
                sensor_height_mm: 24.0,
                sensor_format: None,
                nominal_image_size: [6000, 4000],
            })
        };
        let (kind, fisheye) = mk(None, None);
        assert_eq!(kind, aurastitch_core::lens::LensModelKind::PinholeRadtan);
        assert_eq!(
            fisheye,
            aurastitch_core::lens::FisheyeCircleParams::default()
        );
        let (kind, _) = mk(Some("dual_fisheye_oneshot"), Some(190.0));
        assert_eq!(kind, aurastitch_core::lens::LensModelKind::PinholeRadtan);
        let (_, fisheye) = mk(Some("circular_fisheye"), None);
        assert!((fisheye.fov_deg - 180.0).abs() < 1e-9);
    }
}
