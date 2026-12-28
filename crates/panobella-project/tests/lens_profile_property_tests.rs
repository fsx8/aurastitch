//! Seeded property-style fuzz coverage for the lens-profile formats
//! (`panobella_project::lens_profiles`): the Panobella exchange JSON
//! (`*.panobella-lens-profile.json`, v1 save/load + v0 migration) and the OpenCV
//! calibration JSON import/export behind the CLI lens-profile commands.
//!
//! These suites walk fuzzed field values through the same round-trips with a
//! deterministic seed, bounded iterations, and failure messages that carry the
//! seed, the iteration, and the offending values. Hand-rolled LCG (repo
//! pattern, `seam::graphcut`); no new dependencies.

use std::path::PathBuf;

use panobella_core::lens::{LensModelKind, LensParams};
use panobella_project::lens_profiles::{
    export_profile_to_opencv_json, import_profile_from_opencv_json, load_exchange_profile_json,
    save_exchange_profile_json, validate_profile_set, LensProfileExchangeFileV1,
    LensProfileSourceV1, LensProfileV1,
};

/// Deterministic LCG (same constants as `seam::graphcut`'s test helper).
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    /// Uniform-ish value in `[0, bound)`; `bound` must be > 0.
    fn below(&mut self, bound: u64) -> u64 {
        (self.next_u64() >> 11) % bound
    }

    /// Finite f64 in `[lo, hi)`.
    fn f64_in(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.below(1 << 20) as f64 / (1 << 20) as f64) * (hi - lo)
    }

    fn sign(&mut self) -> f64 {
        if self.below(2) == 0 {
            1.0
        } else {
            -1.0
        }
    }

    /// Quantize to 6 significant decimal digits. The JSON pipeline is the
    /// unit under test; serde_json's default reader is not guaranteed
    /// correctly-rounded for 17-digit decimals (off-by-1-ulp), so fuzzed
    /// values are generated on a short-decimal grid where the committed
    /// format round-trips exactly and the equality property stays sharp.
    fn f64_in_q(&mut self, lo: f64, hi: f64) -> f64 {
        format!("{:.5e}", self.f64_in(lo, hi)).parse().unwrap()
    }
}

const ITERATIONS: usize = 64;
const SEED: u64 = 0xA0A5_5717_C6A5;

fn fuzzed_params(rng: &mut Lcg) -> LensParams {
    LensParams {
        // Positive, finite intrinsics (validate_basic requires fx/fy > 0).
        fx: rng.f64_in_q(100.0, 5000.0),
        fy: rng.f64_in_q(100.0, 5000.0),
        cx: rng.sign() * rng.f64_in_q(0.0, 2000.0),
        cy: rng.sign() * rng.f64_in_q(0.0, 2000.0),
        k1: rng.sign() * rng.f64_in_q(0.0, 0.5),
        k2: rng.sign() * rng.f64_in_q(0.0, 0.25),
        k3: rng.sign() * rng.f64_in_q(0.0, 0.1),
        p1: rng.sign() * rng.f64_in_q(0.0, 0.01),
        p2: rng.sign() * rng.f64_in_q(0.0, 0.01),
        // OpenCV import/export only models pinhole+radtan; keep the leftover
        // fields at their defaults so byte-exact param equality is meaningful.
        kind: LensModelKind::PinholeRadtan,
        ..LensParams::from_image_size_default(1, 1)
    }
}

