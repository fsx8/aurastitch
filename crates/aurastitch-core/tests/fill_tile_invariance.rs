//! Fill tile-invariance + restored area-policy acceptance gates.
//!
//! The implemented contract (2026-11-12, this file's subject):
//!
//! 1. VALUE EXACTNESS — the fill context halo is
//!    `max(128, hole_fill.iterations)` with NO cap, so the Manhattan ball
//!    of radius `iterations` around every CENTER-crop pixel lies fully
//!    inside its work rect. The committed value of every filled pixel is
//!    therefore bit-identical to the infinite-domain Jacobi diffusion
//!    (donors fixed, hole pixels iterated) regardless of tile size or
//!    scheduling order, for every output precision and every iteration
//!    count. The 2026-11-11 tree's `clamp(ceil(4·√I), 128, 1024)` halo was
//!    an approximation whose documented budget silently lapsed past the
//!    1024 cap — replaced by the exact containment.
//! 2. ELIGIBILITY — a hole pixel fills iff it is REACHABLE (a valid pixel
//!    within `fill_reach_for_iterations(I) = I` Manhattan pixels — the
//!    diffusion's honest influence horizon; unreachable pixels stay
//!    unfilled instead of committing a near-black patch) AND its global
//!    4-connected hole component's pixel area is `<= hole_fill.max_area`
//!    (the RESTORED product policy). The area rule is decided
//!    once per render over the full output canvas
//!    (`fill::area::HoleAreaStaging`, built by a schedule-ordered
//!    coverage-only analysis pass), so every pixel of a component receives
//!    the same decision across tile sizes/orders. `max_area == 0` disables
//!    filling; `u32::MAX` disables the area limit (reach-only).
//!
//! The invariance tests pin both mechanisms with the area limit DISABLED
//! (`u32::MAX`) so the filled set is the full reach set — non-vacuous; separate
//! tests pin the area rule on top.

use aurastitch_core::fill::area::HoleAreaStaging;
use aurastitch_core::fill::{HoleFillMode, HoleFillParams};
use aurastitch_core::final_render_quality::{
    render_quality_to_output, render_quality_to_output_filtered,
    render_quality_to_output_ordered_tiles_with_cancel, render_quality_to_output_rgb16,
    render_quality_to_output_rgb_f32, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable,
    SeamMode,
};
use aurastitch_core::render::{
    InMemoryTiledOutput, InMemoryTiledOutputRgb16, InMemoryTiledOutputRgbF32, MaskImage,
};
use aurastitch_core::seam::SeamMap;
use aurastitch_core::types::{CameraPose, Projection};
use image::{DynamicImage, Rgba, RgbaImage};
use std::collections::BTreeMap;

fn cam_yaw_deg(yaw_deg: f64, focal_px: f64) -> CameraPose {
    let yaw = yaw_deg.to_radians();
    let (s, c) = yaw.sin_cos();
    // Rotation about the Y axis.
    let r = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
    CameraPose {
        rotation: r,
        focal_length_px: focal_px,
        lens: None,
        ca: None,
        translation: None,
    }
}

fn seam_half_split(w: u32, h: u32) -> SeamMap {
    let mut labels = vec![0u16; (w as usize) * (h as usize)];
    for y in 0..h {
        for x in 0..w {
            let i = (y as usize) * (w as usize) + (x as usize);
            labels[i] = if x < w / 2 { 0 } else { 1 };
        }
    }
    SeamMap::LabelMap {
        width: w,
        height: h,
        labels,
    }
}

fn base_params(tile_size: u32, ow: u32, oh: u32, hole_fill: HoleFillParams) -> QualityRenderParams {
    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: ow,
        output_height: oh,
        ..Default::default()
    };
    QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor,
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: Default::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(2),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            "srgb",
            "srgb",
        ),
        view_transform: aurastitch_core::color::ViewTransform::None,
        localwarp: None,
        hole_fill,
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    }
}

/// Wide-canvas yawed pair: the uncovered side bands are broad enough to span
/// several tiles and to carry hole pixels deeper than a 128 px halo, so both
/// tile-dependence mechanisms are exercised (deep-hole value divergence and
/// per-tile eligibility flips at band boundaries). The side bands are
/// border-connected (they touch the canvas edge) — the area policy treats
/// them like any other component.
fn wide_fixture_params(
    tile_size: u32,
    hole_fill: HoleFillParams,
) -> (Vec<DynamicImage>, Vec<CameraPose>, QualityRenderParams) {
    let iw = 128;
    let ih = 96;
    let ow = 512;
    let oh = 192;

    let mut a = RgbaImage::new(iw, ih);
    let mut b = RgbaImage::new(iw, ih);
    for y in 0..ih {
        for x in 0..iw {
            a.put_pixel(x, y, Rgba([(x * 2) as u8, (y * 2) as u8, 10, 255]));
            b.put_pixel(
                x,
                y,
                Rgba([20, (30 + x * 2) as u8, (40 + y * 2) as u8, 255]),
            );
        }
    }
    let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
    // Strong yaw + short focal => wide uncovered side bands on the panorama.
    let cameras = vec![cam_yaw_deg(-28.0, 110.0), cam_yaw_deg(28.0, 110.0)];
    (images, cameras, base_params(tile_size, ow, oh, hole_fill))
}

/// Interior thin-corridor fixture: two yawed cameras whose footprints leave
/// a NARROW vertical gap near the output center — a small interior hole
/// spanning multiple tile columns (a thin corridor), flanked by donors on
/// both sides. The editor CROP confines the render to the vertically
/// covered band, so the corridor is one component distinct from the wide
/// border-connected side bands (the uncovered top/bottom of the full
/// equirect canvas would otherwise connect them). Used for the restored
/// area-policy tests (the corridor's component area straddles a chosen
/// `max_area`) and for the high-iteration exactness pins.
fn gap_fixture_params(
    tile_size: u32,
    hole_fill: HoleFillParams,
    left_value: [f32; 3],
    right_value: [f32; 3],
) -> (Vec<DynamicImage>, Vec<CameraPose>, QualityRenderParams) {
    let iw = 96;
    let ih = 64;
    let ow = 384;
    let oh = 128;

    let mut a = RgbaImage::new(iw, ih);
    let mut b = RgbaImage::new(iw, ih);
    let enc = |v: f32| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };
    for y in 0..ih {
        for x in 0..iw {
            a.put_pixel(
                x,
                y,
                Rgba([
                    enc(left_value[0]),
                    enc(left_value[1]),
                    enc(left_value[2]),
                    255,
                ]),
            );
            b.put_pixel(
                x,
                y,
                Rgba([
                    enc(right_value[0]),
                    enc(right_value[1]),
                    enc(right_value[2]),
                    255,
                ]),
            );
        }
    }
    let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
    // f = 46 on a 96x64 source => horizontal half-diagonal bearing ~
    // atan(48/46) ~ 46.2 deg; yaw gap 96 deg leaves a narrow interior gap
    // around lon 0 (verified by the fill-off probe in the tests). The crop
    // (base rows 44..84, lat ~ +-20 deg) sits well inside the vertical
    // footprint so the cropped render has no top/bottom holes.
    let cameras = vec![cam_yaw_deg(-48.0, 46.0), cam_yaw_deg(48.0, 46.0)];
    let mut params = base_params(tile_size, ow, oh, hole_fill);
    params.editor.crop_rect = Some(aurastitch_core::panorama::CropRect {
        x: 0,
        y: 44,
        width: ow,
        height: 40,
    });
    (images, cameras, params)
}

