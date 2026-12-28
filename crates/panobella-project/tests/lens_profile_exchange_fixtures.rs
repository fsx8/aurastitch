use std::path::PathBuf;

#[test]
fn lens_profile_exchange_fixture_v0_migrates_and_validates() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("lens_profiles")
        .join("profile_exchange_v0.json");
    let p = panobella_project::lens_profiles::load_exchange_profile_json(&path).unwrap();
    assert_eq!(p.version, 1);
    assert_eq!(p.id, "lp_legacy_001");
    assert_eq!(
        p.source,
        panobella_project::lens_profiles::LensProfileSourceV1::PanobellaExchange { path: None }
    );
}

#[test]
fn lens_profile_exchange_fixture_v1_roundtrips() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("lens_profiles")
        .join("profile_exchange_v1.json");
    let p = panobella_project::lens_profiles::load_exchange_profile_json(&path).unwrap();
    assert_eq!(p.version, 1);
    assert_eq!(p.id, "lp_v1_001");
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out.json");
    panobella_project::lens_profiles::save_exchange_profile_json(&p, &out).unwrap();
    let p2 = panobella_project::lens_profiles::load_exchange_profile_json(&out).unwrap();
    assert_eq!(p, p2);
}