fn fuzzed_profile(rng: &mut Lcg, id: &str) -> LensProfileV1 {
    let kind = if rng.below(2) == 0 {
        LensModelKind::PinholeRadtan
    } else {
        LensModelKind::FisheyeEquidistant
    };
    let mut params = fuzzed_params(rng);
    params.kind = kind;
    let rolling_shutter = if rng.below(3) == 0 {
        // Inside the +/-0.5 rad guardrail (validate_basic bails above it).
        Some(panobella_core::lens::RollingShutterParamsV1 {
            enabled: true,
            scan_direction: panobella_core::lens::RollingShutterScanDirectionV1::TopToBottom,
            yaw_rad: rng.sign() * rng.f64_in_q(0.0, 0.4),
            pitch_rad: rng.sign() * rng.f64_in_q(0.0, 0.4),
            roll_rad: rng.sign() * rng.f64_in_q(0.0, 0.4),
        })
    } else {
        None
    };
    let vignetting = if rng.below(3) == 0 {
        Some(panobella_core::photometric::vignetting::VignettingParams {
            enabled: true,
            terms: 2 + rng.below(2) as u8,
            b1: rng.sign() * rng.f64_in_q(0.0, 1.0),
            b2: rng.sign() * rng.f64_in_q(0.0, 0.5),
            b3: rng.sign() * rng.f64_in_q(0.0, 0.25),
            strength: rng.f64_in_q(0.25, 2.0) as f32,
            // Fuzzing exercises the model coefficients; the solve regularizers
            // keep their defaults (the OpenCV exchange path ignores them).
            ..Default::default()
        })
    } else {
        None
    };
    let chromatic_aberration = if rng.below(3) == 0 {
        Some(panobella_core::color::ChromaticAberrationParams {
            enabled: true,
            mode: panobella_core::color::ca::ChromaticAberrationMode::Scale,
            s_r: rng.sign() * rng.f64_in_q(0.0, 0.05),
            s_b: rng.sign() * rng.f64_in_q(0.0, 0.05),
        })
    } else {
        None
    };
    LensProfileV1 {
        version: 1,
        id: id.to_string(),
        name: format!("Fuzzed Profile {id}"),
        created_at: Some("2026-10-17T00:00:00Z".to_string()),
        updated_at: None,
        tags: vec!["fuzz".to_string()],
        source: LensProfileSourceV1::Manual,
        kind,
        params,
        locks: panobella_core::lens::LensLocks::default(),
        priors: panobella_core::lens::LensPriors::default(),
        rolling_shutter,
        vignetting,
        chromatic_aberration,
    }
}

/// Exchange save -> load preserves every fuzzed field bit-for-bit, and the
/// local source path never survives the round-trip (exchange files are for
/// sharing; the exporter strips it).
#[test]
fn exchange_roundtrip_preserves_fuzzed_profiles() {
    let mut rng = Lcg(SEED);
    let tmp = tempfile::tempdir().unwrap();
    for i in 0..ITERATIONS {
        let id = format!("fuzz_{i}");
        let mut profile = fuzzed_profile(&mut rng, &id);
        let source_path = if rng.below(2) == 0 {
            LensProfileSourceV1::OpenCv {
                path: Some(PathBuf::from("/abs/private/calib.json")),
            }
        } else {
            LensProfileSourceV1::PanobellaExchange {
                path: Some(PathBuf::from(
                    "/abs/private/other.panobella-lens-profile.json",
                )),
            }
        };
        profile.source = source_path;

        let path = tmp.path().join(format!("{id}.panobella-lens-profile.json"));
        save_exchange_profile_json(&profile, &path)
            .unwrap_or_else(|e| panic!("iter {i}: save failed: {e:#}"));
        let loaded = load_exchange_profile_json(&path)
            .unwrap_or_else(|e| panic!("iter {i}: load failed: {e:#}"));

        let mut expected = profile.clone();
        match &mut expected.source {
            LensProfileSourceV1::OpenCv { path } => *path = None,
            LensProfileSourceV1::PanobellaExchange { path } => *path = None,
            LensProfileSourceV1::Manual => {}
        }
        assert_eq!(loaded, expected, "iter {i}: round-trip drifted");
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("/abs/private"),
            "iter {i}: exchange file leaked the local source path"
        );
    }
}

