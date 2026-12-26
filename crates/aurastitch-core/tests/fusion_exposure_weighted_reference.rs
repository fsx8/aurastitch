//! Compares `FusionAlgorithm::ExposureWeighted` with an outside reference
//! render of the same three brackets.
//!
//! The brackets run through the `blend::score` weights, the Σw·I/Σw blend
//! (`FeatherBlender`, the per-pixel form of the recipe) and the 0.730
//! linear-light output gain. A strip of hard structure is excluded: there
//! the reference also blends across scales.

use aurastitch_core::blend::feather::FeatherBlender;
use aurastitch_core::blend::score::{
    fusion_score_tiles_with_params, FusionAlgorithm, FusionScoreParams, EXPOSURE_WEIGHT_GAIN,
};
use aurastitch_core::blend::{BlendTileContext, Blender};
use aurastitch_core::color::transfer::{linear_f32_to_srgb_u8, srgb_u8_to_linear_f32};

const SRC_W: usize = 1200;
const SRC_H: usize = 800;
/// Output col = source col + OUT_X_OFFSET (integer shift, scale exactly 1; rows
/// map directly).
const OUT_X_OFFSET: usize = 366;
/// The fixture's hard-structure strip plus a 4 px margin.
const STRIP_S0: usize = 948;
const STRIP_S1: usize = 972;
const STRIP_HALO: usize = 4;

/// Point checks: (x, y, code in the reference render).
const POINT_CHECKS: [(usize, usize, f64); 6] = [
    (600, 400, 116.0),
    (300, 200, 109.0),
    (900, 600, 133.0),
    (150, 650, 95.0),
    (1050, 150, 103.0),
    (200, 100, 70.0),
];

/// The reference renders come from another program and are not ours to publish;
/// they stay outside the repository and this comparison only runs where they
/// are present.
fn local_fixtures() -> std::path::PathBuf {
    std::env::var_os("AURASTITCH_LOCAL_FIXTURES")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
}

fn fixture_path(name: &str) -> std::path::PathBuf {
    local_fixtures().join("ptgui12_arm").join(name)
}

/// Decodes a 24bpp bottom-up BMP into interleaved RGB8 (the brackets' shape;
/// the render TIFF is read through the `tiff` crate).
fn read_bmp24_rgb8(path: &std::path::Path) -> Vec<u8> {
    let data = std::fs::read(path).expect("fixture BMP readable");
    assert_eq!(&data[0..2], b"BM", "not a BMP");
    let off = u32::from_le_bytes(data[10..14].try_into().unwrap()) as usize;
    let (w, h) = {
        let raw_w = i32::from_le_bytes(data[18..22].try_into().unwrap());
        let raw_h = i32::from_le_bytes(data[22..26].try_into().unwrap());
        assert!(raw_h > 0, "expected a bottom-up BMP");
        (raw_w as usize, raw_h as usize)
    };
    let bpp = u16::from_le_bytes(data[28..30].try_into().unwrap());
    assert_eq!(bpp, 24, "expected 24bpp");
    assert_eq!((w, h), (SRC_W, SRC_H));
    let row_size = (w * 3).div_ceil(4) * 4;
    let mut out = vec![0u8; w * h * 3];
    for y in 0..h {
        // File order is bottom-up BGR.
        let src_row = off + (h - 1 - y) * row_size;
        for x in 0..w {
            let b = src_row + x * 3;
            out[(y * w + x) * 3] = data[b + 2];
            out[(y * w + x) * 3 + 1] = data[b + 1];
            out[(y * w + x) * 3 + 2] = data[b];
        }
    }
    out
}

/// Reads the packed watermark exclusion mask (README: 1 bit/px, row-major,
/// MSB-first, 1 = excluded).
fn read_watermark_mask() -> Vec<bool> {
    let packed = std::fs::read(fixture_path("watermark_mask.bin")).expect("mask readable");
    assert_eq!(packed.len(), SRC_W * SRC_H / 8);
    let mut out = Vec::with_capacity(SRC_W * SRC_H);
    for byte in packed {
        for i in 0..8 {
            out.push(byte & (1 << (7 - i)) != 0);
        }
    }
    out
}

