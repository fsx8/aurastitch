//! Input loading: decode, bracket detection/merge, content-hash identity
//! refresh and verification, CA pre-correction and patch asset resolution.

use super::*;

pub(crate) fn image_decode_version(
    project: &aurastitch_project::AuraProjectV1,
    index: usize,
) -> Option<&'static str> {
    let image = &project.images[index].image;
    if aurastitch_core::raw::RawProcessor::is_raw(&image.path) {
        return Some(RAW_COLOR_DECODE_VERSION);
    }
    // Response curves are calibrated against the original encoded samples.
    let custom_response = Pipeline::response_mode_is_emor(project)
        || (project.photometric.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None
            && project
                .effective_response_curve_asset_for_image(index as u32)
                .is_some());
    (project.output.input_assume != "linear"
        && image.hash_algorithm != "synthetic-bracket"
        && !custom_response)
        .then_some(RASTER_COLOR_DECODE_VERSION)
}

pub fn load_images_and_masks(
    project_dir: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> anyhow::Result<(
    Vec<image::DynamicImage>,
    BTreeMap<u32, MaskImage>,
    SensorClippingMaps,
)> {
    load_images_and_masks_watched(project_dir, project, &|| Ok(()), &|| {})
}

/// `before` runs before each photo and can stop the rest; `after` when one is
/// decoded.
fn load_images_and_masks_watched(
    project_dir: &Path,
    project: &aurastitch_project::AuraProjectV1,
    before: &(dyn Fn() -> anyhow::Result<()> + Sync),
    after: &(dyn Fn() + Sync),
) -> anyhow::Result<(
    Vec<image::DynamicImage>,
    BTreeMap<u32, MaskImage>,
    SensorClippingMaps,
)> {
    // Decode inputs on the rayon pool, in project order (2026-12-03
    // render-speed work): each decode is a pure per-file operation, so the
    // collected Vec is byte-identical to the historical sequential loop;
    // DNG-heavy sets previously decoded their sources one after another
    // (0.2-1.7 s per RAW). The transient decode workspace is one per
    // worker; decoded results are the same set the sequential loop held.
    use rayon::prelude::*;
    let decoded: Vec<_> = project
        .images
        .par_iter()
        .enumerate()
        .map(|(index, img)| {
            before()?;
            let p = resolve_project_path(project_dir, &img.image.path);

            let decoded = if aurastitch_core::raw::RawProcessor::is_raw(&p) {
                let (image, clipping) =
                    aurastitch_core::raw::RawProcessor::process_to_f32_with_sensor_clipping(
                        &p,
                        &project.photometric.raw_preprocess,
                        img.embedded_lens_profile.as_ref(),
                        project.photometric.saturation_threshold.max(0.0),
                    )?;
                (image, Some(std::sync::Arc::new(clipping)))
            } else {
                let image =
                    if image_decode_version(project, index) == Some(RASTER_COLOR_DECODE_VERSION) {
                        aurastitch_core::input::load_color_raster(&p)?
                    } else {
                        aurastitch_core::input::load_image(&p)?
                    };
                (image, None)
            };
            after();
            Ok::<_, anyhow::Error>(decoded)
        })
        .collect();
    let mut images = Vec::with_capacity(project.images.len());
    let mut sensor_clipping: SensorClippingMaps = Vec::with_capacity(project.images.len());
    for result in decoded {
        let (image, clipping) = result?;
        images.push(image);
        sensor_clipping.push(clipping);
    }

    let mut masks = BTreeMap::new();
    for (id, mr) in &project.masks {
        let idx = *id as usize;
        let (expected_w, expected_h) =
            images.get(idx).map(|img| img.dimensions()).ok_or_else(|| {
                aurastitch_core::Error::InvalidProjectFile {
                    message: format!("mask references unknown image id={id}"),
                }
            })?;
        let p = resolve_project_path(project_dir, &mr.path);
        let img = aurastitch_core::input::load_image(&p)?;
        if img.width() != expected_w || img.height() != expected_h {
            return Err(aurastitch_core::Error::InvalidProjectFile {
                message: format!(
                    "mask for image id={id} has wrong dimensions {}x{} expected {expected_w}x{expected_h}",
                    img.width(),
                    img.height()
                ),
            }
            .into());
        }
        masks.insert(*id, MaskImage::from_image_rgb(&img));
    }

    Ok((images, masks, sensor_clipping))
}

/// Hash the photos that have no digest yet, as newly added ones do. Without
/// one, every cache key would hash the decoded pixels instead: seconds for a
/// few RAW files.
fn record_missing_hashes(
    project_dir: &Path,
    project: &mut aurastitch_project::AuraProjectV1,
    before: &(dyn Fn() -> anyhow::Result<()> + Sync),
) -> anyhow::Result<()> {
    use rayon::prelude::*;
    project
        .images
        .par_iter_mut()
        .map(|i| &mut i.image)
        .filter(|image| image.content_hash.is_none())
        .try_for_each(|image| {
            before()?;
            let path = resolve_project_path(project_dir, &image.path);
            let stat = std::fs::metadata(&path).ok();
            let mtime = stat
                .as_ref()
                .and_then(|s| s.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|t| aurastitch_project::image_mtime_key(&t));
            // A file that cannot be read fails in the decode, which names it.
            if let (Some(stat), Ok(hash)) = (stat, aurastitch_project::compute_image_hash_v2(&path))
            {
                aurastitch_project::record_image_hash_v2(image, hash, mtime, Some(stat.len()));
            }
            Ok(())
        })
}

pub(crate) fn resolve_project_path(project_dir: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        project_dir.join(p)
    }
}

