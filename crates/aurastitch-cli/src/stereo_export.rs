use std::path::Path;

use anyhow::Context as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StereoLayout {
    Separate,
    SideBySide,
    OverUnder,
}

impl StereoLayout {
    pub fn as_str(&self) -> &'static str {
        match self {
            StereoLayout::Separate => "separate",
            StereoLayout::SideBySide => "sbs",
            StereoLayout::OverUnder => "ou",
        }
    }
}

pub fn parse_stereo_layout_arg(arg: &str, project_default: &str) -> anyhow::Result<StereoLayout> {
    let a = arg.trim().to_ascii_lowercase();
    if a.is_empty() || a == "auto" || a == "project" {
        let project_default = project_default.trim();
        if project_default.is_empty() {
            return Ok(StereoLayout::Separate);
        }
        return parse_stereo_layout_value(project_default);
    }
    parse_stereo_layout_value(&a)
}

pub fn parse_stereo_layout_value(s: &str) -> anyhow::Result<StereoLayout> {
    let v = s.trim().to_ascii_lowercase();
    let v = v.as_str();
    let out = match v {
        "separate" | "pair" | "lr" | "left-right" | "left_right" => StereoLayout::Separate,
        "sbs" | "side-by-side" | "side_by_side" | "sidebyside" => StereoLayout::SideBySide,
        "ou" | "over-under" | "over_under" | "overunder" | "tb" | "top-bottom" | "top_bottom" => {
            StereoLayout::OverUnder
        }
        other => {
            anyhow::bail!(
                "unsupported stereo layout '{other}' (supported: separate|sbs|ou; or auto to use project.output.stereo_layout)"
            )
        }
    };
    Ok(out)
}

pub fn combine_rgba8(
    layout: StereoLayout,
    w: u32,
    h: u32,
    left: &[u8],
    right: &[u8],
) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    const C: usize = 4;
    let px = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
    anyhow::ensure!(left.len() == px * C, "left buffer size mismatch");
    anyhow::ensure!(right.len() == px * C, "right buffer size mismatch");

    match layout {
        StereoLayout::Separate => anyhow::bail!("combine_rgba8 called with Separate layout"),
        StereoLayout::SideBySide => {
            let out_w = w
                .checked_mul(2)
                .ok_or_else(|| anyhow::anyhow!("width overflow"))?;
            let out_h = h;
            let out_px = (out_w as usize)
                .checked_mul(out_h as usize)
                .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
            let mut out = vec![0u8; out_px * C];
            let row_in = (w as usize) * C;
            let row_out = (out_w as usize) * C;
            for y in 0..(h as usize) {
                let li = y * row_in;
                let ri = y * row_in;
                let di = y * row_out;
                out[di..di + row_in].copy_from_slice(&left[li..li + row_in]);
                out[di + row_in..di + row_out].copy_from_slice(&right[ri..ri + row_in]);
            }
            Ok((out_w, out_h, out))
        }
        StereoLayout::OverUnder => {
            let out_w = w;
            let out_h = h
                .checked_mul(2)
                .ok_or_else(|| anyhow::anyhow!("height overflow"))?;
            let out_px = (out_w as usize)
                .checked_mul(out_h as usize)
                .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
            let mut out = vec![0u8; out_px * C];
            let row = (w as usize) * C;
            for y in 0..(h as usize) {
                let si = y * row;
                let d0 = y * row;
                out[d0..d0 + row].copy_from_slice(&left[si..si + row]);
            }
            for y in 0..(h as usize) {
                let si = y * row;
                let d1 = (y + h as usize) * row;
                out[d1..d1 + row].copy_from_slice(&right[si..si + row]);
            }
            Ok((out_w, out_h, out))
        }
    }
}

