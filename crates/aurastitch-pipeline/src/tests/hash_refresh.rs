//! Image content identity and its refresh.

use super::*;

/// Migration: an image carrying the legacy v1 prefix
/// algorithm (`sha256-first-1mb`) is re-hashed to the v2 full-content
/// algorithm on refresh EVEN when the file mtime is unchanged — the
/// algorithm-version mismatch itself triggers the refresh. The identity
/// change propagates to cache-key signatures and to the camera-solution
/// inputs fingerprint exactly once; a second refresh is a no-op
/// (refresh-once semantics, no repeated invalidation).
#[test]
fn v1_hash_migrates_to_v2_even_when_mtime_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    // Overwrite the tiny fixture PNG with a >1 MiB blob so the v1
    // digest genuinely covers only the prefix (refresh never decodes).
    let mut bytes = vec![0u8; 1024 * 1024 + 512];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i % 253) as u8;
    }
    std::fs::write(&a, &bytes).unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    // Record the real legacy v1 digest with hash_mtime equal to the
    // file's CURRENT mtime: the mtime fast path alone would skip this
    // image, so only the algorithm mismatch can (and must) refresh it.
    project.images[0].image.content_hash =
        Some(aurastitch_project::compute_image_hash_first_1mb(&a).unwrap());
    let mtime = std::fs::metadata(&a)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    project.images[0].image.hash_mtime = Some(aurastitch_project::image_mtime_key(&mtime));

    let sigs_before = image_sig_for_key(&project, &[]).unwrap();
    let fingerprint_before = aurastitch_project::camera_solution_inputs_hash(&project);

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2,
        "migration must record the v2 algorithm"
    );
    assert_eq!(
        refreshed.images[0].image.content_hash,
        Some(aurastitch_project::compute_image_hash_v2(&a).unwrap()),
        "the v2 digest must be exactly the full-content hash"
    );
    assert_eq!(
        refreshed.images[0].image.hash_mtime, project.images[0].image.hash_mtime,
        "migration preserves the unchanged file mtime"
    );

    // The one-time identity change invalidates v1-era cache signatures
    // and stored camera solutions (designed re-solve/re-render, not a
    // regression): a v1-era cache entry can never be served as v2.
    assert_ne!(
        sigs_before,
        image_sig_for_key(&refreshed, &[]).unwrap(),
        "v1-era cache signatures must not be served as v2"
    );
    assert_ne!(
        fingerprint_before,
        aurastitch_project::camera_solution_inputs_hash(&refreshed),
        "persisted camera-solution fingerprint must change across the migration"
    );

    // Hash-once / no repeated invalidation: the second refresh finds a
    // v2 image with an unchanged mtime and changes nothing.
    let refreshed2 = Pipeline::refresh_stale_image_hashes(&proj_dir, &refreshed);
    assert_eq!(
        image_sig_for_key(&refreshed2, &[]).unwrap(),
        image_sig_for_key(&refreshed, &[]).unwrap()
    );
    assert_eq!(
        refreshed2.images[0].image.content_hash,
        refreshed.images[0].image.content_hash
    );
}

/// Test helper: restore a file's mtime to the exact nanosecond value
/// (used to simulate a replacement file whose timestamps were copied
/// from the original, e.g. `touch -r`).
fn set_file_mtime_exact(path: &Path, mtime: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(mtime))
        .unwrap_or_else(|err| panic!("set mtime of {}: {err}", path.display()));
}

/// A replacement file whose mtime was RESTORED to the recorded value (e.g.
/// `touch -r`) with a DIFFERENT SIZE and different content must NOT reuse the
/// recorded digest. An earlier fast path keyed on the mtime alone and silently
/// reused the stale identity (demonstrated end-to-end: persisted camera
/// solution reused, BA skipped). The policy verifies the recorded SIZE too, so
/// the replacement is re-hashed and the identity changes.
#[test]
fn replaced_file_with_restored_mtime_and_different_size_is_rehashed() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    // Record the exact identity the current policy persists: v2 digest +
    // mtime + size, as a saving workflow (desktop save, CLI align) does.
    {
        let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
        let meta = std::fs::metadata(&a).unwrap();
        let mtime = meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        aurastitch_project::record_image_hash_v2(
            &mut project.images[0].image,
            h,
            Some(aurastitch_project::image_mtime_key(&mtime)),
            Some(meta.len()),
        );
    }
    let orig_mtime = std::fs::metadata(&a).unwrap().modified().unwrap();
    let sigs_before = image_sig_for_key(&project, &[]).unwrap();

    // Replace with a different-SIZE, different-content file and restore
    // the original mtime at nanosecond precision. Per-pixel noise keeps
    // the PNG byte size away from the solid-color original's.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(32, 16, |x, y| {
        image::Rgba([(x * 7 % 256) as u8, (y * 13 % 256) as u8, 0, 255])
    }))
    .save(&a)
    .unwrap();
    set_file_mtime_exact(&a, orig_mtime);
    assert_ne!(
        std::fs::metadata(&a).unwrap().len(),
        project.images[0].image.hash_size.unwrap(),
        "replacement must have a different size for this scenario"
    );
    assert_eq!(
        std::fs::metadata(&a).unwrap().modified().unwrap(),
        orig_mtime
    );

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash,
        Some(aurastitch_project::compute_image_hash_v2(&a).unwrap()),
        "the restored-mtime replacement must be re-hashed, not reused from the hint"
    );
    assert_ne!(
        sigs_before[0].1,
        image_sig_for_key(&refreshed, &[]).unwrap()[0].1,
        "the cache signature must change so stale geometry/caches are invalidated"
    );

    // The re-hash records the fresh metadata; the next pass is a hint hit.
    let refreshed2 = Pipeline::refresh_stale_image_hashes(&proj_dir, &refreshed);
    assert_eq!(
        image_sig_for_key(&refreshed2, &[]).unwrap(),
        image_sig_for_key(&refreshed, &[]).unwrap()
    );
}