/// Decodes the committed render TIFF to interleaved RGB8 (the file carries
/// an alpha sample that the decoder exposes as RGBA).
fn read_render_tiff() -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(fixture_path("ptgui12_render.tif")).expect("render readable");
    let mut decoder = tiff::decoder::Decoder::new(file).expect("tiff header ok");
    let (w, h) = decoder.dimensions().expect("tiff dims");
    let px = (w as usize) * (h as usize);
    match decoder.read_image().expect("tiff decode") {
        tiff::decoder::DecodingResult::U8(v) => {
            let stride = v.len() / px;
            assert!(stride == 3 || stride == 4, "expected 8-bit RGB(A) TIFF");
            let mut rgb = Vec::with_capacity(px * 3);
            for p in 0..px {
                rgb.extend_from_slice(&v[p * stride..p * stride + 3]);
            }
            (w, h, rgb)
        }
        _ => panic!("expected 8-bit RGB TIFF"),
    }
}

/// Runs the arm's fused pipeline on the committed brackets: linear tiles →
/// the `score.rs` arm → Σw·I/Σw (FeatherBlender, full-coverage weights) →
/// the arm's linear-light output gain → sRGB-encode. Returns the 8-bit
/// result, source domain. The gain is applied for BOTH algorithms so the
/// cross-arm discrimination below isolates the score switch itself.
fn fuse_brackets(algorithm: FusionAlgorithm) -> Vec<u8> {
    let bright = read_bmp24_rgb8(&fixture_path("probe4_bright.bmp"));
    let dark = read_bmp24_rgb8(&fixture_path("probe4_dark.bmp"));
    let px = SRC_W * SRC_H;
    let mut tiles = Vec::with_capacity(2);
    for raw in [&bright, &dark] {
        let mut tile = vec![0.0f32; px * 3];
        for (p, slot) in tile.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            for (c, v) in slot.iter_mut().enumerate() {
                *v = srgb_u8_to_linear_f32(raw[p * 3 + c]);
            }
        }
        tiles.push(tile);
    }
    let weights = vec![vec![1.0f32; px], vec![1.0f32; px]];
    // The score: the pure exposure weight exp(BETA·L); the
    // cross-tile max normalization inside is a scale the Σw·I/Σw blend
    // cancels.
    let scores = fusion_score_tiles_with_params(
        &tiles,
        &weights,
        SRC_W as u32,
        SRC_H as u32,
        FusionScoreParams {
            algorithm,
            ..FusionScoreParams::default()
        },
    );
    let blended = FeatherBlender { radius: 0 }
        .blend_tile(&BlendTileContext {
            tile_w: SRC_W as u32,
            tile_h: SRC_H as u32,
            image_tiles_rgb: &tiles,
            weight_tiles: &weights,
            score_tiles: Some(&scores),
            validity_tiles: None,
        })
        .expect("blend");
    // The arm's output gain, applied exactly like the render inners do
    // (RGB only — alpha is coverage).
    let mut out = vec![0u8; px * 3];
    for (p, slot) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        for (c, v) in slot.iter_mut().enumerate() {
            *v = linear_f32_to_srgb_u8(blended.rgba[p * 4 + c] * EXPOSURE_WEIGHT_GAIN as f32);
        }
    }
    out
}