fn render_rgba8(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    params: &QualityRenderParams,
) -> Vec<u8> {
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        images,
        cameras,
        &params.editor,
        &params.masks,
        params,
        &mut out,
        None,
        Some(&seam_half_split(
            params.editor.output_size().0,
            params.editor.output_size().1,
        )),
        None,
    )
    .expect("u8 render");
    out.read_to_vec_rgba8().expect("readback")
}

/// Diff stats restricted to one channel plane.
fn diff_stats(a: &[u8], b: &[u8], stride: usize, offset: usize) -> (i32, usize) {
    let mut max = 0i32;
    let mut count = 0usize;
    for i in (offset..a.len()).step_by(stride) {
        let d = (a[i] as i32 - b[i] as i32).abs();
        if d > max {
            max = d;
        }
        if d > 0 {
            count += 1;
        }
    }
    (max, count)
}

fn fill_params(max_area: u32, iterations: u32) -> HoleFillParams {
    HoleFillParams {
        mode: HoleFillMode::Diffuse,
        max_area,
        iterations,
    }
}

/// The fill-off alpha mask of a rendered u8 output (true = hole).
fn hole_mask_of(rendered: &[u8], ow: usize, oh: usize) -> Vec<bool> {
    (0..ow * oh).map(|i| rendered[i * 4 + 3] == 0).collect()
}

/// 4-connected component containing `seed` in `holes` (BFS), with its area.
fn component_of(holes: &[bool], ow: usize, oh: usize, seed: usize) -> Vec<usize> {
    let mut seen = vec![false; ow * oh];
    let mut comp = Vec::new();
    let mut frontier = vec![seed];
    seen[seed] = true;
    while let Some(p) = frontier.pop() {
        comp.push(p);
        let x = p % ow;
        let y = p / ow;
        for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx < 0 || ny < 0 || nx >= ow as isize || ny >= oh as isize {
                continue;
            }
            let q = ny as usize * ow + nx as usize;
            if holes[q] && !seen[q] {
                seen[q] = true;
                frontier.push(q);
            }
        }
    }
    comp
}

/// Mechanism 1 acceptance (exactness): with the fill enabled at the default
/// 200 iterations and the area limit disabled, the committed RGB values
/// inside the filled side bands must not depend on the tile size — exactly
/// (the halo contains the full dependency ball). The 2026-11-11 tree
/// (halo 128 < iterations 200) passed this only because its truncated-
/// boundary influence was below f32 resolution; the exact contract holds
/// for every iteration count (see the high-iteration test below).
#[test]
fn fill_values_are_independent_of_tile_size_u8() {
    let (images, cameras, mut params) = wide_fixture_params(64, fill_params(u32::MAX, 200));
    let mut runs = Vec::new();
    for tile in [64u32, 96, 128, 256] {
        params.tile_size = tile;
        runs.push((tile, render_rgba8(&images, &cameras, &params)));
    }

    let ow = params.editor.output_width as usize;
    let oh = params.editor.output_height as usize;
    let mut worst = (0i32, 0u32, 0u32);
    for i in 0..runs.len() {
        for j in (i + 1)..runs.len() {
            let (max, count) = diff_stats(&runs[i].1, &runs[j].1, 4, 0);
            println!(
                "tile {} vs {}: max RGB diff {}, differing px {}",
                runs[i].0, runs[j].0, max, count
            );
            if max > worst.0 {
                worst = (max, runs[i].0, runs[j].0);
            }
        }
    }
    assert_eq!(runs[0].1.len(), ow * oh * 4);
    assert!(
        worst.0 == 0,
        "filled RGB values depend on the chunk schedule: max diff {} between tile sizes {} and {}",
        worst.0,
        worst.1,
        worst.2
    );
}

/// Same contract on the RGB16 path (CPU fill, no GPU).
#[test]
fn fill_values_are_independent_of_tile_size_rgb16() {
    let (images, cameras, mut params) = wide_fixture_params(64, fill_params(u32::MAX, 200));
    let mut runs = Vec::new();
    for tile in [64u32, 128] {
        params.tile_size = tile;
        let mut out = InMemoryTiledOutputRgb16::default();
        render_quality_to_output_rgb16(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam_half_split(
                params.editor.output_size().0,
                params.editor.output_size().1,
            )),
            None,
        )
        .expect("rgb16 render");
        runs.push((tile, out.into_rgb16().expect("readback").2));
    }
    let mut worst = 0i64;
    for i in 0..runs[0].1.len().min(runs[1].1.len()) {
        let d = (runs[0].1[i] as i64 - runs[1].1[i] as i64).abs();
        if d > worst {
            worst = d;
        }
    }
    assert_eq!(
        worst, 0,
        "rgb16 filled values depend on the chunk schedule (max diff {worst})"
    );
}

/// Same contract on the float path.
#[test]
fn fill_values_are_independent_of_tile_size_f32() {
    let (images, cameras, mut params) = wide_fixture_params(64, fill_params(u32::MAX, 200));
    let mut runs = Vec::new();
    for tile in [64u32, 128] {
        params.tile_size = tile;
        let mut out = InMemoryTiledOutputRgbF32::default();
        render_quality_to_output_rgb_f32(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam_half_split(
                params.editor.output_size().0,
                params.editor.output_size().1,
            )),
            None,
        )
        .expect("f32 render");
        runs.push((tile, out.into_rgb_f32().expect("readback").2));
    }
    let mut worst = 0.0f32;
    for i in 0..runs[0].1.len().min(runs[1].1.len()) {
        let d = (runs[0].1[i] - runs[1].1[i]).abs();
        if d > worst {
            worst = d;
        }
    }
    assert!(
        worst == 0.0,
        "f32 filled values depend on the chunk schedule (max diff {worst})"
    );
}