pub fn combine_rgb16(
    layout: StereoLayout,
    w: u32,
    h: u32,
    left: &[u16],
    right: &[u16],
) -> anyhow::Result<(u32, u32, Vec<u16>)> {
    const C: usize = 3;
    let px = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
    anyhow::ensure!(left.len() == px * C, "left buffer size mismatch");
    anyhow::ensure!(right.len() == px * C, "right buffer size mismatch");

    match layout {
        StereoLayout::Separate => anyhow::bail!("combine_rgb16 called with Separate layout"),
        StereoLayout::SideBySide => {
            let out_w = w
                .checked_mul(2)
                .ok_or_else(|| anyhow::anyhow!("width overflow"))?;
            let out_h = h;
            let out_px = (out_w as usize)
                .checked_mul(out_h as usize)
                .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
            let mut out = vec![0u16; out_px * C];
            let row_in = (w as usize) * C;
            let row_out = (out_w as usize) * C;
            for y in 0..(h as usize) {
                let li = y * row_in;
                let ri = y * row_in;
                let di = y * row_out;
                out[di..di + row_in].copy_from_slice(&left[li..li + row_in]);
                out[di + row_in..di + row_out].copy_from_slice(&right[ri..ri + row_in]);
            }
            Ok((out_w, out_h, out))
        }
        StereoLayout::OverUnder => {
            let out_w = w;
            let out_h = h
                .checked_mul(2)
                .ok_or_else(|| anyhow::anyhow!("height overflow"))?;
            let out_px = (out_w as usize)
                .checked_mul(out_h as usize)
                .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
            let mut out = vec![0u16; out_px * C];
            let row = (w as usize) * C;
            for y in 0..(h as usize) {
                let si = y * row;
                let d0 = y * row;
                out[d0..d0 + row].copy_from_slice(&left[si..si + row]);
            }
            for y in 0..(h as usize) {
                let si = y * row;
                let d1 = (y + h as usize) * row;
                out[d1..d1 + row].copy_from_slice(&right[si..si + row]);
            }
            Ok((out_w, out_h, out))
        }
    }
}