/// When the current bytes
/// CANNOT be verified (replaced by an unreadable entry — here a
/// directory in place of the file — or the read fails), the refresh must
/// NOT keep the previous digest as if current. The recorded identity is
/// dropped and the subsequent load fails loudly.
#[test]
fn unreadable_replacement_invalidates_instead_of_reusing_stale_digest() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
    let meta = std::fs::metadata(&a).unwrap();
    let mtime = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    aurastitch_project::record_image_hash_v2(
        &mut project.images[0].image,
        h,
        Some(aurastitch_project::image_mtime_key(&mtime)),
        Some(meta.len()),
    );

    // Replace the FILE with a DIRECTORY: stat succeeds (mtime exists)
    // but opening for hashing fails. Clear the recorded metadata so the
    // verification path is taken deterministically regardless of the
    // directory's own stat values.
    std::fs::remove_file(&a).unwrap();
    std::fs::create_dir(&a).unwrap();
    project.images[0].image.hash_mtime = None;
    project.images[0].image.hash_size = None;

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash, None,
        "a failed verification must drop the digest, never keep it as if current"
    );
    assert_eq!(refreshed.images[0].image.hash_mtime, None);
    assert_eq!(refreshed.images[0].image.hash_size, None);

    // Safe failure end to end: the load errors instead of producing a
    // render keyed on the stale identity.
    assert!(
        load_images_and_masks(&proj_dir, &refreshed).is_err(),
        "loading an unverifiable source must fail, not proceed with stale identity"
    );
}

/// Same safe-failure contract when the file is MISSING entirely.
#[test]
fn removed_source_image_invalidates_identity_and_load_fails() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
    aurastitch_project::record_image_hash_v2(&mut project.images[0].image, h, None, None);

    std::fs::remove_file(&a).unwrap();
    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash, None,
        "a missing source must drop the recorded digest"
    );
    assert!(load_images_and_masks(&proj_dir, &refreshed).is_err());
}

/// The refresh works on an in-memory
/// clone; a v1 project FILE is re-migrated on EVERY independent open
/// until a saving workflow persists the refreshed identities. After a
/// save of the refreshed project, the next open takes the metadata hint
/// (no re-hash).
#[test]
fn repeated_reopen_of_unsaved_v1_project_migrates_once_per_open_and_persists_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    // >1 MiB blob so the v1 prefix digest genuinely differs from v2.
    let mut bytes = vec![0u8; 1024 * 1024 + 512];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    std::fs::write(&a, &bytes).unwrap();

    let project_path = proj_dir.join("project.aurastitch.json");
    let mut disk_project = minimal_project(&proj_dir);
    disk_project.images.truncate(1);
    disk_project.images[0].image.content_hash =
        Some(aurastitch_project::compute_image_hash_first_1mb(&a).unwrap());
    disk_project.images[0].image.hash_algorithm =
        aurastitch_project::HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
    let mtime = std::fs::metadata(&a)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    disk_project.images[0].image.hash_mtime = Some(aurastitch_project::image_mtime_key(&mtime));
    disk_project.save_json(&project_path).unwrap();

    // Open 1 (independent load from disk): migrates v1 -> v2 in memory.
    let loaded1 = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    let refreshed1 = Pipeline::refresh_stale_image_hashes(&proj_dir, &loaded1);
    assert_eq!(
        refreshed1.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2
    );

    // Persistence gap (characterized): the pipeline never writes project
    // files, so the FILE still carries the v1 digest.
    let reread = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    assert_eq!(
        reread.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_PREFIX_1MB_V1,
        "without a saving workflow the migration is not persisted and repeats per open"
    );

    // Open 2 (independent): migrates again — once per operation.
    let refreshed2 = Pipeline::refresh_stale_image_hashes(&proj_dir, &reread);
    assert_eq!(
        refreshed2.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2
    );
    assert_eq!(
        refreshed2.images[0].image.content_hash, refreshed1.images[0].image.content_hash,
        "the migration is deterministic"
    );

    // The saving workflow persists the refreshed identities; the next
    // open takes the metadata hint (no re-hash).
    refreshed1.save_json(&project_path).unwrap();
    let loaded3 = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    assert_eq!(
        loaded3.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2
    );
    assert!(loaded3.images[0].image.hash_size.is_some());
    let refreshed3 = Pipeline::refresh_stale_image_hashes(&proj_dir, &loaded3);
    assert_eq!(
        refreshed3.images[0].image.content_hash, refreshed1.images[0].image.content_hash,
        "saved v2+size identity must warm-skip"
    );
    assert_eq!(
        refreshed3.images[0].image.hash_mtime, loaded3.images[0].image.hash_mtime,
        "hint hit must not rewrite the identity"
    );
}

