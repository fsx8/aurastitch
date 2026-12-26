use std::path::PathBuf;

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("lens_db")
        .join(path)
}

#[test]
fn lens_db_fixture_v0_migrates_and_validates() {
    let db = aurastitch_project::lens_db::LensDatabaseV1::load_json(&fixture("lens_db_v0.json"))
        .unwrap();
    assert_eq!(db.version, 1);
    assert_eq!(db.entries.len(), 1);
    assert_eq!(db.entries[0].stable_id, "legacy-canon-24-70");
    assert_eq!(
        db.entries[0].variants[0].stable_id,
        "legacy-canon-24-70-default"
    );
}

#[test]
fn lens_db_fixture_v1_roundtrips_deterministically() {
    let db = aurastitch_project::lens_db::LensDatabaseV1::load_json(&fixture("lens_db_v1.json"))
        .unwrap();
    assert_eq!(db.version, 1);
    assert_eq!(db.entries[0].stable_id, "canon-r5-rf24-70");
    assert_eq!(db.entries[0].variants.len(), 2);

    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("lens-db.json");
    db.save_json(&out).unwrap();
    let roundtrip = aurastitch_project::lens_db::LensDatabaseV1::load_json(&out).unwrap();
    assert_eq!(roundtrip, db);
}