/// HDR values above 1.0 — the float contract must hold for scene-linear
/// radiance beyond SDR range, exactly across tile sizes (the 2026-11-11
/// review correctly noted its half-code estimates never established RGB16/
/// HDR equality; this pins exact equality instead).
#[test]
fn fill_values_are_independent_of_tile_size_f32_hdr_above_one() {
    let (images, cameras, mut params) =
        gap_fixture_params(64, fill_params(u32::MAX, 64), [2.0; 3], [2.5; 3]);
    // HDR sources: 32-bit float plates with radiance above 1.0.
    let hdr_images: Vec<DynamicImage> = images
        .iter()
        .map(|img| {
            let mut f = image::Rgb32FImage::new(img.width(), img.height());
            let v = if std::ptr::eq(img, &images[0]) {
                2.0f32
            } else {
                2.5
            };
            for p in f.pixels_mut() {
                *p = image::Rgb([v, v * 0.9, v * 1.1]);
            }
            DynamicImage::ImageRgb32F(f)
        })
        .collect();
    let mut runs = Vec::new();
    for tile in [64u32, 384] {
        params.tile_size = tile;
        let mut out = InMemoryTiledOutputRgbF32::default();
        render_quality_to_output_rgb_f32(
            &hdr_images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam_half_split(
                params.editor.output_size().0,
                params.editor.output_size().1,
            )),
            None,
        )
        .expect("f32 HDR render");
        runs.push((tile, out.into_rgb_f32().expect("readback").2));
    }
    let mut worst = 0.0f32;
    let mut first = None;
    for i in 0..runs[0].1.len().min(runs[1].1.len()) {
        let d = (runs[0].1[i] - runs[1].1[i]).abs();
        if d > worst {
            worst = d;
            first = Some(i);
        }
    }
    assert!(
        worst == 0.0,
        "HDR (>1.0) filled values depend on the chunk schedule (max diff {worst} at {first:?})"
    );
}

/// Mechanism 2 acceptance: the filled alpha footprint must be identical
/// across chunkings. The pre-2026-11-11 per-tile count produced a
/// chunking-dependent footprint — a filled patch (alpha 1) adjacent to
/// unfilled hole (alpha 0) across a tile boundary inside one connected
/// hole (32 mixed boundary pairs in the reproduction run). Under the
/// reach+area rule every hole pixel's decision is a pure function of
/// canvas data, so the footprint cannot move with the tile grid.
#[test]
fn fill_eligibility_footprint_is_independent_of_tile_size() {
    let tile_a = 64u32;
    let tile_b = 128u32;

    for iterations in [40u32, 200] {
        let (images, cameras, mut params_a) =
            wide_fixture_params(tile_a, fill_params(u32::MAX, iterations));
        params_a.tile_size = tile_a;
        let a = render_rgba8(&images, &cameras, &params_a);
        let mut params_b = params_a.clone();
        params_b.tile_size = tile_b;
        let b = render_rgba8(&images, &cameras, &params_b);

        let ow = params_a.editor.output_width as usize;
        let oh = params_a.editor.output_height as usize;
        let mut mismatches = 0usize;
        let mut first = None;
        for p in 0..ow * oh {
            let fa = a[p * 4 + 3] == 255;
            let fb = b[p * 4 + 3] == 255;
            if fa != fb {
                mismatches += 1;
                if first.is_none() {
                    first = Some((p % ow, p / ow, fa, fb));
                }
            }
        }
        println!("iterations={iterations} footprint mismatches {mismatches} first {first:?}");
        assert!(
            mismatches == 0,
            "filled footprint depends on the chunk schedule (iterations={iterations}, {mismatches} pixels, first at {first:?})"
        );
    }
}

/// Interrupted/resumed rendering with the fill enabled must produce the
/// byte-identical output of the uninterrupted render. The eligibility
/// staging is recomputed deterministically at the start of every render
/// (a pure function of canvas data), and the per-tile fill is a pure
/// function of schedule-independent data, so resume equivalence holds by
/// construction; this pins it.
#[test]
fn fill_render_resumes_byte_identically_after_cancellation() {
    use aurastitch_core::final_render_quality::RenderTileId;
    use aurastitch_core::render::MemmapTiledOutput;

    let tile = 64u32;
    let (images, cameras, params) = wide_fixture_params(tile, fill_params(u32::MAX, 40));
    let ow = params.editor.output_width;
    let oh = params.editor.output_height;
    let tiles_x = ow.div_ceil(tile);
    let tiles_y = oh.div_ceil(tile);
    let total_tiles = (tiles_x * tiles_y) as usize;

    let dir = std::env::temp_dir().join("aurastitch-fill-resume-test");
    std::fs::create_dir_all(&dir).unwrap();
    let full_path = dir.join("full.rgba8.raw");
    let resumed_path = dir.join("resumed.rgba8.raw");

    // Uninterrupted reference.
    let reference = {
        let mut out = MemmapTiledOutput::new(full_path.clone());
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam_half_split(ow, oh)),
            None,
        )
        .expect("full render");
        out.flush().unwrap();
        out.read_to_vec_rgba8().unwrap()
    };

    // Interrupted render: cancel just past half the tiles.
    let half = total_tiles / 2;
    let done_tiles: usize = {
        let mut out = MemmapTiledOutput::new(resumed_path.clone());
        let tiles: Vec<RenderTileId> = (0..tiles_y)
            .flat_map(|ty| (0..tiles_x).map(move |tx| RenderTileId { tx, ty }))
            .collect();
        let count = std::sync::atomic::AtomicUsize::new(0);
        let cancel = || count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 > half;
        let res = render_quality_to_output_ordered_tiles_with_cancel(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam_half_split(ow, oh)),
            None,
            &tiles,
            Some(&cancel),
            true,
        );
        assert!(matches!(res, Err(aurastitch_core::Error::Cancelled)));
        out.flush().unwrap();
        half
    };

    // Resume: skip the tiles the interrupted run already committed.
    let resumed = {
        let mut out = MemmapTiledOutput::new_resumable(resumed_path.clone());
        let filter = move |x0: u32, y0: u32, _tw: u32, _th: u32| {
            let tx = x0 / tile;
            let ty = y0 / tile;
            (ty * tiles_x + tx) as usize >= done_tiles
        };
        render_quality_to_output_filtered(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam_half_split(ow, oh)),
            None,
            &filter,
        )
        .expect("resumed render");
        out.flush().unwrap();
        out.read_to_vec_rgba8().unwrap()
    };

    assert_eq!(
        reference.len(),
        resumed.len(),
        "resumed output size differs"
    );
    let diffs: usize = reference
        .iter()
        .zip(resumed.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        diffs, 0,
        "resumed fill render is not byte-identical to the uninterrupted render"
    );

    let _ = std::fs::remove_file(&full_path);
    let _ = std::fs::remove_file(&resumed_path);
}