/// v0 exchange files migrate to v1 under fuzzed fields: version lifts, the
/// source becomes a path-less PanobellaExchange, locks/priors default, and the
/// photometric payload survives.
#[test]
fn v0_exchange_migration_handles_fuzzed_fields() {
    let mut rng = Lcg(SEED ^ 0x6A1D_BABE);
    let tmp = tempfile::tempdir().unwrap();
    for i in 0..ITERATIONS {
        let params = fuzzed_params(&mut rng);
        let kind = if rng.below(2) == 0 {
            "PinholeRadtan"
        } else {
            "FisheyeEquidistant"
        };
        let kind_enum = if kind == "PinholeRadtan" {
            LensModelKind::PinholeRadtan
        } else {
            LensModelKind::FisheyeEquidistant
        };
        let vignetting = if rng.below(2) == 0 {
            serde_json::json!({
                "enabled": true, "terms": 3,
                "b1": rng.sign() * rng.f64_in_q(0.0, 1.0),
                "b2": rng.sign() * rng.f64_in_q(0.0, 0.5),
                "b3": rng.sign() * rng.f64_in_q(0.0, 0.25),
                "strength": rng.f64_in_q(0.5, 1.5),
            })
        } else {
            serde_json::Value::Null
        };
        let v0 = serde_json::json!({
            "id": format!("legacy_{i}"),
            "name": format!("Legacy {i}"),
            "kind": kind,
            "params": {
                "fx": params.fx, "fy": params.fy, "cx": params.cx, "cy": params.cy,
                "k1": params.k1, "k2": params.k2, "k3": params.k3,
                "p1": params.p1, "p2": params.p2,
            },
            "vignetting": vignetting,
            "chromatic_aberration": null,
        });
        let path = tmp.path().join(format!("legacy_{i}.json"));
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&v0).unwrap_or_else(|e| panic!("iter {i}: {e}")),
        )
        .unwrap();

        let loaded = load_exchange_profile_json(&path)
            .unwrap_or_else(|e| panic!("iter {i}: v0 migration failed: {e:#}"));
        assert_eq!(loaded.version, 1, "iter {i}");
        assert_eq!(loaded.id, format!("legacy_{i}"), "iter {i}");
        assert_eq!(
            loaded.source,
            LensProfileSourceV1::PanobellaExchange { path: None },
            "iter {i}"
        );
        assert_eq!(
            loaded.locks,
            panobella_core::lens::LensLocks::default(),
            "iter {i}"
        );
        assert_eq!(
            loaded.priors,
            panobella_core::lens::LensPriors::default(),
            "iter {i}"
        );
        assert_eq!(loaded.kind, kind_enum, "iter {i}: kind survived");
        assert_eq!(loaded.params, params, "iter {i}: params survived");
    }
}

/// OpenCV export -> import preserves the nine modeled parameters exactly for
/// fuzzed (finite, positive-focal) profiles.
#[test]
fn opencv_roundtrip_preserves_fuzzed_params() {
    let mut rng = Lcg(SEED ^ 0x00C0_FFEE);
    for i in 0..ITERATIONS {
        let mut profile = fuzzed_profile(&mut rng, &format!("cv_{i}"));
        // Export is pinhole_radtan-only; pin both the profile kind and the
        // params kind (the importer reconstructs params with kind
        // PinholeRadtan, so equality only holds when the source agrees).
        profile.kind = LensModelKind::PinholeRadtan;
        profile.params.kind = LensModelKind::PinholeRadtan;

        let bytes = export_profile_to_opencv_json(&profile)
            .unwrap_or_else(|e| panic!("iter {i}: export failed: {e:#}"));
        let imported = import_profile_from_opencv_json(
            &bytes,
            "imported".to_string(),
            "Imported".to_string(),
            None,
        )
        .unwrap_or_else(|e| panic!("iter {i}: reimport failed: {e:#}"));
        assert_eq!(imported.params, profile.params, "iter {i}: params drifted");
        assert_eq!(
            imported.source,
            LensProfileSourceV1::OpenCv { path: None },
            "iter {i}"
        );
    }
}