pub(crate) fn resolve_external_patch_assets(
    project_dir: &Path,
    patches: &mut [aurastitch_core::patch::Patch],
) {
    for p in patches {
        if let aurastitch_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            resolved_rgb_path,
            resolved_alpha_path,
            ..
        } = &mut p.source
        {
            *resolved_rgb_path = Some(resolve_project_path(project_dir, rgb_path));
            *resolved_alpha_path = alpha_path
                .as_ref()
                .map(|ap| resolve_project_path(project_dir, ap));
        }
    }
}

pub(crate) fn apply_ca_to_images(
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
    by_lens_group: &BTreeMap<String, aurastitch_core::color::ChromaticAberrationParams>,
    input_decode: aurastitch_core::color::InputDecodePolicy,
) -> Vec<image::DynamicImage> {
    let n = images
        .len()
        .min(cameras.len())
        .min(obs_schema.image_lens_group_ids.len());
    let mut out = Vec::with_capacity(images.len());
    for i in 0..images.len() {
        if i >= n {
            out.push(images[i].clone());
            continue;
        }
        let gid = &obs_schema.image_lens_group_ids[i];
        let Some(ca) = by_lens_group.get(gid).copied() else {
            out.push(images[i].clone());
            continue;
        };
        if !ca.enabled {
            out.push(images[i].clone());
            continue;
        }
        let Some(lens) = cameras[i].lens else {
            out.push(images[i].clone());
            continue;
        };

        let corrected = match &images[i] {
            image::DynamicImage::ImageRgb32F(rgb32f) => {
                let res = aurastitch_core::color::ca::apply_chromatic_aberration_correction_rgb32f(
                    rgb32f, &lens, &ca,
                );
                image::DynamicImage::ImageRgb32F(res)
            }
            _ => {
                let rgba = images[i].to_rgba8();
                let res = aurastitch_core::color::apply_chromatic_aberration_correction_rgba8(
                    &rgba,
                    &lens,
                    &ca,
                    input_decode,
                );
                image::DynamicImage::ImageRgba8(res)
            }
        };
        out.push(corrected);
    }
    out
}

impl Pipeline {
    /// Automatically detects bracketed sets based on capture time and exposure metadata.
    ///
    /// Returns the number of bracketed sets found.
    pub fn auto_detect_brackets(
        &self,
        project: &mut aurastitch_project::AuraProjectV1,
    ) -> anyhow::Result<u32> {
        if project.images.is_empty() {
            return Ok(0);
        }

        // 1. Ensure all images have exposure_value populated if possible.
        for img in &mut project.images {
            if img.exposure_value.is_none() {
                if let Some(exif) = &img.exif {
                    if let (Some(t), Some(n), Some(iso)) =
                        (exif.exposure_time, exif.f_number, exif.iso)
                    {
                        // Relative linear exposure scale: (t / N^2) * (ISO / 100)
                        let scale = (t / (n * n)) * (iso as f64 / 100.0);
                        img.exposure_value = Some(scale as f32);
                    }
                }
            }
        }

        // 2. Group by time proximity.
        // We assume images are mostly in capture order.
        // A "bracket" is a set of images taken very close to each other (e.g. <= 5s)
        // with at least two distinct exposure values.

        fn parse_exif_time(
            img: &aurastitch_project::ProjectImageV1,
        ) -> Option<chrono::NaiveDateTime> {
            img.exif
                .as_ref()
                .and_then(|e| e.capture_time.as_ref())
                .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S").ok())
        }

        fn is_distinct_exposure(a: f32, b: f32) -> bool {
            let diff = (a - b).abs();
            let max = a.abs().max(b.abs());
            if max > 1e-9 {
                (diff / max) >= 0.05
            } else {
                diff >= 1e-9
            }
        }

        // Clear any previous bracket labels; we only label true brackets.
        for img in &mut project.images {
            img.bracket_id = None;
        }

        let mut bracket_count = 0u32;
        let mut i = 0usize;
        while i < project.images.len() {
            let Some(t0) = parse_exif_time(&project.images[i]) else {
                i += 1;
                continue;
            };

            let mut group: Vec<usize> = vec![i];
            let mut j = i + 1;
            while j < project.images.len() {
                let Some(tj) = parse_exif_time(&project.images[j]) else {
                    break;
                };
                let dt = tj.signed_duration_since(t0).num_seconds().abs();
                if dt > 5 {
                    break;
                }
                group.push(j);
                j += 1;
            }

            let mut evs: Vec<f32> = group
                .iter()
                .filter_map(|&k| project.images[k].exposure_value)
                .collect();
            evs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            evs.dedup_by(|a, b| !is_distinct_exposure(*a, *b));
            let is_bracket = group.len() >= 2 && evs.len() >= 2;

            if is_bracket {
                bracket_count += 1;
                let bid = format!("b{bracket_count}");
                for &k in &group {
                    project.images[k].bracket_id = Some(bid.clone());
                }
                i = j;
            } else {
                i += 1;
            }
        }

        Ok(bracket_count)
    }