/// Hash/decode race guard: a replacement that lands between the identity
/// refresh and the completed decode must fail the operation, never
/// render new pixels under the old identity.
#[test]
fn mid_load_source_replacement_fails_the_operation() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
    let meta = std::fs::metadata(&a).unwrap();
    let mtime = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    aurastitch_project::record_image_hash_v2(
        &mut project.images[0].image,
        h,
        Some(aurastitch_project::image_mtime_key(&mtime)),
        Some(meta.len()),
    );
    let orig_mtime = std::fs::metadata(&a).unwrap().modified().unwrap();

    // Control: untouched file passes the guard.
    Pipeline::verify_loaded_images_match_recorded_identity(&proj_dir, &project).unwrap();

    // Replacement inside the refresh -> decode window (mtime restored,
    // different size): the guard must fail the operation.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(32, 16, |x, y| {
        image::Rgba([0, (x * 11 % 256) as u8, (y * 5 % 256) as u8, 255])
    }))
    .save(&a)
    .unwrap();
    set_file_mtime_exact(&a, orig_mtime);
    let err = Pipeline::verify_loaded_images_match_recorded_identity(&proj_dir, &project)
        .expect_err("mid-load replacement must be rejected");
    assert!(
        err.to_string()
            .contains("changed while the project was being loaded"),
        "unexpected error: {err}"
    );

    // Missing file also fails the guard.
    std::fs::remove_file(&a).unwrap();
    assert!(Pipeline::verify_loaded_images_match_recorded_identity(&proj_dir, &project).is_err());
}

/// Derived identities — the HDR bracket merge stores synthetic digests
/// under a non-file algorithm — must never be re-hashed from disk by the
/// refresh (it would replace the merged-bracket key with one image's
/// file digest).
#[test]
fn synthetic_bracket_identity_is_never_refreshed() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.images[0].image.content_hash = Some("bracket:xyz".into());
    project.images[0].image.hash_algorithm = "synthetic-bracket".into();
    project.images[0].image.hash_mtime = None;

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash.as_deref(),
        Some("bracket:xyz")
    );
    assert_eq!(
        refreshed.images[0].image.hash_algorithm,
        "synthetic-bracket"
    );
    assert!(refreshed.images[0].image.hash_mtime.is_none());
}

/// The inputs hash is deterministic for the same project and sensitive to
/// both control-point edits and image content changes.
#[test]
fn camera_solution_inputs_hash_is_deterministic_and_sensitive() {
    let project = two_image_project_with_cps();
    let h1 = aurastitch_project::camera_solution_inputs_hash(&project);
    let h2 = aurastitch_project::camera_solution_inputs_hash(&project);
    assert_eq!(h1, h2, "same inputs must hash identically");

    let mut cp_edited = project.clone();
    if let Some(aurastitch_core::control_points::ControlPoints::V1(v1)) =
        cp_edited.control_points.as_mut()
    {
        v1.points[0].point_j[1] += 1.0;
    }
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&cp_edited),
        h1,
        "CP edit must change the hash"
    );

    let mut img_edited = project.clone();
    img_edited.images[0].image.content_hash = Some("different".to_string());
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&img_edited),
        h1,
        "image content change must change the hash"
    );

    // Solve-configuration edits must invalidate the stored solution too:
    // optimize toggles (optimize_viewpoint selects the translation-capable
    // V2 path), lens-group reassignment, and sequence pose locks all feed
    // the solve the poses came from.
    let mut opt_edited = project.clone();
    let mut opt = opt_edited.optimize.clone().unwrap_or_default();
    opt.optimize_viewpoint = true;
    opt_edited.optimize = Some(opt);
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&opt_edited),
        h1,
        "optimize edit must change the hash"
    );

    let mut group_edited = project.clone();
    group_edited.images[1].lens_group_id = Some("lg1".to_string());
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&group_edited),
        h1,
        "lens-group reassignment must change the hash"
    );

    let mut seq_edited = project.clone();
    seq_edited.sequence = Some(Default::default());
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&seq_edited),
        h1,
        "sequence edit must change the hash"
    );
}
