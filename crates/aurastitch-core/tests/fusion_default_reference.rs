//! Compares the default exposure-fusion recipe (`FusionAlgorithm::Default`)
//! with an outside reference render of the same three brackets.
//!
//! The brackets run through the code path the render uses: the
//! `blend::score` algorithm, the linear-to-code tile encode, the
//! `blend::fusion_multires::FusionMultiResBlender` blend, then the
//! code-space 0.925 gain and decode. The fixture has one strip of hard
//! structure (columns 944 to 976); it is gated on its own because the coarse
//! band dominates there. Measured on the clean region: rms 9.6, p95 23,
//! max 33; on the strip: rms 11 to 14.5. The gates sit about 10% above.

use aurastitch_core::blend::feather::FeatherBlender;
use aurastitch_core::blend::fusion_multires::FusionMultiResBlender;
use aurastitch_core::blend::score::{
    fusion_output_code_space_to_linear, fusion_score_tiles_with_params,
    fusion_tiles_linear_to_code_space, FusionAlgorithm, FusionScoreParams, EXPOSURE_WEIGHT_GAIN,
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
    (600, 400, 136.0),
    (300, 200, 134.0),
    (900, 600, 140.0),
    (150, 650, 122.0),
    (1050, 150, 124.0),
    (200, 100, 93.0),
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
    local_fixtures().join("ptgui_default_render").join(name)
}

fn exposure_weighted_fixture_path(name: &str) -> std::path::PathBuf {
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

/// Reads a packed watermark exclusion mask (README: 1 bit/px, row-major,
/// MSB-first, 1 = excluded).
fn read_watermark_mask(path: &std::path::Path) -> Vec<bool> {
    let packed = std::fs::read(path).expect("mask readable");
    assert_eq!(packed.len(), SRC_W * SRC_H / 8);
    let mut out = Vec::with_capacity(SRC_W * SRC_H);
    for byte in packed {
        for i in 0..8 {
            out.push(byte & (1 << (7 - i)) != 0);
        }
    }
    out
}

/// Decodes a committed render TIFF to interleaved RGB8 (the files carry an
/// alpha sample that the decoder exposes as RGBA).
fn read_render_tiff(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path).expect("render readable");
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

/// Runs one algorithm's fused pipeline on the committed brackets, exactly
/// like the render inners do: linear tiles → the `score.rs` algorithm →
/// (Default only) the linear→code tile encode → the algorithm's blend site
/// → the algorithm's output transform → sRGB-encode. Returns the 8-bit
/// result, source domain. Default runs the pinned multi-res operator
/// (`FusionMultiResBlender`); its 0.925 code-space gain lives inside the
/// code-space decode helper. ExposureWeighted uses the per-pixel Σw·I/Σw
/// `FeatherBlender` and its 0.730 linear-light gain.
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
    // The score (for Default the encoded-luma Gaussian + blurred contrast;
    // the cross-tile max normalization inside is a scale the normalized
    // contract weights cancel).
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
    // Default fuses in gamma (code) space: encode the tiles BEFORE the
    // blend (the score above already ran on the linear tiles).
    if algorithm == FusionAlgorithm::Default {
        fusion_tiles_linear_to_code_space(&mut tiles);
    }
    let blended = match algorithm {
        FusionAlgorithm::Default => FusionMultiResBlender { feather: 0 }
            .blend_tile(&BlendTileContext {
                tile_w: SRC_W as u32,
                tile_h: SRC_H as u32,
                image_tiles_rgb: &tiles,
                weight_tiles: &weights,
                score_tiles: Some(&scores),
                validity_tiles: None,
            })
            .expect("blend"),
        FusionAlgorithm::ExposureWeighted => FeatherBlender { radius: 0 }
            .blend_tile(&BlendTileContext {
                tile_w: SRC_W as u32,
                tile_h: SRC_H as u32,
                image_tiles_rgb: &tiles,
                weight_tiles: &weights,
                score_tiles: Some(&scores),
                validity_tiles: None,
            })
            .expect("blend"),
    };
    // The algorithm's output transform, applied exactly like the render
    // inners (RGB only — alpha is coverage).
    let mut rgba = blended.rgba;
    if algorithm == FusionAlgorithm::Default {
        fusion_output_code_space_to_linear(&mut rgba);
    }
    let mut out = vec![0u8; px * 3];
    for (p, slot) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        for (c, v) in slot.iter_mut().enumerate() {
            let linear = match algorithm {
                FusionAlgorithm::Default => rgba[p * 4 + c],
                FusionAlgorithm::ExposureWeighted => rgba[p * 4 + c] * EXPOSURE_WEIGHT_GAIN as f32,
            };
            *v = linear_f32_to_srgb_u8(linear);
        }
    }
    out
}