    pub(crate) fn group_images_by_bracket(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> Vec<Vec<usize>> {
        // Bracket IDs are only meaningful when an HDR workflow is enabled. When HDR is off, ignore
        // any bracket labels (e.g. from auto-detect) to keep indices/IDs stable.
        if project.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::None {
            return (0..project.images.len()).map(|i| vec![i]).collect();
        }

        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut no_bracket_images = Vec::new();

        for (idx, img) in project.images.iter().enumerate() {
            if let Some(bid) = &img.bracket_id {
                groups.entry(bid.clone()).or_default().push(idx);
            } else {
                no_bracket_images.push(vec![idx]);
            }
        }

        let mut result: Vec<Vec<usize>> = groups.into_values().collect();
        for g in &mut result {
            g.sort();
        }
        result.extend(no_bracket_images);
        // Sort by the first image index in each group to maintain order
        result.sort_by_key(|g| g[0]);
        result
    }

    /// [`Self::load_and_merge_images`] for a project without merged brackets,
    /// which returns at once when `cancelled` says so. A RAW decode takes up
    /// to two seconds and cannot be interrupted, so it runs on a thread of its
    /// own: what is under way then is finished there and dropped.
    pub(crate) fn load_images_until_cancelled(
        &self,
        project_dir: &Path,
        project: &aurastitch_project::AuraProjectV1,
        cancelled: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(usize, usize),
    ) -> anyhow::Result<LoadedImagesAndMasks> {
        use std::sync::mpsc;
        let total = project.images.len();
        let groups = (0..total).map(|i| vec![i]).collect();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (send, receive) = mpsc::channel();
        let (dir, project, stopped) = (project_dir.to_path_buf(), project.clone(), stop.clone());
        std::thread::spawn(move || {
            let loaded = (|| {
                let before = || {
                    if stopped.load(Ordering::Relaxed) {
                        return Err(anyhow::Error::new(aurastitch_core::Error::Cancelled));
                    }
                    Ok(())
                };
                let after = || drop(send.send(None));
                let mut project = Self::refresh_stale_image_hashes(&dir, &project);
                record_missing_hashes(&dir, &mut project, &before)?;
                let (images, masks, clipping) =
                    load_images_and_masks_watched(&dir, &project, &before, &after)?;
                Self::verify_loaded_images_match_recorded_identity(&dir, &project)?;
                Ok((images, masks, groups, project, clipping))
            })();
            // Nobody listens any more after a cancel.
            let _ = send.send(Some(loaded));
        });
        let mut done = 0;
        progress(done, total);
        loop {
            if cancelled() {
                stop.store(true, Ordering::Relaxed);
                return Err(anyhow::Error::new(aurastitch_core::Error::Cancelled));
            }
            match receive.recv_timeout(std::time::Duration::from_millis(20)) {
                Ok(Some(loaded)) => return loaded,
                Ok(None) => {
                    done += 1;
                    progress(done, total);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    anyhow::bail!("reading the photos stopped unexpectedly")
                }
            }
        }
    }

    pub(crate) fn load_and_merge_images(
        &self,
        project_dir: &Path,
        project: &aurastitch_project::AuraProjectV1,
    ) -> anyhow::Result<LoadedImagesAndMasks> {
        self.load_and_merge_images_impl(project_dir, project)
    }

    pub(crate) fn load_and_merge_images_impl(
        &self,
        project_dir: &Path,
        project: &aurastitch_project::AuraProjectV1,
    ) -> anyhow::Result<LoadedImagesAndMasks> {
        let mut project = Self::refresh_stale_image_hashes(project_dir, project);
        // Registration reuse requires verified identities even for unsaved or
        // legacy projects that have no digest. Materialize only RAW bracket
        // members, once per source path, before decode; the normal post-decode
        // stat guard below then covers the hash-to-decode window.
        let mut identity_project = (project.photometric.hdr_workflow
            == aurastitch_core::hdr::HdrWorkflow::MergeToHdr)
            .then(|| project.clone());
        if let Some(identity_project) = identity_project.as_mut() {
            let groups = self.group_images_by_bracket(identity_project);
            let mut materialized = BTreeMap::new();
            for group in &groups {
                if group.len() < 2
                    || !group.iter().all(|&i| {
                        aurastitch_core::raw::RawProcessor::is_raw(
                            &identity_project.images[i].image.path,
                        )
                    })
                {
                    continue;
                }
                for &i in group {
                    let image = &mut identity_project.images[i].image;
                    if image.content_hash.is_some()
                        || !aurastitch_project::is_known_image_hash_algorithm(&image.hash_algorithm)
                    {
                        continue;
                    }
                    let path = project_dir.join(&image.path);
                    let identity = materialized.entry(path.clone()).or_insert_with(|| {
                        let stat = std::fs::metadata(&path).ok()?;
                        let mtime = stat
                            .modified()
                            .ok()?
                            .duration_since(std::time::UNIX_EPOCH)
                            .ok()?;
                        let hash = aurastitch_project::compute_image_hash_v2(&path).ok()?;
                        Some((
                            hash,
                            aurastitch_project::image_mtime_key(&mtime),
                            stat.len(),
                        ))
                    });
                    if let Some((hash, mtime, size)) = identity {
                        aurastitch_project::record_image_hash_v2(
                            image,
                            hash.clone(),
                            Some(*mtime),
                            Some(*size),
                        );
                    }
                }
            }
        }
        let decode_start = Instant::now();
        let (all_images, all_masks, source_clipping) =
            load_images_and_masks(project_dir, &project)?;
        tracing::debug!(
            elapsed_ms = decode_start.elapsed().as_secs_f64() * 1000.0,
            "HDR source decode and masks"
        );
        // Hash/decode race guard: fail safe if any source changed between the
        // identity refresh and the completed decode (see the fn docs).
        Self::verify_loaded_images_match_recorded_identity(
            project_dir,
            identity_project.as_ref().unwrap_or(&project),
        )?;
        let groups = self.group_images_by_bracket(&project);

        if project.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::None {
            return Ok((all_images, all_masks, groups, project, source_clipping));
        }

        let input_decode = match project.output.input_assume.as_str() {
            "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        };

        let mut merged_images = Vec::with_capacity(groups.len());
        let mut merged_masks = BTreeMap::new();
        let mut image_transforms = vec![bracket_alignment::IDENTITY; project.images.len()];

        for (merged_idx, group) in groups.iter().enumerate() {
            if group.len() == 1 {
                let image_idx = group[0];
                let image = &all_images[image_idx];
                let maybe_curve =
                    project.effective_response_curve_asset_for_image(image_idx as u32);
                if let Some(curve) = maybe_curve {
                    merged_images.push(aurastitch_core::hdr::decode_image_with_response_curve(
                        image,
                        input_decode,
                        curve,
                    ));
                } else {
                    merged_images.push(image.clone());
                }
                if let Some(mask) = all_masks.get(&(group[0] as u32)) {
                    merged_masks.insert(merged_idx as u32, mask.clone());
                }
                continue;
            }

            let raw_group_images: Vec<&image::DynamicImage> =
                group.iter().map(|&i| &all_images[i]).collect();
            let exposure_values: Vec<f32> = group.iter().map(|&i| {
                let ev = project.images[i].exposure_value;
                if ev.is_none() {
                    tracing::warn!("image {} in bracket is missing 'exposure_value'; defaulting to 1.0 (HDR merge will be incorrect)", i);
                }
                ev.unwrap_or(1.0)
            }).collect();
            let response_curves: Vec<Option<aurastitch_core::hdr::ResponseCurveAssetV1>> = group
                .iter()
                .map(|&i| {
                    project
                        .effective_response_curve_asset_for_image(i as u32)
                        .cloned()
                })
                .collect();

            // Register only scene-linear HDR RAW brackets. Exposure fusion and
            // blend-plane workflows retain their existing sampling contract.
            let register = project.photometric.hdr_workflow
                == aurastitch_core::hdr::HdrWorkflow::MergeToHdr
                && group.iter().all(|&i| {
                    aurastitch_core::raw::RawProcessor::is_raw(&project.images[i].image.path)
                });
            let transforms = if register {
                let key = bracket_registration_key(
                    project_dir,
                    identity_project.as_ref().unwrap_or(&project),
                    group,
                );
                let cached = key
                    .as_ref()
                    .and_then(|key| self.bracket_transforms.lock().ok()?.get(key).cloned());
                if let Some(transforms) = cached {
                    tracing::debug!("reused HDR bracket registration");
                    transforms
                } else {
                    let (transforms, cacheable) = bracket_alignment::estimate(&raw_group_images);
                    if let (Some(key), true, Ok(mut cache)) =
                        (key, cacheable, self.bracket_transforms.lock())
                    {
                        // Bound memory and avoid accumulating old project versions.
                        if cache.len() >= 128 {
                            cache.clear();
                        }
                        cache.insert(key, transforms.clone());
                    }
                    transforms
                }
            } else {
                vec![bracket_alignment::IDENTITY; group.len()]
            };
            for (&idx, &transform) in group.iter().zip(&transforms) {
                image_transforms[idx] = transform;
            }
            let merge_start = Instant::now();
            let merged = match project.photometric.hdr_workflow {
                aurastitch_core::hdr::HdrWorkflow::MergeToHdr => {
                    let radiance = if register && project.photometric.hdr_raw_motion_rejection {
                        let clipping: Vec<_> = group
                            .iter()
                            .map(|&idx| source_clipping[idx].as_deref())
                            .collect();
                        aurastitch_core::hdr::merge_raw_to_radiance_with_sensor_clipping(
                            &raw_group_images,
                            &exposure_values,
                            input_decode,
                            Some(&response_curves),
                            Some(&transforms),
                            &clipping,
                        )?
                    } else {
                        aurastitch_core::hdr::merge_to_radiance_registered_refs(
                            &raw_group_images,
                            &exposure_values,
                            input_decode,
                            Some(&response_curves),
                            Some(&transforms),
                        )?
                    };
                    // Important: keep HDR merge scene-referred. Tone mapping is treated as a
                    // view transform and must not be baked into merged HDR images.
                    image::DynamicImage::ImageRgb32F(radiance)
                }
                aurastitch_core::hdr::HdrWorkflow::ExposureFusion => {
                    let group_images: Vec<image::DynamicImage> = group
                        .iter()
                        .map(|&i| {
                            let image = &all_images[i];
                            if let Some(curve) =
                                project.effective_response_curve_asset_for_image(i as u32)
                            {
                                aurastitch_core::hdr::decode_image_with_response_curve(
                                    image,
                                    input_decode,
                                    curve,
                                )
                            } else {
                                image.clone()
                            }
                        })
                        .collect();
                    aurastitch_core::hdr::exposure_fusion_with_decode(
                        &group_images,
                        input_decode,
                        1.0,
                        1.0,
                        1.0,
                    )?
                }
                _ => (*raw_group_images[0]).clone(),
            };
            tracing::debug!(
                group = merged_idx,
                elapsed_ms = merge_start.elapsed().as_secs_f64() * 1000.0,
                "HDR bracket merge"
            );
            merged_images.push(merged);

            // Transform masks into reference coordinates before union. An absent
            // source sample contributes no mask; the reference remains valid.
            let mut merged_mask: Option<MaskImage> = None;
            for (&img_idx, &transform) in group.iter().zip(&transforms) {
                if let Some(mask) = all_masks.get(&(img_idx as u32)) {
                    if transforms.iter().all(|&t| t == bracket_alignment::IDENTITY) {
                        if let Some(mm) = &mut merged_mask {
                            if mm.width == mask.width && mm.height == mask.height {
                                for (dst, &src) in mm.values.iter_mut().zip(&mask.values) {
                                    *dst = (*dst).max(src);
                                }
                            }
                        } else {
                            merged_mask = Some(mask.clone());
                        }
                        continue;
                    }
                    let (w, h) = raw_group_images[0].dimensions();
                    if mask.width != w || mask.height != h {
                        continue;
                    }
                    let mm = merged_mask.get_or_insert_with(|| MaskImage::new_empty(w, h));
                    for y in 0..h {
                        for x in 0..w {
                            let (sx, sy) = bracket_alignment::map(transform, x as f32, y as f32);
                            if sx < 0.0 || sy < 0.0 || sx > (w - 1) as f32 || sy > (h - 1) as f32 {
                                continue;
                            }
                            let src =
                                ((sy.round() as usize * w as usize) + sx.round() as usize) * 3;
                            let dst = (y as usize * w as usize + x as usize) * 3;
                            for c in 0..3 {
                                mm.values[dst + c] = mm.values[dst + c].max(mask.values[src + c]);
                            }
                        }
                    }
                }
            }
            if let Some(mask) = merged_mask {
                merged_masks.insert(merged_idx as u32, mask);
            }
        }

        // Control points and line endpoints are expressed in original member
        // coordinates; the merged raster uses the representative's coordinates.
        let control_point_image_ids = image_id_map_from_project(&project);
        if let Some(cps) = &mut project.control_points {
            match cps {
                aurastitch_core::control_points::ControlPoints::V1(v) => {
                    for p in &mut v.points {
                        if let Some(&t) = image_transforms.get(p.image_i as usize) {
                            bracket_alignment::inverse(t, &mut p.point_i);
                        }
                        if let Some(&t) = image_transforms.get(p.image_j as usize) {
                            bracket_alignment::inverse(t, &mut p.point_j);
                        }
                    }
                }
                aurastitch_core::control_points::ControlPoints::V2(v) => {
                    for p in &mut v.points {
                        if let Some(i) = p.image.resolve_index(Some(&control_point_image_ids)) {
                            if let Some(&t) = image_transforms.get(i as usize) {
                                let mut point = [p.x, p.y];
                                bracket_alignment::inverse(t, &mut point);
                                p.x = point[0];
                                p.y = point[1];
                            }
                        }
                    }
                }
            }
        }
        if let Some(lines) = &mut project.straighten_constraints {
            for line in lines {
                let (idx, a, b) = match line {
                    aurastitch_core::types::StraightenConstraint::VerticalLine {
                        image_idx,
                        point_a,
                        point_b,
                    }
                    | aurastitch_core::types::StraightenConstraint::HorizontalLine {
                        image_idx,
                        point_a,
                        point_b,
                    } => (*image_idx, point_a, point_b),
                };
                if let Some(&t) = image_transforms.get(idx as usize) {
                    bracket_alignment::inverse(t, a);
                    bracket_alignment::inverse(t, b);
                }
            }
        }
        // Merged bracket plates are HDR radiance (unbounded, no sensor clip
        // metadata): the radiometric solves keep the historical global
        // saturation behavior on them (documented HDR-without-metadata
        // policy; RAW single-exposure projects carry their per-source clip
        // flags through unchanged, including singleton groups).
        let merged_clipping: SensorClippingMaps = groups
            .iter()
            .map(|group| {
                if let [source] = group.as_slice() {
                    source_clipping[*source].clone()
                } else {
                    None
                }
            })
            .collect();
        Ok((
            merged_images,
            merged_masks,
            groups,
            project,
            merged_clipping,
        ))
    }

    /// Verify that recorded content identities still match the files on disk
    /// and re-hash or invalidate when they may not. Thin wrapper around
    /// [`aurastitch_project::refresh_image_hash_identities`], which owns the
    /// policy:
    ///
    /// - Filesystem metadata (mtime + size) is a performance HINT, never
    ///   proof of content. The recorded digest is reused without reading
    ///   bytes only when the recorded algorithm is `sha256-full-v2` AND the
    ///   recorded mtime AND recorded size all match the file's current stat.
    ///   Any mismatch, any legacy `sha256-first-1mb` digest (v1 -> v2
    ///   migration, once per image), or any read failure forces a full
    ///   re-hash of the fresh bytes.
    /// - A failed verification (missing/unreadable file, transient read
    ///   error) is a SAFE failure: the recorded digest is DROPPED, never
    ///   silently kept as if current. The subsequent decode then either
    ///   errors out (missing file) or the cache keys fall back to
    ///   decoded-pixel identity; a stored camera solution invalidates and
    ///   the workflow re-solves.
    /// - Refresh-once per image per operation: after a successful v2 + size
    ///   record, unchanged files take the metadata hint on subsequent
    ///   operations and never pay a second full hash.
    /// - Images without a recorded content hash, and images whose algorithm
    ///   is not a known file-content algorithm (e.g. the synthetic
    ///   bracket-merge digests), are left untouched — derived digests must
    ///   never be re-hashed from disk.
    pub(crate) fn refresh_stale_image_hashes(
        project_dir: &Path,
        project: &aurastitch_project::AuraProjectV1,
    ) -> aurastitch_project::AuraProjectV1 {
        let mut project = project.clone();
        let summary = aurastitch_project::refresh_image_hash_identities(project_dir, &mut project);
        if summary.rehashed_changed > 0 {
            tracing::info!(
                rehashed = summary.rehashed_changed,
                "source image content changed on disk since import (or legacy hash migrated); refreshing content hash"
            );
        }
        if summary.invalidated > 0 {
            tracing::warn!(
                invalidated = summary.invalidated,
                paths = %summary
                    .invalidated_paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                "could not verify source image identity; dropping the recorded digest (no stale reuse)"
            );
        }
        project
    }

    /// Hash/decode race guard: the refresh above
    /// hashes bytes at time T; the decode below reads the file again at
    /// T + delta. If the file is replaced in that window, the recorded
    /// identity would describe bytes we did NOT decode. Re-stat every
    /// verified image after the load and require the metadata that the
    /// recorded identity was validated against to still match; otherwise
    /// fail the operation — a SAFE failure (retry re-hashes), never a
    /// silently stale digest describing newer pixels. Images without a
    /// recorded identity are skipped (decoded-pixel signatures cover them).
    /// The window between this final stat and downstream pixel use remains a
    /// documented theoretical race; closing it fully would require hashing
    /// the exact decoded buffer.
    pub(crate) fn verify_loaded_images_match_recorded_identity(
        project_dir: &Path,
        project: &aurastitch_project::AuraProjectV1,
    ) -> anyhow::Result<()> {
        for info in &project.images {
            if info.image.content_hash.is_none()
                || !aurastitch_project::is_known_image_hash_algorithm(&info.image.hash_algorithm)
            {
                continue;
            }
            let abs = project_dir.join(&info.image.path);
            let stat = std::fs::metadata(&abs).map_err(|e| {
                anyhow::anyhow!(
                    "source image {} disappeared while the project was being loaded: {e}",
                    abs.display()
                )
            })?;
            let mtime = stat
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| aurastitch_project::image_mtime_key(&d));
            let size = stat.len();
            if info.image.hash_mtime.is_some()
                && info.image.hash_size.is_some()
                && (info.image.hash_mtime != mtime || info.image.hash_size != Some(size))
            {
                anyhow::bail!(
                    "source image {} changed while the project was being loaded; the decoded pixels may not match the recorded identity — retry the operation",
                    abs.display()
                );
            }
            // Identity recorded without mtime/size (hash materialized but
            // metadata not recorded) cannot be checked here; the refresh
            // fills both in on its pass, so verified identities always
            // carry them by this point.
        }
        Ok(())
    }

    pub(crate) fn remap_project_for_brackets(
        &self,
        project: &aurastitch_project::AuraProjectV1,
        groups: &[Vec<usize>],
    ) -> aurastitch_project::AuraProjectV1 {
        if project.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::None {
            return project.clone();
        }

        let mut new_project = project.clone();
        let mut new_images = Vec::with_capacity(groups.len());
        let mut old_to_merged = BTreeMap::new();

        for (merged_idx, group) in groups.iter().enumerate() {
            // Take the first image of each group as the representative for metadata and alignment
            let mut rep_img = project.images[group[0]].clone();
            rep_img.id = merged_idx as u32;
            // After merging, the representative image is no longer part of a bracket.
            rep_img.bracket_id = None;
            rep_img.exposure_value = None;

            // When HDR bracket merging is enabled, downstream cached computations must depend on
            // *all* bracket members (not just the representative). Encode the group membership
            // into a synthetic content hash for cache keys.
            if project.photometric.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None
                && group.len() > 1
            {
                type BracketMember<'a> = (
                    u32,
                    Option<&'a str>,
                    Option<f32>,
                    Option<&'a aurastitch_core::raw::EmbeddedLensProfile>,
                    Option<&'a aurastitch_core::hdr::ResponseCurveAssetV1>,
                );
                #[derive(serde::Serialize)]
                struct BracketKey<'a> {
                    workflow: &'a str,
                    members: Vec<BracketMember<'a>>,
                    input_assume: &'a str,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    raw_decode: Option<&'static str>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    raster_decode: Option<&'static str>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    registration: Option<&'static str>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    raw_motion_rejection: Option<(&'static str, f64)>,
                }

                let members = group
                    .iter()
                    .map(|&old_idx| {
                        let img = &project.images[old_idx];
                        (
                            img.id,
                            img.image.content_hash.as_deref(),
                            img.exposure_value,
                            img.embedded_lens_profile.as_ref(),
                            project.effective_response_curve_asset_for_image(old_idx as u32),
                        )
                    })
                    .collect();
                if let Ok(payload) = stable_json_bytes(&BracketKey {
                    workflow: match project.photometric.hdr_workflow {
                        aurastitch_core::hdr::HdrWorkflow::None => "none",
                        aurastitch_core::hdr::HdrWorkflow::MergeToHdr => "merge_to_hdr",
                        aurastitch_core::hdr::HdrWorkflow::ExposureFusion => "exposure_fusion",
                    },
                    members,
                    input_assume: &project.output.input_assume,
                    registration: (project.photometric.hdr_workflow
                        == aurastitch_core::hdr::HdrWorkflow::MergeToHdr
                        && group.iter().all(|&idx| {
                            aurastitch_core::raw::RawProcessor::is_raw(
                                &project.images[idx].image.path,
                            )
                        }))
                    .then_some("orb-projective-v2"),
                    raw_motion_rejection: (project.photometric.hdr_raw_motion_rejection
                        && project.photometric.hdr_workflow
                            == aurastitch_core::hdr::HdrWorkflow::MergeToHdr
                        && group.iter().all(|&idx| {
                            aurastitch_core::raw::RawProcessor::is_raw(
                                &project.images[idx].image.path,
                            )
                        }))
                    .then_some((
                        "sensor-clipping-v2",
                        project.photometric.saturation_threshold,
                    )),
                    raw_decode: group
                        .iter()
                        .any(|&idx| {
                            aurastitch_core::raw::RawProcessor::is_raw(
                                &project.images[idx].image.path,
                            )
                        })
                        .then_some(RAW_COLOR_DECODE_VERSION),
                    raster_decode: group
                        .iter()
                        .any(|&idx| {
                            image_decode_version(project, idx) == Some(RASTER_COLOR_DECODE_VERSION)
                        })
                        .then_some(RASTER_COLOR_DECODE_VERSION),
                }) {
                    let digest = aurastitch_cache::CacheKey::from_bytes(&payload);
                    if group
                        .iter()
                        .all(|&idx| project.images[idx].image.content_hash.is_some())
                    {
                        rep_img.image.content_hash = Some(format!("bracket:{}", digest.0));
                        rep_img.image.hash_algorithm = "synthetic-bracket".to_string();
                    } else {
                        // The cache key then falls back to the merged decoded pixels.
                        rep_img.image.content_hash = None;
                    }
                }
            }
            // Preserve viewpoint correction if any member of the bracket requested it.
            rep_img.viewpoint_correction = group
                .iter()
                .any(|&old_idx| project.images[old_idx].viewpoint_correction);
            new_images.push(rep_img);

            for &old_idx in group {
                old_to_merged.insert(old_idx as u32, merged_idx as u32);
            }
        }

        new_project.images = new_images;

        // Remap rig instance slot image ids: stereo/rig validation runs against
        // the shortened bracket-merged image list and would otherwise fail with
        // "references unknown image id".
        if let Some(rig) = &mut new_project.rig {
            for inst in &mut rig.instances {
                for slot_image_id in inst.slots.values_mut() {
                    if let Some(&new_idx) = old_to_merged.get(slot_image_id) {
                        *slot_image_id = new_idx;
                    }
                }
            }
        }

        // Masks are keyed by image id too: remap them onto the merged ids (the
        // primary image of each bracket group wins if several sources carried
        // masks) so the remapped project never references dropped ids.
        let mut remapped_masks = BTreeMap::new();
        for (image_id, mask) in &new_project.masks {
            if let Some(merged) = old_to_merged.get(image_id) {
                remapped_masks
                    .entry(*merged)
                    .or_insert_with(|| mask.clone());
            }
        }
        new_project.masks = remapped_masks;

        // So are per-image response curves; a bracket's members already carry
        // theirs in the merged content hash, and its first image wins here.
        new_project.image_response_curves = groups
            .iter()
            .enumerate()
            .filter_map(|(merged_idx, group)| {
                let selection = project.image_response_curves.get(&(group[0] as u32))?;
                Some((merged_idx as u32, selection.clone()))
            })
            .collect();

        // Remap patch image sources if present.
        for patch in &mut new_project.patches {
            if let aurastitch_core::patch::PatchSource::Image { image_id, .. } = &mut patch.source {
                if let Some(&new_idx) = old_to_merged.get(image_id) {
                    *image_id = new_idx;
                }
            }
        }

        // Remap straightening constraints if present.
        if let Some(constraints) = &mut new_project.straighten_constraints {
            for c in constraints.iter_mut() {
                match c {
                    aurastitch_core::types::StraightenConstraint::VerticalLine {
                        image_idx,
                        ..
                    }
                    | aurastitch_core::types::StraightenConstraint::HorizontalLine {
                        image_idx,
                        ..
                    } => {
                        if let Some(&new_idx) = old_to_merged.get(image_idx) {
                            *image_idx = new_idx;
                        }
                    }
                }
            }
        }

        // Resolve string references before image IDs and paths are collapsed.
        let control_point_image_ids = image_id_map_from_project(project);
        // Remap control points if present
        if let Some(cps) = &mut new_project.control_points {
            match cps {
                aurastitch_core::control_points::ControlPoints::V1(v) => {
                    for p in &mut v.points {
                        if let Some(&new_i) = old_to_merged.get(&p.image_i) {
                            p.image_i = new_i;
                        }
                        if let Some(&new_j) = old_to_merged.get(&p.image_j) {
                            p.image_j = new_j;
                        }
                    }
                    v.points.retain(|p| p.image_i != p.image_j);
                }
                aurastitch_core::control_points::ControlPoints::V2(v) => {
                    for p in &mut v.points {
                        if let Some(idx) = p.image.resolve_index(Some(&control_point_image_ids)) {
                            if let Some(&new_idx) = old_to_merged.get(&idx) {
                                p.image = aurastitch_core::control_points::ImageRef::Index(new_idx);
                            }
                        }
                    }
                    let images_by_id: BTreeMap<String, aurastitch_core::control_points::ImageRef> =
                        v.points
                            .iter()
                            .map(|p| (p.id.clone(), p.image.clone()))
                            .collect();
                    v.points.retain(|p| {
                        let Some(linked_id) = p.linked_to.as_ref() else {
                            return true;
                        };
                        images_by_id
                            .get(linked_id)
                            .map(|linked_image| linked_image != &p.image)
                            .unwrap_or(true)
                    });
                }
            }
        }

        new_project
    }
}
