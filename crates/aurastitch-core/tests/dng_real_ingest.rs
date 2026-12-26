//! Real-camera DNG ingest verification (ADR-0012/DNG).
//!
//! Committed fixtures cannot include private camera photos, so this suite
//! runs only when `AURASTITCH_DNG_TEST_DIR` points at a directory of real
//! DNG files (the slovenia 9-frame phone-RAW set during development):
//!
//! ```text
//! AURASTITCH_DNG_TEST_DIR=/path/to/dngs cargo test -p aurastitch-core --test dng_real_ingest
//! ```

use std::path::PathBuf;

fn dng_dir() -> Option<PathBuf> {
    std::env::var_os("AURASTITCH_DNG_TEST_DIR").map(PathBuf::from)
}

#[test]
fn real_dngs_decode_dimensions_and_display_pixels() {
    let Some(dir) = dng_dir() else {
        eprintln!("AURASTITCH_DNG_TEST_DIR not set; skipping real-DNG suite");
        return;
    };
    let mut dngs: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read AURASTITCH_DNG_TEST_DIR")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dng"))
        })
        .collect();
    dngs.sort();
    assert!(
        dngs.len() >= 2,
        "expected at least 2 DNGs in {}",
        dir.display()
    );

    for path in &dngs {
        // Dimensions must read without a full decode.
        let (w, h) = aurastitch_core::input::load_image_dimensions(path)
            .unwrap_or_else(|e| panic!("dimensions {}: {e}", path.display()));
        assert!(
            w >= 1000 && h >= 1000,
            "{}: {w}x{h} looks wrong",
            path.display()
        );

        // Full decode: scene-linear f32, sane exposure, chromatic content.
        let img = aurastitch_core::input::load_any_image(path, None, None)
            .unwrap_or_else(|e| panic!("decode {}: {e}", path.display()));
        let rgb32f = match &img {
            image::DynamicImage::ImageRgb32F(b) => b,
            other => panic!(
                "{}: expected ImageRgb32F, got {:?}",
                path.display(),
                other.color()
            ),
        };
        assert_eq!((rgb32f.width(), rgb32f.height()), (w, h));
        let mut sum = [0.0f64; 3];
        let mut n = 0u64;
        for p in rgb32f.pixels() {
            sum[0] += p[0] as f64;
            sum[1] += p[1] as f64;
            sum[2] += p[2] as f64;
            n += 1;
        }
        let mean = [sum[0] / n as f64, sum[1] / n as f64, sum[2] / n as f64];
        for &m in &mean {
            assert!(
                m > 1e-4 && m < 2.0,
                "{}: channel mean {m} outside sane scene-linear range",
                path.display()
            );
        }
        // The camera→sRGB conversion must not leave a wild channel cast
        // (a broken/missing matrix shows up as R and B means diverging by
        // orders of magnitude on natural scenes).
        let mx = mean[0].max(mean[1]).max(mean[2]);
        let mn = mean[0].min(mean[1]).min(mean[2]);
        assert!(
            mx / mn < 6.0,
            "{}: channel means {mean:?} diverge too far — camera→sRGB conversion suspect",
            path.display()
        );

        // Display-ready decode (thumbnail path): sRGB-encoded 8-bit.
        let disp = aurastitch_core::input::load_display_image(path).unwrap();
        assert_eq!(
            disp.color(),
            image::ColorType::Rgb8,
            "{}: display decode should be 8-bit sRGB",
            path.display()
        );
    }
}