pub fn combine_rgb_f32(
    layout: StereoLayout,
    w: u32,
    h: u32,
    left: &[f32],
    right: &[f32],
) -> anyhow::Result<(u32, u32, Vec<f32>)> {
    const C: usize = 3;
    let px = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
    anyhow::ensure!(left.len() == px * C, "left buffer size mismatch");
    anyhow::ensure!(right.len() == px * C, "right buffer size mismatch");

    match layout {
        StereoLayout::Separate => anyhow::bail!("combine_rgb_f32 called with Separate layout"),
        StereoLayout::SideBySide => {
            let out_w = w
                .checked_mul(2)
                .ok_or_else(|| anyhow::anyhow!("width overflow"))?;
            let out_h = h;
            let out_px = (out_w as usize)
                .checked_mul(out_h as usize)
                .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
            let mut out = vec![0f32; out_px * C];
            let row_in = (w as usize) * C;
            let row_out = (out_w as usize) * C;
            for y in 0..(h as usize) {
                let li = y * row_in;
                let ri = y * row_in;
                let di = y * row_out;
                out[di..di + row_in].copy_from_slice(&left[li..li + row_in]);
                out[di + row_in..di + row_out].copy_from_slice(&right[ri..ri + row_in]);
            }
            Ok((out_w, out_h, out))
        }
        StereoLayout::OverUnder => {
            let out_w = w;
            let out_h = h
                .checked_mul(2)
                .ok_or_else(|| anyhow::anyhow!("height overflow"))?;
            let out_px = (out_w as usize)
                .checked_mul(out_h as usize)
                .ok_or_else(|| anyhow::anyhow!("pixel count overflow"))?;
            let mut out = vec![0f32; out_px * C];
            let row = (w as usize) * C;
            for y in 0..(h as usize) {
                let si = y * row;
                let d0 = y * row;
                out[d0..d0 + row].copy_from_slice(&left[si..si + row]);
            }
            for y in 0..(h as usize) {
                let si = y * row;
                let d1 = (y + h as usize) * row;
                out[d1..d1 + row].copy_from_slice(&right[si..si + row]);
            }
            Ok((out_w, out_h, out))
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct StereoExportManifestV1 {
    pub version: u32,
    pub project: String,
    pub format: String,
    pub bundle: String,
    pub layout: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combined: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub stereo: Option<aurastitch_project::StereoSettingsV1>,
}

fn rel_or_abs(base_dir: &Path, p: &Path) -> String {
    if let Ok(rel) = p.strip_prefix(base_dir) {
        return rel.display().to_string();
    }
    p.display().to_string()
}

fn manifest_project_ref(out_dir: &Path, project_path: &Path) -> String {
    if let Ok(rel) = project_path.strip_prefix(out_dir) {
        return rel.display().to_string();
    }
    if let Some(name) = project_path.file_name() {
        return name.to_string_lossy().to_string();
    }
    project_path.display().to_string()
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub fn write_stereo_export_manifest(
    out_dir: &Path,
    manifest_path: &Path,
    project_path: &Path,
    fmt: &str,
    bundle: &str,
    layout: StereoLayout,
    left: Option<&Path>,
    right: Option<&Path>,
    combined: Option<&Path>,
    stereo: Option<&aurastitch_project::StereoSettingsV1>,
) -> anyhow::Result<()> {
    let m = StereoExportManifestV1 {
        version: 1,
        project: manifest_project_ref(out_dir, project_path),
        format: fmt.to_string(),
        bundle: bundle.to_string(),
        layout: layout.as_str().to_string(),
        left: left.map(|p| rel_or_abs(out_dir, p)),
        right: right.map(|p| rel_or_abs(out_dir, p)),
        combined: combined.map(|p| rel_or_abs(out_dir, p)),
        stereo: stereo.cloned(),
    };
    let bytes = serde_json::to_vec_pretty(&m).context("serialize stereo export manifest")?;
    std::fs::write(manifest_path, bytes)
        .with_context(|| format!("write {}", manifest_path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stereo_layout_accepts_synonyms() {
        assert_eq!(
            parse_stereo_layout_value("separate").unwrap(),
            StereoLayout::Separate
        );
        assert_eq!(
            parse_stereo_layout_value("sbs").unwrap(),
            StereoLayout::SideBySide
        );
        assert_eq!(
            parse_stereo_layout_value("side-by-side").unwrap(),
            StereoLayout::SideBySide
        );
        assert_eq!(
            parse_stereo_layout_value("ou").unwrap(),
            StereoLayout::OverUnder
        );
        assert_eq!(
            parse_stereo_layout_value("over_under").unwrap(),
            StereoLayout::OverUnder
        );
    }

    #[test]
    fn parse_stereo_layout_auto_rejects_invalid_project_default() {
        let err = parse_stereo_layout_arg("auto", "bad-layout").unwrap_err();
        assert!(err.to_string().contains("unsupported stereo layout"));
    }

    #[test]
    fn manifest_project_ref_prefers_basename_for_external_project_paths() {
        let out_dir = Path::new("/tmp/export/out");
        let project = Path::new("/elsewhere/projects/demo/project.json");
        assert_eq!(manifest_project_ref(out_dir, project), "project.json");
    }

    #[test]
    fn combine_rgba8_sbs_places_left_then_right() {
        let w = 2;
        let h = 1;
        let left = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        let right = vec![9u8, 10, 11, 12, 13, 14, 15, 16];
        let (ow, oh, out) = combine_rgba8(StereoLayout::SideBySide, w, h, &left, &right).unwrap();
        assert_eq!((ow, oh), (4, 1));
        assert_eq!(out, [left, right].concat());
    }

    #[test]
    fn combine_rgba8_ou_places_left_then_right_rows() {
        let w = 1;
        let h = 2;
        // left: 2 pixels
        let left = vec![1u8, 0, 0, 255, 2, 0, 0, 255];
        let right = vec![3u8, 0, 0, 255, 4, 0, 0, 255];
        let (ow, oh, out) = combine_rgba8(StereoLayout::OverUnder, w, h, &left, &right).unwrap();
        assert_eq!((ow, oh), (1, 4));
        assert_eq!(out, [left, right].concat());
    }

    #[test]
    fn combine_rgb16_sbs_and_ou_match_expected_order() {
        let w = 1;
        let h = 1;
        let left = vec![1u16, 2, 3];
        let right = vec![4u16, 5, 6];
        let (ow, oh, sbs) = combine_rgb16(StereoLayout::SideBySide, w, h, &left, &right).unwrap();
        assert_eq!((ow, oh), (2, 1));
        assert_eq!(sbs, [left.clone(), right.clone()].concat());
        let (ow2, oh2, ou) = combine_rgb16(StereoLayout::OverUnder, w, h, &left, &right).unwrap();
        assert_eq!((ow2, oh2), (1, 2));
        assert_eq!(ou, [left, right].concat());
    }

    #[test]
    fn combine_rgb_f32_sbs_and_ou_match_expected_order() {
        let w = 1;
        let h = 1;
        let left = vec![1.0f32, 2.0, 3.0];
        let right = vec![4.0f32, 5.0, 6.0];
        let (ow, oh, sbs) = combine_rgb_f32(StereoLayout::SideBySide, w, h, &left, &right).unwrap();
        assert_eq!((ow, oh), (2, 1));
        assert_eq!(sbs, [left.clone(), right.clone()].concat());
        let (ow2, oh2, ou) = combine_rgb_f32(StereoLayout::OverUnder, w, h, &left, &right).unwrap();
        assert_eq!((ow2, oh2), (1, 2));
        assert_eq!(ou, [left, right].concat());
    }
}
