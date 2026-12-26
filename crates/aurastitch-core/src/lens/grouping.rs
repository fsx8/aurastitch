use std::collections::BTreeMap;

use crate::exif::ExifSummary;

use super::model::{LensGroup, LensModelKind, LensParams, LensPriors};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LensGroupingMode {
    Exif,
    Dimensions,
    Single,
}

#[derive(Debug, Clone)]
pub struct LensGroupingOptions {
    pub mode: LensGroupingMode,
    pub focal_bin_mm: f64,
}

impl Default for LensGroupingOptions {
    fn default() -> Self {
        Self {
            mode: LensGroupingMode::Exif,
            focal_bin_mm: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct GroupKey {
    mode: u8,
    lens_model: String,
    focal_bin: i32,
    w: u32,
    h: u32,
}

fn bin_focal_mm(v: Option<f64>, bin: f64) -> i32 {
    let bin = bin.abs().max(1e-6);
    let Some(v) = v else {
        return i32::MIN;
    };
    let b = (v / bin).round() * bin;
    (b * 100.0).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

fn initial_focal_px_from_exif(exif: Option<&ExifSummary>, w: u32, h: u32) -> f64 {
    if let Some(fov) = exif.and_then(|e| e.fov_horiz_deg_35mm) {
        let fov = fov.clamp(1.0, 179.0).to_radians();
        let fx = (w as f64 * 0.5) / (fov * 0.5).tan();
        if fx.is_finite() && fx > 1.0 {
            return fx;
        }
    }
    (w.max(h) as f64).max(1.0) * 0.8
}

pub fn infer_lens_groups(
    image_sizes: &[(u32, u32)],
    exif: &[Option<ExifSummary>],
    opts: &LensGroupingOptions,
) -> (Vec<LensGroup>, Vec<String>) {
    let n = image_sizes.len().min(exif.len());
    let mut by_key: BTreeMap<GroupKey, Vec<usize>> = BTreeMap::new();
    for idx in 0..n {
        let (w, h) = image_sizes[idx];
        let e = exif[idx].as_ref();
        let key = match opts.mode {
            LensGroupingMode::Single => GroupKey {
                mode: 0,
                lens_model: "single".to_string(),
                focal_bin: 0,
                w: 0,
                h: 0,
            },
            LensGroupingMode::Dimensions => GroupKey {
                mode: 1,
                lens_model: "dims".to_string(),
                focal_bin: 0,
                w,
                h,
            },
            LensGroupingMode::Exif => GroupKey {
                mode: 2,
                lens_model: e
                    .and_then(|e| e.lens_model.as_ref())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_else(|| "unknown".to_string()),
                focal_bin: bin_focal_mm(e.and_then(|e| e.focal_length_mm), opts.focal_bin_mm),
                w,
                h,
            },
        };
        by_key.entry(key).or_default().push(idx);
    }

    let mut lens_groups = Vec::new();
    let mut image_to_group = vec![String::new(); n];
    for (gidx, (key, members)) in by_key.into_iter().enumerate() {
        let id = format!("lg{gidx}");
        let (w, h) = if members.is_empty() {
            (0, 0)
        } else {
            image_sizes[members[0]]
        };
        let f0 = initial_focal_px_from_exif(exif[members[0]].as_ref(), w, h);
        let params = LensParams::from_image_size_default(w, h).with_focal_px(f0);
        let priors = LensPriors {
            k1: Some(super::model::LensPrior {
                mean: 0.0,
                sigma: 0.2,
            }),
            k2: Some(super::model::LensPrior {
                mean: 0.0,
                sigma: 0.2,
            }),
            k3: Some(super::model::LensPrior {
                mean: 0.0,
                sigma: 0.2,
            }),
            cx: Some(super::model::LensPrior {
                mean: params.cx,
                sigma: 100.0,
            }),
            cy: Some(super::model::LensPrior {
                mean: params.cy,
                sigma: 100.0,
            }),
            fx: Some(super::model::LensPrior {
                mean: params.fx,
                sigma: (params.fx.abs() * 0.2).max(1.0),
            }),
            fy: Some(super::model::LensPrior {
                mean: params.fy,
                sigma: (params.fy.abs() * 0.2).max(1.0),
            }),
            ..Default::default()
        };

        for &m in &members {
            image_to_group[m] = id.clone();
        }

        let _ = key;
        lens_groups.push(LensGroup {
            id,
            kind: LensModelKind::PinholeRadtan,
            params,
            locks: super::model::LensLocks::default(),
            priors,
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        });
    }

    (lens_groups, image_to_group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_grouping_is_deterministic() {
        let sizes = vec![(100, 50), (100, 50), (80, 80)];
        let exif = vec![
            Some(ExifSummary {
                has_exif: true,
                lens_model: Some("Lens A".to_string()),
                focal_length_mm: Some(24.0),
                focal_length_35mm: Some(24.0),
                fov_diag_deg_35mm: None,
                fov_horiz_deg_35mm: None,
                white_balance_kelvin: None,
                ..Default::default()
            }),
            Some(ExifSummary {
                has_exif: true,
                lens_model: Some("Lens A".to_string()),
                focal_length_mm: Some(24.2),
                focal_length_35mm: Some(24.0),
                fov_diag_deg_35mm: None,
                fov_horiz_deg_35mm: None,
                white_balance_kelvin: None,
                ..Default::default()
            }),
            Some(ExifSummary {
                has_exif: true,
                lens_model: Some("Lens B".to_string()),
                focal_length_mm: Some(50.0),
                focal_length_35mm: Some(50.0),
                fov_diag_deg_35mm: None,
                fov_horiz_deg_35mm: None,
                white_balance_kelvin: None,
                ..Default::default()
            }),
        ];
        let opts = LensGroupingOptions {
            mode: LensGroupingMode::Exif,
            focal_bin_mm: 1.0,
        };
        let (groups, mapping) = infer_lens_groups(&sizes, &exif, &opts);
        assert_eq!(groups.len(), 2);
        assert_eq!(mapping[0], mapping[1]);
        assert_ne!(mapping[0], mapping[2]);

        let (groups2, mapping2) = infer_lens_groups(&sizes, &exif, &opts);
        assert_eq!(groups, groups2);
        assert_eq!(mapping, mapping2);
    }
}
