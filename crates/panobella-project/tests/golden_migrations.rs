use std::path::PathBuf;

use panobella_project::PanobellaProjectV1;

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("projects")
        .join(path)
}

#[test]
fn golden_projects_open_and_save_idempotently() {
    let fixtures = [
        "aura_project_v1_minimal.json",
        "aura_project_v1_stereo.json",
        "legacy_core_project_v1.json",
    ];

    for name in fixtures {
        let src = fixture(name);
        let p = PanobellaProjectV1::load_json(&src)
            .unwrap_or_else(|e| panic!("{name}: load failed: {e:#}"));

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("project.json");
        p.save_json(&out).unwrap();
        let a = std::fs::read_to_string(&out).unwrap();
        let p2 = PanobellaProjectV1::load_json(&out).unwrap();
        p2.save_json(&out).unwrap();
        let b = std::fs::read_to_string(&out).unwrap();
        assert_eq!(a, b, "{name}: open+save must be idempotent");
    }
}

/// Byte-identity pin for the input lens-model fields (`LensParams.kind` /
/// `fisheye`, serde-defaulted): existing projects must serialize exactly as
/// before. A lens group at the serde default must NOT carry the new fields in
/// the project JSON (absence = byte-identity with the historical
/// serialization; the LensParams-level byte-exact pin lives in
/// `lens::model::tests::lens_params_serde_legacy_defaults_and_omission`), and
/// a fisheye group carries them explicitly.
#[test]
fn lens_model_fields_preserve_project_serialization() {
    use panobella_core::lens::{
        FisheyeCircleParams, FisheyeFormat, LensGroup, LensModelKind, LensParams,
    };

    let src = fixture("aura_project_v1_minimal.json");
    let mut p = PanobellaProjectV1::load_json(&src).unwrap();
    assert!(p.lens_groups.is_empty());
    p.lens_groups.push(LensGroup {
        id: "lg0".to_string(),
        kind: LensModelKind::PinholeRadtan,
        params: LensParams::from_image_size_default(6000, 4000),
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    });

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("project.json");
    p.save_json(&out).unwrap();
    let legacy: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap())
        .expect("saved project parses");
    // NOTE: `LensGroup.kind` (schema authority) always serialized and keeps
    // doing so; the byte-identity claim is about the nested `LensParams`
    // object gaining no new fields at the serde default.
    let params_keys = |doc: &serde_json::Value| -> Vec<String> {
        doc["lens_groups"][0]["params"]
            .as_object()
            .expect("params object")
            .keys()
            .cloned()
            .collect()
    };
    let legacy_params = params_keys(&legacy);
    assert!(
        !legacy_params.contains(&"kind".to_string())
            && !legacy_params.contains(&"fisheye".to_string()),
        "default lens params must not serialize 'kind'/'fisheye' (byte-identity with the historical serialization); keys: {legacy_params:?}"
    );

    // Switching the group to the fisheye model (the Lens Settings dropdown /
    // factory lens-DB apply path): a circular 180° group equals the
    // FisheyeCircleParams serde default, so the fisheye params stay omitted
    // (compact form) while the model kind serializes — and the roundtrip
    // reloads the same model because the default IS circular/180°.
    panobella_project::lens_db::set_lens_group_model(
        &mut p.lens_groups[0],
        LensModelKind::FisheyeEquidistant,
        FisheyeCircleParams {
            format: FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        },
        Some((6000, 4000)),
    );
    p.save_json(&out).unwrap();
    let circular: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap())
        .expect("saved project parses");
    assert_eq!(
        circular["lens_groups"][0]["params"]["kind"],
        serde_json::json!("FisheyeEquidistant"),
        "fisheye lens groups must serialize their model kind"
    );
    assert!(
        circular["lens_groups"][0]["params"]
            .get("fisheye")
            .is_none(),
        "circular/180° equals the serde default and stays omitted (byte-identity convention)"
    );
    let reloaded = PanobellaProjectV1::load_json(&out).unwrap();
    assert_eq!(
        reloaded.lens_groups[0].kind,
        LensModelKind::FisheyeEquidistant
    );
    assert_eq!(
        reloaded.lens_groups[0].params.kind,
        LensModelKind::FisheyeEquidistant
    );
    assert_eq!(
        reloaded.lens_groups[0].params.fisheye.format,
        FisheyeFormat::Circular
    );
    assert!((reloaded.lens_groups[0].params.fisheye.fov_deg - 180.0).abs() < 1e-9);

    // A NON-default circle (full-frame, 210°) serializes both fisheye fields
    // explicitly and roundtrips.
    panobella_project::lens_db::set_lens_group_model(
        &mut p.lens_groups[0],
        LensModelKind::FisheyeEquidistant,
        FisheyeCircleParams {
            format: FisheyeFormat::Fullframe,
            fov_deg: 210.0,
            fisheye_factor: 0.0,
        },
        Some((6000, 4000)),
    );
    p.save_json(&out).unwrap();
    let fullframe: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap())
            .expect("saved project parses");
    assert_eq!(
        fullframe["lens_groups"][0]["params"]["fisheye"]["format"],
        serde_json::json!("Fullframe"),
        "non-default fisheye lens groups must serialize the image-circle format"
    );
    assert_eq!(
        fullframe["lens_groups"][0]["params"]["fisheye"]["fov_deg"],
        serde_json::json!(210.0),
        "non-default fisheye lens groups must serialize the image-circle fov"
    );
    let reloaded = PanobellaProjectV1::load_json(&out).unwrap();
    assert_eq!(
        reloaded.lens_groups[0].params.fisheye.format,
        FisheyeFormat::Fullframe
    );
    assert!((reloaded.lens_groups[0].params.fisheye.fov_deg - 210.0).abs() < 1e-9);
}

#[test]
fn legacy_fixture_migrates_to_v1_with_images() {
    let src = fixture("legacy_core_project_v1.json");
    let p = PanobellaProjectV1::load_json(&src).unwrap();
    assert_eq!(p.version, 1);
    assert_eq!(p.images.len(), 2);
    assert_eq!(p.images[0].id, 0);
    assert_eq!(p.images[1].id, 1);
}

#[test]
fn stereo_fixture_roundtrips_stereo_fields() {
    let src = fixture("aura_project_v1_stereo.json");
    let p = PanobellaProjectV1::load_json(&src).unwrap();
    let stereo = p.stereo.as_ref().expect("stereo settings");
    assert!(stereo.enabled);
    assert_eq!(stereo.left_slot_id, "left");
    assert_eq!(stereo.right_slot_id, "right");
    assert_eq!(p.output.stereo_layout, "sbs");
    assert!(p.rig.is_some());
}

#[test]
fn unsupported_downgrade_is_detected_and_explained() {
    let src = fixture("aura_project_v999_unsupported.json");
    let err = PanobellaProjectV1::load_json(&src).unwrap_err();
    let s = err.to_string();
    eprintln!("err={s}");
    let s = s.to_ascii_lowercase();
    assert!(s.contains("unsupported"), "{s}");
    assert!(s.contains("downgrade"), "{s}");
}