/// The filled alpha footprint must equal exactly the schedule-independent
/// reach set (area limit disabled): hole pixels within
/// `fill_reach_for_iterations` (Manhattan) of valid data — the region the
/// diffusion can actually influence. Deep hole interiors stay unfilled
/// (alpha 0) instead of committing a near-black filled patch. Computed
/// independently in the test (BFS over the fill-off alpha mask); must hold
/// for every tested iteration count.
#[test]
fn filled_alpha_footprint_equals_the_schedule_independent_reach_set() {
    let tile = 64u32;

    for iterations in [40u32, 200] {
        let reach = aurastitch_core::fill::fill_reach_for_iterations(iterations);

        let (images, cameras, params_off) =
            wide_fixture_params(tile, fill_params(u32::MAX, iterations));
        let mut params_off_cloned = params_off.clone();
        params_off_cloned.hole_fill.mode = HoleFillMode::Off;
        let off = render_rgba8(&images, &cameras, &params_off_cloned);
        let ow = params_off.editor.output_width as usize;
        let oh = params_off.editor.output_height as usize;
        let is_hole: Vec<bool> = (0..ow * oh).map(|i| off[i * 4 + 3] == 0).collect();
        let hole_count = is_hole.iter().filter(|h| **h).count();

        // Independent BFS over the hole mask (canvas scale) from valid pixels.
        let mut expect = vec![0u8; ow * oh];
        let mut dist = vec![u16::MAX; ow * oh];
        let mut frontier = Vec::new();
        for p in 0..ow * oh {
            if !is_hole[p] {
                dist[p] = 0;
                frontier.push(p);
            }
        }
        let mut depth = 0u16;
        while !frontier.is_empty() && depth < reach as u16 {
            depth += 1;
            let mut next = Vec::new();
            for &p in &frontier {
                let x = p % ow;
                let y = p / ow;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= ow as isize || ny >= oh as isize {
                        continue;
                    }
                    let q = ny as usize * ow + nx as usize;
                    if is_hole[q] && dist[q] == u16::MAX {
                        dist[q] = depth;
                        expect[q] = 1;
                        next.push(q);
                    }
                }
            }
            frontier = next;
        }

        let (images, cameras, params) =
            wide_fixture_params(tile, fill_params(u32::MAX, iterations));
        let on = render_rgba8(&images, &cameras, &params);
        let mut mismatches = 0usize;
        let mut first = None;
        for p in 0..ow * oh {
            if !is_hole[p] {
                continue;
            }
            let filled = on[p * 4 + 3] == 255;
            if filled != (expect[p] == 1) {
                mismatches += 1;
                if first.is_none() {
                    first = Some((p % ow, p / ow, expect[p], filled));
                }
            }
        }
        let filled_total = expect.iter().filter(|&v| *v == 1).count();
        println!(
            "iterations={iterations} reach={reach} expected filled {filled_total}/{hole_count} mismatches {mismatches} first {first:?}"
        );
        assert!(
            mismatches == 0,
            "filled footprint diverges from the reach set at {mismatches} hole pixels (iterations={iterations}, first at {first:?})"
        );
    }
}

// ---- The restored global component-area policy ----

/// A SMALL interior hole (the thin
/// gap corridor) spanning multiple tile rows fills or stays as ONE global
/// decision at every tile size, exactly at and below/above the configured
/// area threshold (inclusive `<=`); `max_area = 0` fills nothing; the
/// historical defect (per-tile fragment counts) would have made the
/// decision depend on the tile grid.
#[test]
fn max_area_threshold_is_inclusive_and_global_across_tiles() {
    let tile = 64u32;
    let (images, cameras, params_off) =
        gap_fixture_params(tile, fill_params(u32::MAX, 64), [0.1; 3], [0.6; 3]);
    let mut off_params = params_off.clone();
    off_params.hole_fill.mode = HoleFillMode::Off;
    let off = render_rgba8(&images, &cameras, &off_params);
    let (ow, oh) = params_off.editor.output_size();
    let (ow, oh) = (ow as usize, oh as usize);
    let holes = hole_mask_of(&off, ow, oh);
    let hole_count = holes.iter().filter(|h| **h).count();
    assert!(
        hole_count > 0,
        "the gap fixture must leave an uncovered strip"
    );

    // The interior corridor: the component containing the pixel at the
    // output center, upper row region (the crop renders 384x40).
    let seed = 10 * ow + ow / 2;
    assert!(
        holes[seed],
        "the output center must be inside the gap corridor"
    );
    let corridor = component_of(&holes, ow, oh, seed);
    let corridor_area = corridor.len();
    assert!(
        corridor_area < hole_count,
        "the corridor must be one component distinct from the border bands"
    );

    // The corridor spans multiple tile COLUMNS (tile 64 < ow 384): it is
    // cut by 5 vertical tile boundaries.
    let cols: std::collections::BTreeSet<usize> = corridor.iter().map(|p| p % ow).collect();
    assert!(
        cols.len() > 1,
        "the corridor must span multiple tiles for this test to be meaningful"
    );

    let filled_count_at = |max_area: u32, tile: u32| -> (usize, Vec<bool>) {
        let (images, cameras, mut params) =
            gap_fixture_params(tile, fill_params(max_area, 64), [0.1; 3], [0.6; 3]);
        params.tile_size = tile;
        let out = render_rgba8(&images, &cameras, &params);
        let filled: Vec<bool> = (0..ow * oh)
            .map(|i| out[i * 4 + 3] == 255 && holes[i])
            .collect();
        (filled.iter().filter(|f| **f).count(), filled)
    };

    // Zero limit: nothing fills anywhere.
    let (n, _) = filled_count_at(0, tile);
    assert_eq!(n, 0, "max_area = 0 must disable filling entirely");

    // One BELOW the threshold: the corridor stays unfilled at every tile
    // size (the global decision, not a per-tile fragment count).
    for tile in [64u32, 256] {
        let (n, filled) = filled_count_at(corridor_area as u32 - 1, tile);
        assert_eq!(
            n,
            0,
            "below-threshold corridor must not fill (tile {tile}); filled px {}",
            filled.iter().filter(|f| **f).count()
        );
    }

    // Exactly AT the inclusive threshold: the corridor fills — the SAME
    // pixels at every tile size (global eligibility).
    let (n64, filled64) = filled_count_at(corridor_area as u32, 64);
    let (n256, filled256) = filled_count_at(corridor_area as u32, 256);
    assert_eq!(
        n64, corridor_area,
        "at the threshold the whole corridor fills (reach 64 covers the thin corridor)"
    );
    assert_eq!(
        n64, n256,
        "the at-threshold decision must be tile-size independent"
    );
    assert_eq!(filled64, filled256, "identical footprint across tile sizes");
}

/// The wide fixture's connected side
/// band (~90k px) has per-tile fragment counts BELOW a 50_000 limit — the
/// historical per-tile gate filled those fragments (the alpha-seam defect);
/// the restored GLOBAL rule keeps the whole component unfilled.
#[test]
fn large_component_with_small_tile_fragments_stays_unfilled() {
    let tile = 64u32;
    let (images, cameras, params_off) = wide_fixture_params(tile, fill_params(u32::MAX, 200));
    let mut off_params = params_off.clone();
    off_params.hole_fill.mode = HoleFillMode::Off;
    let off = render_rgba8(&images, &cameras, &off_params);
    let ow = params_off.editor.output_width as usize;
    let oh = params_off.editor.output_height as usize;
    let holes = hole_mask_of(&off, ow, oh);
    let seed = (oh / 2) * ow; // left border band, mid height
    assert!(holes[seed]);
    let band = component_of(&holes, ow, oh, seed);
    let band_area = band.len();
    assert!(
        band_area > 50_000,
        "fixture expectation: the border band exceeds the default max_area ({band_area})"
    );
    // Every tile's fragment of the band is far below the limit — the
    // historical per-tile gate would have filled them.
    let mut max_fragment = 0usize;
    for ty in 0..oh.div_ceil(64) {
        for tx in 0..ow.div_ceil(64) {
            let mut frag = 0usize;
            for y in ty * 64..((ty + 1) * 64).min(oh) {
                for x in tx * 64..((tx + 1) * 64).min(ow) {
                    if holes[y * ow + x] && band.contains(&(y * ow + x)) {
                        frag += 1;
                    }
                }
            }
            max_fragment = max_fragment.max(frag);
        }
    }
    assert!(
        max_fragment < 50_000,
        "fixture expectation: every per-tile fragment is below the limit ({max_fragment})"
    );

    // The restored rule: nothing in the band fills — at any tile size.
    for tile in [64u32, 256] {
        let (images, cameras, mut params) = wide_fixture_params(tile, fill_params(50_000, 200));
        params.tile_size = tile;
        let out = render_rgba8(&images, &cameras, &params);
        let filled_in_band = band.iter().filter(|&&p| out[p * 4 + 3] == 255).count();
        assert_eq!(
            filled_in_band, 0,
            "the over-limit component must stay unfilled at every tile size (tile {tile})"
        );
    }
}

