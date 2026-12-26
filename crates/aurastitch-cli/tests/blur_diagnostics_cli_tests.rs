use std::process::Command;

use tempfile::tempdir;

fn write_png(path: &std::path::Path, w: u32, h: u32, kind: &str) {
    let img = match kind {
        "flat" => {
            let mut rgba = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let v = 128u8;
                    rgba.put_pixel(x, y, image::Rgba([v, v, v, 255]));
                }
            }
            rgba
        }
        _ => {
            // Deterministic, high-texture pattern.
            let mut rgba = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let a = (x as u64).wrapping_mul(73856093) ^ (y as u64).wrapping_mul(19349663);
                    let v = (a & 0xFF) as u8;
                    let checker = (((x / 16) + (y / 16)) % 2) as u8;
                    let r = v.wrapping_add(40).wrapping_mul(1 + checker);
                    let g = v.rotate_left(3).wrapping_add((x % 97) as u8);
                    let b = v.rotate_left(5).wrapping_add((y % 61) as u8);
                    rgba.put_pixel(x, y, image::Rgba([r, g, b, 255]));
                }
            }
            rgba
        }
    };
    image::DynamicImage::ImageRgba8(img).save(path).unwrap();
}

#[test]
fn align_report_includes_low_quality_diagnostics_and_rejects_bad_pairs() {
    let tmp = tempdir().unwrap();

    let img0 = tmp.path().join("img0.png");
    let img1 = tmp.path().join("img1.png");
    let img2 = tmp.path().join("img2_flat.png");
    write_png(&img0, 256, 256, "texture");
    write_png(&img1, 256, 256, "texture");
    write_png(&img2, 256, 256, "flat");

    let out_project = tmp.path().join("project.json");
    let report = tmp.path().join("report.json");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .current_dir(tmp.path())
        .arg("align")
        .arg("--input")
        .arg(&img0)
        .arg("--input")
        .arg(&img1)
        .arg("--input")
        .arg(&img2)
        .arg("--output")
        .arg(&out_project)
        .arg("--preset")
        .arg("fast")
        .arg("--report")
        .arg(&report)
        .status()
        .unwrap();
    // The CLI exits non-zero on failed alignment, but we still want the report
    // for diagnostics/regression checks.
    let _ = status;

    let bytes = std::fs::read(&report).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();

    let diagnostics = v
        .get("diagnostics")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let mut saw_quality_warning = false;
    for d in &diagnostics {
        let msg = d.get("message").and_then(|m| m.as_str()).unwrap_or("");
        if msg.contains("quality warning") {
            saw_quality_warning = true;
            break;
        }
    }
    assert!(
        saw_quality_warning,
        "expected a quality warning diagnostic: {diagnostics:?}"
    );

    // Pair (1,2) should be rejected due to the low-quality image.
    let pair_stats = v
        .get("pair_stats")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let mut saw_guard_rejection = false;
    for p in &pair_stats {
        let i = p.get("image_i").and_then(|x| x.as_u64()).unwrap_or(999);
        let j = p.get("image_j").and_then(|x| x.as_u64()).unwrap_or(999);
        if (i, j) != (1, 2) && (i, j) != (2, 1) {
            continue;
        }
        let accepted = p.get("accepted").and_then(|x| x.as_bool()).unwrap_or(true);
        let reason = p
            .get("rejection_reason")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if !accepted && reason.contains("blur/low-texture guard") {
            saw_guard_rejection = true;
        }
    }
    assert!(
        saw_guard_rejection,
        "expected pair rejection reason to mention blur/low-texture guard: {pair_stats:?}"
    );
}