/// payload_hash is metadata-blind (fuzzed metadata mutations never move it)
/// and payload-sensitive (every fuzzed parameter bump moves it).
#[test]
fn payload_hash_is_metadata_blind_and_payload_sensitive() {
    let mut rng = Lcg(SEED ^ 0xCAFE_BA5E);
    for i in 0..ITERATIONS {
        let a = fuzzed_profile(&mut rng, &format!("hash_{i}"));
        let mut b = a.clone();
        b.name = "Renamed".to_string();
        b.tags.push("other".to_string());
        b.created_at = None;
        b.updated_at = Some("later".to_string());
        b.source = LensProfileSourceV1::OpenCv {
            path: Some(PathBuf::from("/tmp/wherever.json")),
        };
        let ha = a.payload_hash().unwrap_or_else(|e| panic!("iter {i}: {e}"));
        let hb = b.payload_hash().unwrap_or_else(|e| panic!("iter {i}: {e}"));
        assert_eq!(ha, hb, "iter {i}: metadata moved the payload hash");

        // Bump one intrinsics coefficient at a time; each must move the hash.
        type ProfileBump = (&'static str, fn(&mut LensProfileV1));
        let bumps: [ProfileBump; 4] = [
            ("fx", |p| p.params.fx += 1.0),
            ("k1", |p| p.params.k1 += 1e-6),
            ("p2", |p| p.params.p2 += 1e-6),
            ("cy", |p| p.params.cy += 0.5),
        ];
        for (field, bump) in bumps {
            let mut c = a.clone();
            bump(&mut c);
            let hc = c.payload_hash().unwrap_or_else(|e| panic!("iter {i}: {e}"));
            assert_ne!(
                ha, hc,
                "iter {i}: {field} bump did not move the payload hash"
            );
        }
    }
}

/// Every validate_basic guard rejects with an actionable message naming the
/// violated field (fuzzed bad values, fixed guards).
#[test]
fn malformed_profiles_are_rejected_with_actionable_errors() {
    let mut rng = Lcg(SEED ^ 0x00BA_DA55);
    for i in 0..ITERATIONS {
        let mut p = fuzzed_profile(&mut rng, &format!("bad_{i}"));

        p.version = 2;
        let err = format!("{:#}", p.validate_basic().unwrap_err());
        assert!(
            err.contains("unsupported lens profile version 2"),
            "iter {i}: {err}"
        );

        p.version = 1;
        p.id = "   ".to_string();
        let err = format!("{:#}", p.validate_basic().unwrap_err());
        assert!(err.contains("id must be non-empty"), "iter {i}: {err}");

        p.id = format!("bad_{i}");
        p.params.fx = 0.0;
        let err = format!("{:#}", p.validate_basic().unwrap_err());
        assert!(
            err.contains("fx/fy must be finite and > 0"),
            "iter {i}: {err}"
        );

        p.params.fx = f64::NAN;
        let err = format!("{:#}", p.validate_basic().unwrap_err());
        assert!(
            err.contains("fx/fy must be finite and > 0"),
            "iter {i}: {err}"
        );

        p.params.fx = rng.f64_in(100.0, 5000.0);
        p.params.k1 = f64::INFINITY;
        let err = format!("{:#}", p.validate_basic().unwrap_err());
        assert!(
            err.contains("distortion parameters must be finite"),
            "iter {i}: {err}"
        );
    }

    // Rolling shutter guardrail: beyond +/-0.5 rad is rejected, inside is not.
    let mut rng = Lcg(SEED ^ 0x0012_0110);
    for i in 0..16 {
        let mut p = fuzzed_profile(&mut rng, &format!("rs_{i}"));
        let angle = rng.f64_in(0.05, 0.4);
        p.rolling_shutter = Some(panobella_core::lens::RollingShutterParamsV1 {
            enabled: true,
            scan_direction: panobella_core::lens::RollingShutterScanDirectionV1::TopToBottom,
            yaw_rad: angle,
            pitch_rad: 0.0,
            roll_rad: 0.0,
        });
        assert!(
            p.validate_basic().is_ok(),
            "iter {i}: inside guardrail rejected"
        );
        p.rolling_shutter.as_mut().unwrap().yaw_rad = 0.5 + angle;
        let err = format!("{:#}", p.validate_basic().unwrap_err());
        assert!(err.contains("+/-0.5 rad"), "iter {i}: {err}");
    }
}

/// Malformed OpenCV calibration JSON is rejected with messages naming the
/// offending matrix field, not a bare serde dump.
#[test]
fn malformed_opencv_json_is_rejected_with_actionable_errors() {
    let mut rng = Lcg(SEED ^ 0x00C0_0A0E);
    for i in 0..ITERATIONS {
        let fx = rng.f64_in(100.0, 5000.0);
        let ok_k = [[fx, 0.0, 3.5], [0.0, fx, 2.5], [0.0, 0.0, 1.0]];

        // dist_coeffs shorter than 5 names the expected count.
        let short = serde_json::json!({
            "camera_matrix": ok_k,
            "dist_coeffs": [0.1, 0.0, 0.0, 0.0],
        });
        let err = format!(
            "{:#}",
            import_profile_from_opencv_json(
                serde_json::to_vec(&short).unwrap().as_slice(),
                "x".into(),
                "x".into(),
                None
            )
            .unwrap_err()
        );
        assert!(
            err.contains("expected at least 5 coefficients"),
            "iter {i}: {err}"
        );

        // Singular K (K[2][2] == 0) is named explicitly.
        let singular = serde_json::json!({
            "camera_matrix": [[fx, 0.0, 3.5], [0.0, fx, 2.5], [0.0, 0.0, 0.0]],
            "dist_coeffs": [0.0, 0.0, 0.0, 0.0, 0.0],
        });
        let err = format!(
            "{:#}",
            import_profile_from_opencv_json(
                serde_json::to_vec(&singular).unwrap().as_slice(),
                "x".into(),
                "x".into(),
                None
            )
            .unwrap_err()
        );
        assert!(
            err.contains("bottom-right must be non-zero"),
            "iter {i}: {err}"
        );

        // Non-positive focal is named explicitly.
        let dead_focal = serde_json::json!({
            "camera_matrix": [[0.0, 0.0, 3.5], [0.0, 0.0, 2.5], [0.0, 0.0, 1.0]],
            "dist_coeffs": [0.0, 0.0, 0.0, 0.0, 0.0],
        });
        let err = format!(
            "{:#}",
            import_profile_from_opencv_json(
                serde_json::to_vec(&dead_focal).unwrap().as_slice(),
                "x".into(),
                "x".into(),
                None
            )
            .unwrap_err()
        );
        assert!(
            err.contains("fx/fy must be finite and > 0"),
            "iter {i}: {err}"
        );

        // Alias keys (K / D, camera_matrix / dist_coeffs) parse identically.
        let aliased = serde_json::json!({
            "K": ok_k,
            "D": [0.01, 0.02, 0.001, -0.001, 0.0],
        });
        let via_alias = import_profile_from_opencv_json(
            serde_json::to_vec(&aliased).unwrap().as_slice(),
            "alias".into(),
            "alias".into(),
            None,
        )
        .unwrap_or_else(|e| panic!("iter {i}: alias import failed: {e:#}"));
        let direct = import_profile_from_opencv_json(
            serde_json::to_vec(&serde_json::json!({
                "camera_matrix": ok_k,
                "dist_coeffs": [0.01, 0.02, 0.001, -0.001, 0.0],
            }))
            .unwrap()
            .as_slice(),
            "alias".into(),
            "alias".into(),
            None,
        )
        .unwrap_or_else(|e| panic!("iter {i}: direct import failed: {e:#}"));
        assert_eq!(via_alias.params, direct.params, "iter {i}: alias mismatch");
    }
}

/// Fuzzed profile sets: unique-id sets validate, and a duplicated id is named
/// in the error.
#[test]
fn profile_set_validation_names_duplicate_ids() {
    let mut rng = Lcg(SEED ^ 0x00DA_B10E);
    for i in 0..16 {
        let n = 1 + rng.below(6) as usize;
        let mut profiles = Vec::new();
        for j in 0..n {
            profiles.push(fuzzed_profile(&mut rng, &format!("set{i}_{j}")));
        }
        assert!(
            validate_profile_set(&profiles).is_ok(),
            "iter {i}: unique-id set rejected"
        );

        let victim = rng.below(n as u64) as usize;
        let mut dup = profiles[victim].clone();
        dup.name = "Twin".to_string();
        profiles.push(dup);
        let err = format!("{:#}", validate_profile_set(&profiles).unwrap_err());
        assert!(
            err.contains(&format!("duplicate lens profile id 'set{i}_{victim}'")),
            "iter {i}: {err}"
        );
    }
}

/// The v1 exchange envelope serializes with `version: 1` and round-trips
/// through serde_json::Value (the loader's actual entry format) unchanged.
#[test]
fn exchange_envelope_is_versioned_and_value_stable() {
    let mut rng = Lcg(SEED ^ 0xE09E_10DE);
    for i in 0..16 {
        let profile = fuzzed_profile(&mut rng, &format!("env_{i}"));
        let file = LensProfileExchangeFileV1 {
            version: 1,
            profile: profile.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).unwrap_or_else(|e| panic!("iter {i}: {e}"));
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("iter {i}: {e}"));
        assert_eq!(value["version"], 1, "iter {i}");
        let reparsed: LensProfileExchangeFileV1 =
            serde_json::from_value(value).unwrap_or_else(|e| panic!("iter {i}: {e}"));
        assert_eq!(reparsed, file, "iter {i}: envelope drifted");
        assert_eq!(reparsed.profile, profile, "iter {i}: profile drifted");
    }
}