/// With every source fully excluded by masks
/// the whole canvas is one hole with no valid donor anywhere — the reach
/// rule keeps everything unfilled even with the area limit disabled.
#[test]
fn no_donor_regions_never_fill_even_with_area_allowed() {
    let tile = 64u32;
    let (images, cameras, mut params) = wide_fixture_params(tile, fill_params(u32::MAX, 200));
    // Fully red (exclude) masks for both images.
    let mut masks = BTreeMap::new();
    for (id, img) in images.iter().enumerate() {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let values = [255u8, 0, 0].repeat(w * h);
        masks.insert(
            id as u32,
            MaskImage::new(img.width(), img.height(), values).unwrap(),
        );
    }
    params.masks = masks;
    let out = render_rgba8(&images, &cameras, &params);
    let ow = params.editor.output_width as usize;
    let oh = params.editor.output_height as usize;
    let opaque = (0..ow * oh).filter(|i| out[i * 4 + 3] == 255).count();
    assert_eq!(opaque, 0, "no donor anywhere: nothing may fill");
}

// ---- Exactness at high iteration counts and rounding boundaries ----

/// High iteration counts — including the 2026-11-11 tree's halo-cap
/// transition point (1024) — remain EXACTLY tile-size independent under the
/// uncapped `max(128, iterations)` halo. Tile 384 renders the whole canvas
/// as ONE tile (the untiled reference). Note on discrimination: the old
/// capped halo's numerical deviation at I=1025 was already below f32
/// resolution, so this test pins the exact contract at the transition
/// rather than discriminating the old implementation numerically (its
/// budget lapse only becomes visible far beyond any practical iteration
/// count).
#[test]
fn high_iteration_counts_stay_tile_size_independent() {
    let (images, cameras, mut params) =
        gap_fixture_params(64, fill_params(u32::MAX, 1025), [0.05; 3], [0.95; 3]);
    let (ow, oh) = params.editor.output_size();
    let (ow, oh) = (ow as usize, oh as usize);
    let mut runs = Vec::new();
    for tile in [64u32, 384] {
        params.tile_size = tile;
        runs.push((tile, render_rgba8(&images, &cameras, &params)));
    }
    for channel in 0..3 {
        let (max, count) = diff_stats(&runs[0].1, &runs[1].1, 4, channel);
        assert_eq!(
            max, 0,
            "high-I filled values differ across tile sizes on channel {channel} ({count} px)"
        );
    }
    // The corridor must actually be filled at reach 1025 (non-vacuous).
    let holes_off = {
        let mut off_params = params.clone();
        off_params.hole_fill.mode = HoleFillMode::Off;
        off_params.tile_size = 64;
        hole_mask_of(&render_rgba8(&images, &cameras, &off_params), ow, oh)
    };
    let filled = holes_off
        .iter()
        .enumerate()
        .filter(|(_, h)| **h)
        .filter(|(i, _)| runs[0].1[i * 4 + 3] == 255)
        .count();
    assert!(filled > 0, "the corridor must fill at reach 1025");
}

/// Values near integer rounding boundaries — a 1-px-wide corridor
/// between donors whose filled midpoints sit strictly between two u8 codes
/// (any schedule-dependent perturbation would flip the rounding). The
/// committed bytes must be identical across tile sizes, and the filled
/// values must land strictly between the two donors' encodings.
#[test]
fn rounding_boundary_values_are_identical_across_tile_sizes() {
    // Donor encodings 26 and 158 (sRGB): the linear-space diffusion
    // midpoint encodes to a value strictly between them.
    let (images, cameras, mut params) =
        gap_fixture_params(64, fill_params(u32::MAX, 64), [0.1; 3], [0.62; 3]);
    let (ow, oh) = params.editor.output_size();
    let (ow, oh) = (ow as usize, oh as usize);
    let mut runs = Vec::new();
    for tile in [64u32, 384] {
        params.tile_size = tile;
        runs.push((tile, render_rgba8(&images, &cameras, &params)));
    }
    for channel in 0..3 {
        let (max, count) = diff_stats(&runs[0].1, &runs[1].1, 4, channel);
        assert_eq!(
            max, 0,
            "rounding-boundary values differ across tile sizes on channel {channel} ({count} px)"
        );
    }
    // Non-vacuous + strictly-between: sample the filled corridor pixels.
    let off_params = {
        let mut p = params.clone();
        p.hole_fill.mode = HoleFillMode::Off;
        p.tile_size = 64;
        p
    };
    let holes = hole_mask_of(&render_rgba8(&images, &cameras, &off_params), ow, oh);
    // Restrict the assertion to the interior CORRIDOR component (every one
    // of its pixels is <= 2 px from a donor, so 64 iterations converge it):
    // its committed values must sit strictly between the donor encodings.
    // (Deep pixels near the reach isobar legitimately commit values close
    // to their zero initial state — the finite-iteration diffusion's honest
    // result; see the reach-set test above.)
    let corridor = component_of(&holes, ow, oh, 10 * ow + ow / 2);
    assert!(holes[10 * ow + ow / 2]);
    let mut checked = 0usize;
    let mut strictly_between = 0usize;
    for &i in &corridor {
        assert!(
            holes[i] && runs[0].1[i * 4 + 3] == 255,
            "the corridor must fill at reach 64"
        );
        let v = runs[0].1[i * 4] as i32;
        assert!(
            (26..=158).contains(&v),
            "the corridor value {v} must stay within the donor encodings"
        );
        if 26 < v && v < 158 {
            strictly_between += 1;
        }
        checked += 1;
    }
    assert!(checked > 0, "the corridor must fill");
    assert!(
        strictly_between > 0,
        "the corridor midpoint must land strictly between the donor encodings          (the rounding-sensitive region)"
    );
}