#[test]
fn exposure_weighted_fusion_matches_the_reference_render() {
    if !fixture_path("watermark_mask.bin").is_file() {
        eprintln!("skipped: AURASTITCH_LOCAL_FIXTURES has no reference renders");
        return;
    }
    let (out_w, out_h, render) = read_render_tiff();
    // Geometry sanity: 1932×800 — the source view at the
    // source's own pixel focal, integer-shifted into out-cols [366, 1566).
    // (The margins are near-black but carry watermark-text remnants, so no
    // exact-black assert here.)
    assert_eq!(
        (out_w, out_h),
        (1200 + 2 * OUT_X_OFFSET as u32, 800),
        "render geometry changed"
    );

    let ours = fuse_brackets(FusionAlgorithm::ExposureWeighted);
    let mask = read_watermark_mask();
    let strip = |x: usize| x + STRIP_HALO >= STRIP_S0 && x < STRIP_S1 + STRIP_HALO;
    let clean: Vec<usize> = (0..SRC_W * SRC_H)
        .filter(|&p| !mask[p] && !strip(p % SRC_W))
        .collect();
    assert!(
        clean.len() > 850_000,
        "exclusion rules left too few clean pixels: {}",
        clean.len()
    );

    // Per-pixel error on the G channel (the grayscale scene makes R/G/B agree
    // to sub-code outside the watermark).
    let mut errs: Vec<f64> = Vec::with_capacity(clean.len());
    let mut over10 = 0usize;
    for &p in &clean {
        let got = f64::from(ours[p * 3 + 1]);
        let want =
            f64::from(render[((p / SRC_W) * out_w as usize + p % SRC_W + OUT_X_OFFSET) * 3 + 1]);
        let e = (got - want).abs();
        if e > 10.0 {
            over10 += 1;
        }
        errs.push(e);
    }
    errs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = errs.len();
    let rms = (errs.iter().map(|e| e * e).sum::<f64>() / n as f64).sqrt();
    let p95 = errs[(0.95 * (n - 1) as f64) as usize];
    let max = errs[n - 1];
    // Gates.
    assert!(rms <= 2.0, "rms {rms:.3} > 2");
    assert!(p95 <= 3.0, "p95 {p95} > 3");
    assert!(max <= 8.0, "max {max} > 8");
    assert_eq!(over10, 0, "pixels above 10 codes");
    // R/B channels carry the same agreement (sub-code channel spread only).
    for c in [0usize, 2] {
        let rms_c = (clean
            .iter()
            .map(|&p| {
                let got = f64::from(ours[p * 3 + c]);
                let want = f64::from(
                    render[((p / SRC_W) * out_w as usize + p % SRC_W + OUT_X_OFFSET) * 3 + c],
                );
                (got - want) * (got - want)
            })
            .sum::<f64>()
            / n as f64)
            .sqrt();
        assert!(rms_c <= 2.0, "channel {c} rms {rms_c:.3} > 2");
    }

    // Point checks: within ±4 codes of the reference.
    for (x, y, observed) in POINT_CHECKS {
        let p = y * SRC_W + x;
        assert!(!mask[p] && !strip(x), "point check ({x},{y}) not clean");
        let got = f64::from(ours[p * 3 + 1]);
        assert!(
            (got - observed).abs() <= 4.0,
            "point check ({x},{y}): ours={got} observed={observed}"
        );
    }

    // The default algorithm on the same brackets must differ clearly from
    // this render (about 20 rms), so the setting really switches.
    let default_arm = fuse_brackets(FusionAlgorithm::Default);
    let mean_abs: f64 = clean
        .iter()
        .map(|&p| (f64::from(default_arm[p * 3 + 1]) - f64::from(ours[p * 3 + 1])).abs())
        .sum::<f64>()
        / n as f64;
    let rms_vs_render: f64 = (clean
        .iter()
        .map(|&p| {
            let want = f64::from(
                render[((p / SRC_W) * out_w as usize + p % SRC_W + OUT_X_OFFSET) * 3 + 1],
            );
            let e = f64::from(default_arm[p * 3 + 1]) - want;
            e * e
        })
        .sum::<f64>()
        / n as f64)
        .sqrt();
    assert!(
        rms_vs_render >= 15.0,
        "default fusion must misfit the exposure-weighted reference by ~20 rms, \
         got {rms_vs_render:.2} (arm-pair mean |diff| {mean_abs:.2})"
    );
}