fn strip_excluded(x: usize) -> bool {
    x + STRIP_HALO >= STRIP_S0 && x < STRIP_S1 + STRIP_HALO
}

#[test]
fn default_fusion_matches_the_reference_render() {
    if !fixture_path("watermark_mask.bin").is_file() {
        eprintln!("skipped: AURASTITCH_LOCAL_FIXTURES has no reference renders");
        return;
    }
    let (out_w, out_h, render) = read_render_tiff(&fixture_path("default_render.tif"));
    // Geometry sanity: 1932×800 — the source view at the
    // source's own pixel focal, integer-shifted into out-cols [366, 1566).
    assert_eq!(
        (out_w, out_h),
        (1200 + 2 * OUT_X_OFFSET as u32, 800),
        "render geometry changed"
    );

    let ours = fuse_brackets(FusionAlgorithm::Default);
    let ours_exposure_weighted = fuse_brackets(FusionAlgorithm::ExposureWeighted);
    let mask = read_watermark_mask(&fixture_path("watermark_mask.bin"));
    let clean: Vec<usize> = (0..SRC_W * SRC_H)
        .filter(|&p| !mask[p] && !strip_excluded(p % SRC_W))
        .collect();
    assert!(
        clean.len() > 850_000,
        "exclusion rules left too few clean pixels: {}",
        clean.len()
    );
    let strip: Vec<usize> = (0..SRC_W * SRC_H)
        .filter(|&p| !mask[p] && strip_excluded(p % SRC_W))
        .collect();

    // Per-pixel error on the G channel (the grayscale scene makes R/G/B agree
    // to sub-code outside the watermark).
    let g_err = |p: usize| -> (f64, f64) {
        let got = f64::from(ours[p * 3 + 1]);
        let want =
            f64::from(render[((p / SRC_W) * out_w as usize + p % SRC_W + OUT_X_OFFSET) * 3 + 1]);
        (got, want)
    };
    let mut errs: Vec<f64> = Vec::with_capacity(clean.len());
    let mut over10 = 0usize;
    let mut over12 = 0usize;
    for &p in &clean {
        let (got, want) = g_err(p);
        let e = (got - want).abs();
        if e > 10.0 {
            over10 += 1;
        }
        if e > 12.0 {
            over12 += 1;
        }
        errs.push(e);
    }
    errs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = errs.len();
    let rms = (errs.iter().map(|e| e * e).sum::<f64>() / n as f64).sqrt();
    let p95 = errs[(0.95 * (n - 1) as f64) as usize];
    let max = errs[n - 1];
    let pct_over12 = 100.0 * over12 as f64 / n as f64;
    println!(
        "default-fusion oracle vs default render: n={n} rms={rms:.3} p95={p95} max={max} \
         %>10={:.3} %>12={pct_over12:.3}",
        100.0 * over10 as f64 / n as f64
    );
    // Clean-region gates, about 1.1x the measured values (printed with
    // `-- --nocapture`).
    assert!(rms <= 10.5, "rms {rms:.3} > 10.5");
    assert!(p95 <= 26.0, "p95 {p95} > 26");
    assert!(max <= 38.0, "max {max} > 38");
    assert!(
        pct_over12 <= 25.0,
        "{pct_over12:.3}% of pixels above 12 codes > 25%"
    );

    // Strip band (cols [944, 976), watermark mask applied): rms <= 20 with
    // the signed error median within +/-12 codes.
    let mut strip_signed: Vec<f64> = Vec::with_capacity(strip.len());
    let mut strip_sq = 0.0f64;
    for &p in &strip {
        let (got, want) = g_err(p);
        strip_signed.push(got - want);
        strip_sq += (got - want) * (got - want);
    }
    strip_signed.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let strip_n = strip_signed.len();
    let strip_rms = (strip_sq / strip_n as f64).sqrt();
    let strip_med = strip_signed[strip_n / 2];
    println!(
        "strip band [{},{}): n={strip_n} rms={strip_rms:.3} signed_median={strip_med:.1}",
        STRIP_S0 - STRIP_HALO,
        STRIP_S1 + STRIP_HALO
    );
    assert!(strip_n > 20_000, "strip band unexpectedly small: {strip_n}");
    assert!(strip_rms <= 20.0, "strip rms {strip_rms:.3} > 20");
    assert!(
        strip_med.abs() <= 12.0,
        "strip signed median {strip_med:.1} outside ±12"
    );
    // R/B channels carry the same agreement.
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
        assert!(rms_c <= 10.5, "channel {c} rms {rms_c:.3} > 10.5");
    }

    // Point checks: +/-17 codes, enough to tell the two algorithms apart.
    for (x, y, observed) in POINT_CHECKS {
        let p = y * SRC_W + x;
        assert!(
            !mask[p] && !strip_excluded(x),
            "point check ({x},{y}) not clean"
        );
        let got = f64::from(ours[p * 3 + 1]);
        assert!(
            (got - observed).abs() <= 17.0,
            "point check ({x},{y}): ours={got} observed={observed}"
        );
    }

    // The default output must differ clearly from the reference render of the
    // exposure-weighted algorithm (about 20 rms). That render has its own
    // watermark mask.
    let (_, _, ptgui12_render) =
        read_render_tiff(&exposure_weighted_fixture_path("ptgui12_render.tif"));
    let mask12 = read_watermark_mask(&exposure_weighted_fixture_path("watermark_mask.bin"));
    let clean12: Vec<usize> = (0..SRC_W * SRC_H)
        .filter(|&p| !mask12[p] && !strip_excluded(p % SRC_W))
        .collect();
    let rms_vs_p12 = (clean12
        .iter()
        .map(|&p| {
            let got = f64::from(ours[p * 3 + 1]);
            let want = f64::from(
                ptgui12_render[((p / SRC_W) * out_w as usize + p % SRC_W + OUT_X_OFFSET) * 3 + 1],
            );
            (got - want) * (got - want)
        })
        .sum::<f64>()
        / clean12.len() as f64)
        .sqrt();
    println!(
        "default fusion vs exposure-weighted reference: rms={rms_vs_p12:.3} (n={})",
        clean12.len()
    );
    assert!(
        rms_vs_p12 >= 15.0,
        "default-fusion output must differ from the exposure-weighted reference by ~20 rms, got {rms_vs_p12:.2}"
    );

    // The two algorithms must also differ on our side (about 19 codes mean),
    // so the setting really switches.
    let mean_abs: f64 = clean12
        .iter()
        .map(|&p| (f64::from(ours[p * 3 + 1]) - f64::from(ours_exposure_weighted[p * 3 + 1])).abs())
        .sum::<f64>()
        / clean12.len() as f64;
    println!("default fusion vs ExposureWeighted: mean |diff|={mean_abs:.3}");
    assert!(
        mean_abs >= 15.0,
        "default fusion and ExposureWeighted must disagree on the same brackets, mean |diff| {mean_abs:.2}"
    );
}