// ---- Production render regression (2026-11-13) ----
//
// Vertically varying coverage,
// multiple tile rows, a component crossing tile-row boundaries, multiple
// tile sizes + untiled reference, eligible pixels actually fill, oversized
// components actually remain unfilled.
//
// Fixture: the wide yawed pair (512x192, tile 64 => 3 tile rows). Coverage
// varies vertically (uncovered top/bottom latitude bands, covered equator);
// the ENTIRE uncovered region is one border-connected giant component
// crossing every tile-row AND tile-column boundary.
//
// Discrimination (failing-before argument): the previous
// `record_tile_center` read each tile's TOP-HALO rows as its center rows.
// With iterations 40 the context halo is 128, so at tile 64/96/192 every
// work rect spans the full canvas height (clamped) and every tile below the
// first tile row recorded the CANVAS-TOP rows' coverage into its own center
// rows. At tile 64 the mis-staged staging therefore marks the WHOLE canvas
// as one hole (w*h = 98304 px, all rows read from the all-hole top band),
// while the correct staging marks the real giant border component
// (strictly fewer pixels than the canvas: the equator's middle columns are
// covered). Choosing `max_area = giant_area` (< canvas area, inclusive)
// puts the two stagings on OPPOSITE sides of the area gate: correct =>
// component eligible => the reach set actually fills; mis-staged =>
// w*h > max_area => nothing fills and the tiled render diverges from the
// untiled reference (which never mis-records: its single chunk has
// work_y0 == tile_y0). The fixed implementation must render the tiled
// outputs byte-identical to the untiled reference.

/// Independent u32-clean reach oracle: 1 for hole pixels within Manhattan
/// distance `reach` of any covered pixel (BFS wavefronts, explicit u32
/// depth, guard before increment — the same finite-domain contract
/// pinned in `fill::tests`, re-derived here on canvas scale).
fn reach_set_oracle(is_hole: &[bool], ow: usize, oh: usize, reach: u32) -> Vec<u8> {
    let mut expect = vec![0u8; ow * oh];
    let mut dist = vec![u32::MAX; ow * oh];
    let mut frontier = Vec::new();
    for p in 0..ow * oh {
        if !is_hole[p] {
            dist[p] = 0;
            frontier.push(p);
        }
    }
    let mut depth = 0u32;
    while !frontier.is_empty() && depth < reach {
        depth += 1;
        let mut next = Vec::new();
        for &p in &frontier {
            let x = p % ow;
            let y = p / ow;
            for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                let nx = x as isize + dx;
                let ny = y as isize + dy;
                if nx < 0 || ny < 0 || nx >= ow as isize || ny >= oh as isize {
                    continue;
                }
                let q = ny as usize * ow + nx as usize;
                if is_hole[q] && dist[q] == u32::MAX {
                    dist[q] = depth;
                    expect[q] = 1;
                    next.push(q);
                }
            }
        }
        frontier = next;
    }
    expect
}

#[test]
fn s1_production_render_regression_row_crossing_components_across_tile_sizes() {
    let iterations = 40u32;
    let reach = aurastitch_core::fill::fill_reach_for_iterations(iterations);

    // Fill-OFF reference: the true hole mask.
    let (images, cameras, params_off) = wide_fixture_params(64, fill_params(u32::MAX, iterations));
    let mut off_params = params_off.clone();
    off_params.hole_fill.mode = HoleFillMode::Off;
    let off = render_rgba8(&images, &cameras, &off_params);
    let (ow, oh) = params_off.editor.output_size();
    let (ow, oh) = (ow as usize, oh as usize);
    let is_hole: Vec<bool> = (0..ow * oh).map(|i| off[i * 4 + 3] == 0).collect();
    let hole_count = is_hole.iter().filter(|h| **h).count();
    assert!(hole_count > 0, "fixture: uncovered bands exist");

    // Vertically varying coverage: top-band row, equator row and bottom-band
    // row must have DIFFERENT hole patterns (rows 0 and oh-1 are full-width
    // bands; the equator row has covered middle columns).
    let row_holes = |y: usize| (0..ow).filter(|&x| is_hole[y * ow + x]).count();
    assert_eq!(
        row_holes(0),
        ow,
        "fixture: canvas-top row is an uncovered band"
    );
    assert!(
        row_holes(oh / 2) < ow,
        "fixture: equator row has covered middle columns"
    );
    assert_eq!(
        row_holes(oh - 1),
        ow,
        "fixture: canvas-bottom row is an uncovered band"
    );
    assert_ne!(
        row_holes(0),
        row_holes(oh / 2),
        "coverage varies vertically"
    );

    // ONE giant border-connected component crossing tile-row boundaries.
    let seed = 0usize; // canvas corner: inside the top band
    assert!(is_hole[seed]);
    let giant = component_of(&is_hole, ow, oh, seed);
    let giant_area = giant.len();
    let rows_spanned: std::collections::BTreeSet<usize> = giant.iter().map(|p| p / ow).collect();
    assert!(
        rows_spanned.len() >= 3,
        "fixture: the component must cross at least 3 tile rows (spans {})",
        rows_spanned.len()
    );
    assert!(
        giant_area < ow * oh,
        "fixture: the covered equator middle must exist ({giant_area} < {})",
        ow * oh
    );

    // max_area = giant_area (inclusive): correct staging => eligible =>
    // reach set fills; a whole-canvas mis-staging (w*h px) would exceed the
    // limit and fill nothing.
    let max_area = giant_area as u32;
    let untiled_tile = 512u32; // >= canvas: ONE chunk (untiled reference)

    let mut runs = Vec::new();
    for tile in [64u32, 96, 192, untiled_tile] {
        let (images, cameras, mut params) =
            wide_fixture_params(tile, fill_params(max_area, iterations));
        params.tile_size = tile;
        runs.push((tile, render_rgba8(&images, &cameras, &params)));
    }

    // Byte-identical across ALL tile sizes including the untiled reference.
    for (tile, out) in runs.iter().skip(1) {
        assert_eq!(
            runs[0].1, *out,
            "fill-ON render at tile {tile} differs from the untiled reference (staging must be schedule-independent)"
        );
    }

    // Eligible pixels actually fill: the filled footprint equals the
    // independent reach-set oracle (the giant component is eligible).
    let expect = reach_set_oracle(&is_hole, ow, oh, reach);
    let filled_total = expect.iter().filter(|&&v| v == 1).count();
    assert!(filled_total > 0, "fixture: the reach set is non-empty");
    let on = &runs[0].1;
    let mut mismatches = 0usize;
    let mut first = None;
    for p in 0..ow * oh {
        if !is_hole[p] {
            continue;
        }
        let filled = on[p * 4 + 3] == 255;
        if filled != (expect[p] == 1) {
            mismatches += 1;
            if first.is_none() {
                first = Some((p % ow, p / ow, expect[p], filled));
            }
        }
    }
    assert!(
        mismatches == 0,
        "filled footprint diverges from the reach set at {mismatches} hole pixels (first at {first:?})"
    );
    // Non-vacuous in BOTH directions: some eligible pixels filled, and the
    // deep interior (beyond reach) stayed unfilled.
    let deep_unfilled = is_hole
        .iter()
        .enumerate()
        .filter(|(p, h)| **h && expect[*p] == 0)
        .filter(|(p, _)| on[p * 4 + 3] == 0)
        .count();
    assert!(
        deep_unfilled > 0,
        "fixture: deep band interior must stay unfilled"
    );

    // Oversized stays unfilled: a limit far below the giant component's
    // area keeps EVERY hole pixel unfilled, at tiled and untiled sizes.
    for tile in [64u32, untiled_tile] {
        let (images, cameras, mut params) =
            wide_fixture_params(tile, fill_params(1000, iterations));
        params.tile_size = tile;
        let out = render_rgba8(&images, &cameras, &params);
        let filled = (0..ow * oh)
            .filter(|&p| is_hole[p] && out[p * 4 + 3] == 255)
            .count();
        assert_eq!(
            filled, 0,
            "oversized component must stay unfilled at every tile size (tile {tile}; filled {filled})"
        );
    }
}

// ---- Cancellation through the analysis path ----

/// Cancellation through the production analysis helper
/// (`compute_hole_area_staging_with_cancel`): deterministic cancel-after-N
/// polls — including while the FIRST (giant) component is being traversed —
/// yields the DISTINCT `Error::Cancelled`, publishes no staging, and a
/// retry without cancellation matches an independently computed oracle.
#[test]
fn s2_hole_area_staging_cancelled_is_distinct_and_retry_matches_the_oracle() {
    let (images, cameras, params_off) = wide_fixture_params(64, fill_params(u32::MAX, 40));
    let mut off_params = params_off.clone();
    off_params.hole_fill.mode = HoleFillMode::Off;
    let off = render_rgba8(&images, &cameras, &off_params);
    let (ow, oh) = params_off.editor.output_size();
    let (ow, oh) = (ow as usize, oh as usize);
    let is_hole: Vec<bool> = (0..ow * oh).map(|i| off[i * 4 + 3] == 0).collect();

    // Independent verdict oracle: the giant border component exceeds the
    // limit => every hole pixel ineligible; covered pixels carry no verdict.
    let max_area = 50_000u32;
    let giant = component_of(&is_hole, ow, oh, 0);
    assert!(
        giant.len() > max_area as usize,
        "fixture: giant component over the limit"
    );
    let expect: Vec<u8> = (0..ow * oh)
        .map(|p| {
            if is_hole[p] {
                HoleAreaStaging::HOLE_INELIGIBLE
            } else {
                0
            }
        })
        .collect();

    // The gate must be ACTIVE for these params (finite max_area), else the
    // helper would return GateInactive and the cancellation would be
    // untestable. Build the render params with the SAME finite limit.
    let (_, _, params) = wide_fixture_params(64, fill_params(max_area, 40));
    let seam = seam_half_split(params.editor.output_size().0, params.editor.output_size().1);

    let run = |cancel_after: u64| -> Result<
        aurastitch_core::fill::area::HoleAreaAnalysis,
        aurastitch_core::Error,
    > {
        let polls = std::sync::atomic::AtomicU64::new(0);
        let fire = || {
            polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 > cancel_after
        };
        aurastitch_core::final_render_quality::compute_hole_area_staging_with_cancel(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            None,
            Some(&seam),
            None,
            Some(&fire),
        )
    };

    // Cancel swept across poll counts: 0/1 fire inside the FIRST (giant)
    // component's wavefronts; larger values fire between components / in
    // the verdict pass. Every outcome: the DISTINCT cancellation error.
    for cancel_after in [0u64, 1, 3, 50, 500] {
        let res = run(cancel_after);
        match res {
            Err(aurastitch_core::Error::Cancelled) => {}
            other => panic!(
                "cancel_after={cancel_after}: expected the DISTINCT Error::Cancelled, got {:?}",
                other.as_ref().map(|_| "Ok(..)").map_err(|e| e.to_string())
            ),
        }
    }

    // Retry without cancellation: Ok(Staged) and the verdicts match the
    // independent oracle (giant component ineligible everywhere).
    let staged = run(u64::MAX).expect("uncancelled analysis must succeed");
    match staged {
        aurastitch_core::fill::area::HoleAreaAnalysis::Staged(s) => {
            assert_eq!(s.dims(), (ow as u32, oh as u32));
            assert_eq!(
                s.raw_mask(),
                expect.as_slice(),
                "retried staging verdicts must match the independent component oracle"
            );
        }
        other => panic!("expected Staged(..), got {other:?}"),
    }

    // Nothing published from incomplete analysis: the render path maps the
    // cancelled analysis to Error::Cancelled BEFORE any tile commit — a
    // render with a firing cancel callback returns the distinct error and
    // its in-memory output never becomes a valid completed render (the
    // resume-equivalence contract is pinned by
    // `fill_render_resumes_byte_identically_after_cancellation`).
    use aurastitch_core::final_render_quality::RenderTileId;
    let mut out = InMemoryTiledOutput::default();
    let polls = std::sync::atomic::AtomicU64::new(0);
    let fire = || polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 > 1;
    let tiles: Vec<RenderTileId> = (0..(oh as u32).div_ceil(64))
        .flat_map(|ty| (0..(ow as u32).div_ceil(64)).map(move |tx| RenderTileId { tx, ty }))
        .collect();
    let res = render_quality_to_output_ordered_tiles_with_cancel(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        Some(&seam_half_split(ow as u32, oh as u32)),
        None,
        &tiles,
        Some(&fire),
        true,
    );
    assert!(matches!(res, Err(aurastitch_core::Error::Cancelled)));
}

/// Measured end-to-end cancellation latency of the fill-ON render path
/// (cancel fires deterministically after the analysis has begun, inside
/// the giant component's traversal): observed range over ~5 runs, printed
/// for the evidence log — NO invented guarantee, no CI wall-time assertion.
#[test]
#[ignore = "evidence measurement; run explicitly with --ignored"]
fn s2_cancellation_end_to_end_latency_over_five_runs() {
    use aurastitch_core::final_render_quality::RenderTileId;
    let (images, cameras, mut params) = wide_fixture_params(64, fill_params(50_000, 200));
    params.tile_size = 64;
    let (ow, oh) = params.editor.output_size();
    let seam = seam_half_split(ow, oh);
    let tiles: Vec<RenderTileId> = (0..oh.div_ceil(64))
        .flat_map(|ty| (0..ow.div_ceil(64)).map(move |tx| RenderTileId { tx, ty }))
        .collect();
    for run in 1..=5u32 {
        let mut out = InMemoryTiledOutput::default();
        let polls = std::sync::atomic::AtomicU64::new(0);
        // Fires once classification is underway (past the giant component's
        // first wavefront polls).
        let fire = || polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 > 2;
        let t0 = std::time::Instant::now();
        let res = render_quality_to_output_ordered_tiles_with_cancel(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam),
            None,
            &tiles,
            Some(&fire),
            true,
        );
        let dt = t0.elapsed();
        assert!(matches!(res, Err(aurastitch_core::Error::Cancelled)));
        println!("cancellation latency run {run}: {dt:?} (cancel after analysis start)");
    }
}

// ---- Fill-ON production resource measurements ----
//
// Production-path measurement harness for the resource target: many-small-hole
// and one-large-hole cases plus a fill-OFF control, through the REAL quality
// render (MemmapTiledOutput so disk use is measurable). Wall time is printed
// per case; peak RSS is measured EXTERNALLY by running this one test under
// `/usr/bin/time -l` (per-case RSS needs one process per case, so the case is
// selected by AURASTITCH_S2_CASE=off|small|large; without the env var the test
// runs all three sequentially for the in-repo record). Ignored by default —
// evidence harness, not a regression gate.

/// Single-camera fixture whose footprint fully covers the cropped output, so
/// holes come ONLY from the red mask (source 1024x512, f=512: footprint
/// lon +-45deg / lat +-26.6deg; crop 2000x600 of an 8192x4096 equirect =
/// lon +-43.9deg / lat +-13.2deg — strictly inside the footprint).
fn single_camera_fixture(
    mask_values: Option<Vec<u8>>,
    tile: u32,
    hole_fill: HoleFillParams,
) -> (
    Vec<DynamicImage>,
    Vec<CameraPose>,
    QualityRenderParams,
    BTreeMap<u32, MaskImage>,
) {
    let iw = 1024u32;
    let ih = 512u32;
    let (ow, oh) = (8192u32, 4096u32);
    let mut img = RgbaImage::new(iw, ih);
    for y in 0..ih {
        for x in 0..iw {
            img.put_pixel(
                x,
                y,
                Rgba([
                    (x % 251) as u8,
                    (y % 241) as u8,
                    ((x / 7 + y / 5) % 199) as u8,
                    255,
                ]),
            );
        }
    }
    let images = vec![DynamicImage::ImageRgba8(img)];
    let cameras = vec![cam_yaw_deg(0.0, 512.0)];
    let mut params = base_params(tile, ow, oh, hole_fill);
    params.editor.crop_rect = Some(aurastitch_core::panorama::CropRect {
        x: 3096,
        y: 1748,
        width: 2000,
        height: 600,
    });
    let mut masks = BTreeMap::new();
    if let Some(values) = mask_values {
        masks.insert(0u32, MaskImage::new(iw, ih, values).expect("mask"));
    }
    (images, cameras, params, masks)
}

fn s2_measurement_case(name: &str) {
    use aurastitch_core::fill::area::HoleAreaAnalysis;
    use aurastitch_core::render::MemmapTiledOutput;

    let tile = 256u32;
    let iterations = 200u32;
    let iw = 1024u32;
    let ih = 512u32;

    // Mask patterns (3 bytes/px RGB; red 255 = excluded).
    let checkerboard: Vec<u8> = (0..iw * ih)
        .flat_map(|p| {
            let (x, y) = (p % iw, p / iw);
            let red = u8::from(((x / 4) + (y / 4)) % 2 == 0) * 255;
            [red, 0, 0]
        })
        .collect();
    let big_block: Vec<u8> = (0..iw * ih)
        .flat_map(|p| {
            let (x, y) = (p % iw, p / iw);
            let inside = x > 384 && x < 640 && y > 128 && y < 384;
            let red = if inside { 0 } else { 255 };
            [red, 0, 0]
        })
        .collect();

    let (mask_values, label): (Option<Vec<u8>>, &str) = match name {
        "small" => (Some(checkerboard), "many-small-hole"),
        "large" => (Some(big_block), "one-large-hole"),
        _ => (Some(checkerboard), "fill-OFF CONTROL (many-small mask)"),
    };
    let (images, cameras, mut params, masks) =
        single_camera_fixture(mask_values, tile, fill_params(50_000, iterations));
    if name == "off" {
        params.hole_fill.mode = HoleFillMode::Off;
    }
    params.masks = masks.clone();
    let (cw, ch) = params.editor.output_size();

    // Sanity (once per case): report the analysis staging stats through the
    // production helper (this is ALSO the measured analysis-pass cost; the
    // full render below recomputes it internally by design).
    let t_analysis = std::time::Instant::now();
    let stats = if params.hole_fill.mode == HoleFillMode::Diffuse {
        match aurastitch_core::final_render_quality::compute_hole_area_staging_with_cancel(
            &images,
            &cameras,
            &params.editor,
            &masks,
            &params,
            None,
            None,
            None,
            None,
        )
        .expect("analysis succeeds")
        {
            HoleAreaAnalysis::Staged(s) => {
                let (components, eligible_components, eligible_px, ineligible_px) =
                    s.stats(params.hole_fill.max_area);
                format!(
                    "staging stats: components={components} eligible_components={eligible_components} eligible_px={eligible_px} ineligible_px={ineligible_px}"
                )
            }
            HoleAreaAnalysis::GateInactive => "staging: GATE INACTIVE (unexpected)".to_string(),
        }
    } else {
        "staging: none (fill OFF control)".to_string()
    };
    let analysis_dt = t_analysis.elapsed();

    // Full production render through the disk-backed tiled output (the
    // measured wall time INCLUDES the internal Auto analysis pass).
    let dir = std::env::temp_dir().join("aurastitch-fillon");
    std::fs::create_dir_all(&dir).unwrap();
    let out_path = dir.join(format!("{name}.rgba8.raw"));
    let t_render = std::time::Instant::now();
    let mut out = MemmapTiledOutput::new(out_path.clone());
    aurastitch_core::final_render_quality::render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .expect("production render succeeds");
    out.flush().unwrap();
    let render_dt = t_render.elapsed();
    let disk = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    let _ = std::fs::remove_file(&out_path);
    let _ = masks;
    println!(
        "fill-on measurement [{name}] ({label}): canvas={cw}x{ch} tile={tile} iterations={iterations} max_area={} sources={} analysis_pass={analysis_dt:?} full_render_incl_analysis={render_dt:?} disk_bytes={disk} {stats}",
        params.hole_fill.max_area,
        images.len(),
    );
}

#[test]
#[ignore = "evidence measurement; run per case under /usr/bin/time -l with AURASTITCH_S2_CASE=<off|small|large>"]
fn s2_fill_on_resource_measurement_many_small_and_one_large() {
    match std::env::var("AURASTITCH_S2_CASE").as_deref() {
        Ok("off") => s2_measurement_case("off"),
        Ok("small") => s2_measurement_case("small"),
        Ok("large") => s2_measurement_case("large"),
        _ => {
            // Full matrix in one process (in-repo record; per-case peak RSS
            // is only meaningful from the split runs).
            s2_measurement_case("off");
            s2_measurement_case("small");
            s2_measurement_case("large");
        }
    }
}

/// ADR-0038: the worker pool must commit exactly the bytes of the legacy
/// sequential loop (`render_threads = 1`). Many small tiles, seam ownership,
/// multiband, feather and hole fill are all active so every shared sink the
/// pool writes into (output, seam memo, hole-area staging) is exercised.
#[test]
fn parallel_tile_pool_matches_the_sequential_loop_bytes() {
    let (images, cameras, mut params) = wide_fixture_params(48, fill_params(u32::MAX, 64));
    params.multiband_levels = Some(3);
    params.feather_radius = 2;
    params.render_threads = 1;
    let sequential = render_rgba8(&images, &cameras, &params);
    for threads in [2, 4, 6] {
        params.render_threads = threads;
        let pooled = render_rgba8(&images, &cameras, &params);
        assert!(
            sequential == pooled,
            "render_threads={threads} changed output bytes: {:?}",
            diff_stats(&sequential, &pooled, 1, 0)
        );
    }
}
