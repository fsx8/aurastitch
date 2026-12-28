//! Three-channel DNG camera profiles (DNG 1.6 §6 "Mapping Camera Color Space
//! to CIE XYZ Space": AB·CC·CM, the as-shot white found by iterating the
//! inverse-CCT interpolation, ForwardMatrix or Bradford-adapted ColorMatrix).
//! Unsupported or malformed profiles fall back to the decoder's single
//! colour matrix (`SensorImage::cam_to_xyz`) in the caller.
use nalgebra::{Matrix3, Vector3};
use std::{
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

/// Detect the tag that marks a DNG (`DNGVersion`), without reading
/// the RAW pixel payload into memory. `None` means the container could not be
/// inspected; the caller can then conservatively fall back to its extension.
pub(super) fn has_dng_version(path: &Path) -> Option<bool> {
    let mut file = crate::input_guard::open_regular_file(path).ok()?;
    tiff_has_dng_version(&mut file).ok()
}

fn tiff_has_dng_version<R: Read + Seek>(reader: &mut R) -> io::Result<bool> {
    let mut header = [0u8; 8];
    reader.read_exact(&mut header)?;
    let little = match &header[..4] {
        b"II\x2a\x00" => true,
        b"MM\x00\x2a" => false,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "not a TIFF")),
    };
    let u16_at = |b: &[u8]| {
        if little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    };
    let u32_at = |b: &[u8]| {
        if little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        }
    };
    let mut pending = vec![u32_at(&header[4..8])];
    let mut seen = std::collections::HashSet::new();
    while let Some(offset) = pending.pop() {
        if offset == 0 || !seen.insert(offset) {
            continue;
        }
        if seen.len() > 100 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many TIFF directories",
            ));
        }
        reader.seek(SeekFrom::Start(offset.into()))?;
        let mut count = [0u8; 2];
        reader.read_exact(&mut count)?;
        let count = u16_at(&count) as usize;
        if count > 4000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many TIFF entries",
            ));
        }
        let mut entries = vec![0u8; count * 12 + 4];
        reader.read_exact(&mut entries)?;
        for entry in entries[..count * 12].as_chunks::<12>().0 {
            let tag = u16_at(entry);
            if tag == 50706 {
                return Ok(true);
            }
            // Standard TIFF SubIFDs, ExifIFD and common makernote pointers.
            if matches!(tag, 0x014a | 0x8290 | 0x8769 | 0xf000 | 0xfe00) && u16_at(&entry[2..]) == 4
            {
                let n = u32_at(&entry[4..]) as usize;
                if n > 100 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "too many TIFF subdirectories",
                    ));
                }
                if n == 1 {
                    pending.push(u32_at(&entry[8..]));
                } else if n > 1 {
                    let return_to = reader.stream_position()?;
                    reader.seek(SeekFrom::Start(u32_at(&entry[8..]).into()))?;
                    let mut offsets = vec![0u8; n * 4];
                    reader.read_exact(&mut offsets)?;
                    pending.extend(offsets.as_chunks::<4>().0.iter().map(|o| u32_at(o)));
                    reader.seek(SeekFrom::Start(return_to))?;
                }
            }
        }
        pending.push(u32_at(&entries[count * 12..]));
    }
    Ok(false)
}

/// Non-DNG camera tables (`raw::legacy`) store ColorMatrix entries scaled by
/// 10,000; DNG's ColorMatrix is read as rational values and has unit scale.
pub(super) fn matrix_is_dng(path: &Path) -> bool {
    has_dng_version(path).unwrap_or_else(|| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
    })
}

struct Profile {
    cm: [Matrix3<f64>; 2],
    cc: [Matrix3<f64>; 2],
    fm: Option<[Matrix3<f64>; 2]>,
    analog: Matrix3<f64>,
    temperatures: Option<[f64; 2]>,
}

fn values(value: &exif::Value) -> Option<Vec<f64>> {
    let result: Vec<f64> = match value {
        exif::Value::Rational(v) => v.iter().map(|x| x.num as f64 / x.denom as f64).collect(),
        exif::Value::SRational(v) => v.iter().map(|x| x.num as f64 / x.denom as f64).collect(),
        _ => return None,
    };
    result.iter().all(|v| v.is_finite()).then_some(result)
}

/// Nominal correlated colour temperature of an EXIF `LightSource` code, as
/// used by `CalibrationIlluminant1/2`. Daylight-like codes take their
/// standard illuminant; fluorescent classes take the midpoint of their JIS
/// Z 9112 range (generic fluorescent as cool white), like the DNG SDK.
/// `None` for unknown/other codes: the profile then falls back.
fn temperature(code: u32) -> Option<f64> {
    match code {
        17 => Some(2850.0),
        18 => Some(4870.0),
        19 => Some(6770.0),
        20 => Some(5500.0),
        21 => Some(6500.0),
        22 => Some(7500.0),
        23 => Some(5000.0),
        24 => Some(3200.0),
        // Tungsten.
        3 => Some(2850.0),
        // Daylight, flash, fine weather.
        1 | 4 | 9 => Some(5500.0),
        // Cloudy, shade.
        10 => Some(6500.0),
        11 => Some(7500.0),
        // Daylight (D), day white (N), cool white (W, also generic
        // fluorescent), white (WW), warm white (L) fluorescent.
        12 => Some((5700.0 + 7100.0) * 0.5),
        13 => Some((4600.0 + 5500.0) * 0.5),
        2 | 14 => Some((3800.0 + 4500.0) * 0.5),
        15 => Some((3250.0 + 3800.0) * 0.5),
        16 => Some((2600.0 + 3250.0) * 0.5),
        _ => None,
    }
}

// Robertson's CIE 1960 UCS isotemperature lines, in reciprocal megakelvin.
// Linear interpolation between adjacent lines avoids the large warm-white
// errors of cubic CCT approximations and works for tinted whites as well.
fn correlated_temperature(x: f64, y: f64) -> Option<f64> {
    const LINES: [[f64; 4]; 31] = [
        [0., 0.18006, 0.26352, -0.24341],
        [10., 0.18066, 0.26589, -0.25479],
        [20., 0.18133, 0.26846, -0.26876],
        [30., 0.18208, 0.27119, -0.28539],
        [40., 0.18293, 0.27407, -0.30470],
        [50., 0.18388, 0.27709, -0.32675],
        [60., 0.18494, 0.28021, -0.35156],
        [70., 0.18611, 0.28342, -0.37915],
        [80., 0.18740, 0.28668, -0.40955],
        [90., 0.18880, 0.28997, -0.44278],
        [100., 0.19032, 0.29326, -0.47888],
        [125., 0.19462, 0.30141, -0.58204],
        [150., 0.19962, 0.30921, -0.70471],
        [175., 0.20525, 0.31647, -0.84901],
        [200., 0.21142, 0.32312, -1.0182],
        [225., 0.21807, 0.32909, -1.2168],
        [250., 0.22511, 0.33439, -1.4512],
        [275., 0.23247, 0.33904, -1.7298],
        [300., 0.24010, 0.34308, -2.0637],
        [325., 0.24702, 0.34655, -2.4681],
        [350., 0.25591, 0.34951, -2.9641],
        [375., 0.26400, 0.35200, -3.5814],
        [400., 0.27218, 0.35407, -4.3633],
        [425., 0.28039, 0.35577, -5.3762],
        [450., 0.28863, 0.35714, -6.7262],
        [475., 0.29685, 0.35823, -8.5955],
        [500., 0.30505, 0.35907, -11.324],
        [525., 0.31320, 0.35968, -15.628],
        [550., 0.32129, 0.36011, -23.325],
        [575., 0.32931, 0.36038, -40.770],
        [600., 0.33724, 0.36051, -116.45],
    ];
    let denominator = 1.5 - x + 6.0 * y;
    if !denominator.is_finite() || denominator <= 0.0 {
        return None;
    }
    let (u, v) = (2.0 * x / denominator, 3.0 * y / denominator);
    let mut previous = 0.0;
    for i in 1..LINES.len() {
        let [r, lu, lv, slope] = LINES[i];
        let length = (1.0 + slope * slope).sqrt();
        let distance = (-(u - lu) * slope + (v - lv)) / length;
        if distance <= 0.0 || i == LINES.len() - 1 {
            let d = (-distance).max(0.0);
            let fraction = if i == 1 || previous + d <= 0.0 {
                0.0
            } else {
                d / (previous + d)
            };
            let reciprocal = LINES[i - 1][0] * fraction + r * (1.0 - fraction);
            return (reciprocal > 0.0).then_some(1e6 / reciprocal);
        }
        previous = distance;
    }
    None
}

impl Profile {
    fn read(path: &Path) -> Option<Self> {
        let exif = exif::Reader::new()
            .read_from_container(&mut BufReader::new(
                crate::input_guard::open_regular_file(path).ok()?,
            ))
            .ok()?;
        let field = |id| {
            exif.fields()
                .find(|f| f.ifd_num == exif::In::PRIMARY && f.tag.1 == id)
        };
        let matrix = |id| {
            let v = values(&field(id)?.value)?;
            (v.len() == 9).then(|| Matrix3::from_row_slice(&v))
        };
        let signature = |id| -> Option<Vec<u8>> {
            match field(id).map(|f| &f.value) {
                None => Some(Vec::new()),
                Some(exif::Value::Ascii(v)) => v.first().cloned(),
                Some(exif::Value::Byte(v)) => {
                    Some(v.iter().copied().take_while(|x| *x != 0).collect())
                }
                Some(_) => None,
            }
        };
        // Three-illuminant profiles require a different interpolation rule.
        if field(52529).is_some() {
            return None;
        }
        let cm1 = matrix(50721)?;
        let cm2 = if field(50722).is_some() {
            Some(matrix(50722)?)
        } else {
            None
        };
        let temps = if cm2.is_some() {
            Some([
                temperature(field(50778)?.value.get_uint(0)?)?,
                temperature(field(50779)?.value.get_uint(0)?)?,
            ])
        } else {
            None
        };
        let signatures_match = signature(50931)? == signature(50932)?;
        let cc1 = if signatures_match {
            if field(50723).is_some() {
                matrix(50723)?
            } else {
                Matrix3::identity()
            }
        } else {
            Matrix3::identity()
        };
        let cc2 = if signatures_match {
            if field(50724).is_some() {
                matrix(50724)?
            } else {
                Matrix3::identity()
            }
        } else {
            Matrix3::identity()
        };
        let valid_forward = |m: &Matrix3<f64>| {
            let white = m * Vector3::repeat(1.0);
            m.determinant().abs() > 1e-9
                && (white.x - 0.96422).abs() < 0.02
                && (white.y - 1.0).abs() < 0.02
                && (white.z - 0.82521).abs() < 0.02
        };
        let fm = match (matrix(50964), matrix(50965), cm2.is_some()) {
            (Some(a), Some(b), true) if valid_forward(&a) && valid_forward(&b) => Some([a, b]),
            (Some(a), _, false) if valid_forward(&a) => Some([a, a]),
            _ => None,
        };
        let analog = match field(50727) {
            Some(f) => {
                let v = values(&f.value)?;
                if v.len() != 3 || v.iter().any(|x| *x <= 0.0) {
                    return None;
                }
                Matrix3::from_diagonal(&Vector3::from_row_slice(&v))
            }
            None => Matrix3::identity(),
        };
        Some(Self {
            cm: [cm1, cm2.unwrap_or(cm1)],
            cc: [cc1, cc2],
            fm,
            analog,
            temperatures: temps,
        })
    }

    fn transform(&self, wb: [f32; 4]) -> Option<[[f32; 4]; 3]> {
        if wb[..3].iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return None;
        }
        let neutral = Vector3::new(1.0 / wb[0] as f64, 1.0 / wb[1] as f64, 1.0 / wb[2] as f64);
        let mix = |m: &[Matrix3<f64>; 2], t: f64| m[0] * (1.0 - t) + m[1] * t;
        let mut weight = 0.5;
        for _ in 0..30 {
            let xyz_to_cam = self.analog * mix(&self.cc, weight) * mix(&self.cm, weight);
            let white = xyz_to_cam.try_inverse()? * neutral;
            let sum = white.sum();
            if !sum.is_finite() || sum <= 0.0 || white.y <= 0.0 {
                return None;
            }
            let x = white.x / sum;
            let y = white.y / sum;
            let cct = correlated_temperature(x, y)?;
            let next = if let Some([a, b]) = self.temperatures {
                if (1.0 / b - 1.0 / a).abs() < 1e-12 {
                    return None;
                }
                ((1.0 / cct - 1.0 / a) / (1.0 / b - 1.0 / a)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if (next - weight).abs() < 1e-7 {
                weight = next;
                break;
            }
            weight = next;
        }
        let abcc = self.analog * mix(&self.cc, weight);
        let camera_to_d50 = if let Some(fm) = &self.fm {
            let inverse = abcc.try_inverse()?;
            let ref_neutral = inverse * neutral;
            if ref_neutral.iter().any(|v| !v.is_finite() || *v <= 1e-9) {
                return None;
            }
            mix(fm, weight) * Matrix3::from_diagonal(&ref_neutral.map(|v| 1.0 / v)) * inverse
        } else {
            let inverse = (abcc * mix(&self.cm, weight)).try_inverse()?;
            let white = inverse * neutral;
            if white.y <= 0.0 {
                return None;
            }
            let src = [white.x, white.y, white.z];
            let dst = [0.96422, 1.0, 0.82521];
            let a = crate::color::spaces::bradford_adaptation_matrix(src, dst);
            Matrix3::from_row_slice(&a.concat()) * inverse
        };
        let d50_to_d65 = crate::color::spaces::bradford_adaptation_matrix(
            [0.96422, 1.0, 0.82521],
            [0.95047, 1.0, 1.08883],
        );
        let m = Matrix3::from_row_slice(&d50_to_d65.concat())
            * camera_to_d50
            * Matrix3::from_diagonal(&neutral);
        if !m.iter().all(|v| v.is_finite()) {
            return None;
        }
        let mut out = [[0.0; 4]; 3];
        for r in 0..3 {
            for c in 0..3 {
                out[r][c] = m[(r, c)] as f32;
            }
        }
        Some(out)
    }
}

pub(super) fn camera_to_xyz(path: &Path, wb: [f32; 4], is_dng: bool) -> Option<[[f32; 4]; 3]> {
    if !is_dng {
        return None;
    }
    Profile::read(path)?.transform(wb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dng_container_tag_controls_matrix_units_even_with_wrong_extension() {
        // Primary TIFF IFD contains DNGVersion, no image payload is necessary.
        let tagged = [
            0x49, 0x49, 42, 0, 8, 0, 0, 0, // TIFF header
            1, 0, // one entry
            0x12, 0xc6, 1, 0, 4, 0, 0, 0, 1, 4, 0, 0, // DNGVersion
            0, 0, 0, 0, // no next IFD
        ];
        let mut untagged = tagged;
        untagged[10] = 0; // unrelated tag
        let dir = tempfile::tempdir().unwrap();
        let mislabeled_dng = dir.path().join("dng.cr2");
        let mislabeled_raw = dir.path().join("raw.dng");
        std::fs::write(&mislabeled_dng, tagged).unwrap();
        std::fs::write(&mislabeled_raw, untagged).unwrap();
        assert!(matrix_is_dng(&mislabeled_dng));
        assert!(!matrix_is_dng(&mislabeled_raw));
        assert!(matrix_is_dng(&dir.path().join("missing.DNG")));
        assert!(!matrix_is_dng(&dir.path().join("missing.CR2")));
    }

    #[test]
    fn dng_tag_in_subifd_is_detected() {
        let tiff = [
            0x49, 0x49, 42, 0, 8, 0, 0, 0, 1, 0, 0x4a, 1, 4, 0, 1, 0, 0, 0, 26, 0, 0, 0, 0, 0, 0,
            0, 1, 0, 0x12, 0xc6, 1, 0, 4, 0, 0, 0, 1, 4, 0, 0, 0, 0, 0, 0,
        ];
        assert!(tiff_has_dng_version(&mut std::io::Cursor::new(tiff)).unwrap());
    }

    fn profile() -> Profile {
        // Both matrices describe an identity camera in D50 XYZ. The forward
        // matrix maps the unit camera white to D50, as required by DNG.
        let white = Matrix3::from_diagonal(&Vector3::new(0.96422, 1.0, 0.82521));
        Profile {
            cm: [white.try_inverse().unwrap(); 2],
            cc: [Matrix3::identity(); 2],
            fm: Some([white; 2]),
            analog: Matrix3::identity(),
            temperatures: None,
        }
    }

    #[test]
    fn forward_matrix_uses_sensor_neutral_once_and_retains_colours() {
        let p = profile();
        let m = p.transform([2.0, 1.0, 4.0, 1.0]).unwrap();
        let d65 = [0.95047, 1.0, 1.08883];
        for r in 0..3 {
            let sum: f64 = m[r][..3].iter().map(|v| *v as f64).sum();
            assert!((sum - d65[r]).abs() < 1e-5, "{m:?}");
        }
        assert!(m[0][0] > 0.8 && m[1][1] > 0.9 && m[2][2] > 1.0);
        assert!(p.transform([0.0, 1.0, 1.0, 1.0]).is_none());
    }

    #[test]
    fn forward_matrix_calibration_non_neutral_numeric_oracle() {
        // Expected XYZ(D65) independently calculated from the DNG equations
        // using NumPy, including a non-diagonal camera calibration.
        let mut p = profile();
        p.cm = [Matrix3::identity(); 2];
        p.cc = [Matrix3::from_row_slice(&[1.0, 0.1, 0.0, 0.0, 1.0, 0.05, 0.02, 0.0, 1.0]); 2];
        p.fm = Some(
            [Matrix3::from_row_slice(&[0.7, 0.2, 0.06422, 0.15, 0.8, 0.05, 0.02, 0.1, 0.70521]); 2],
        );
        let m = p.transform([2.0, 1.0, 4.0, 1.0]).unwrap();
        let expected = [0.31846055, 0.73047145, 1.35385972];
        for r in 0..3 {
            let xyz = m[r][0] as f64 * 0.2 + m[r][1] as f64 * 0.8 + m[r][2] as f64 * 1.3;
            assert!((xyz - expected[r]).abs() < 2e-6, "channel {r}: {xyz}");
        }
    }

    #[test]
    fn every_exif_daylight_and_fluorescent_illuminant_has_a_temperature() {
        for code in (1..=4).chain(9..=24) {
            assert!(temperature(code).is_some(), "code {code}");
        }
        assert_eq!(temperature(3), temperature(17));
        assert_eq!(temperature(14), Some(4150.0));
        assert_eq!(temperature(0), None);
        assert_eq!(temperature(255), None);
    }

    #[test]
    fn standard_warm_and_daylight_whites_have_expected_temperatures() {
        // Published CIE standard illuminant chromaticities and nominal CCTs.
        let warm = correlated_temperature(0.44757, 0.40745).unwrap();
        let daylight = correlated_temperature(0.31271, 0.32902).unwrap();
        assert!((warm - 2856.0).abs() < 10.0, "{warm}");
        assert!((daylight - 6504.0).abs() < 20.0, "{daylight}");
    }

    #[test]
    fn warm_illuminant_a_forward_profile_matches_independent_xyz_oracle() {
        // CIE illuminant A xy and nominal 2856 K are independent reference
        // values. Expected XYZ comes from a NumPy evaluation of the DNG
        // ForwardMatrix equations and Bradford D50-to-D65 adaptation.
        let x = 0.44757_f64;
        let y = 0.40745_f64;
        let xyz = [x / y, 1.0, (1.0 - x - y) / y];
        let mut p = profile();
        p.cm = [Matrix3::identity(); 2];
        p.temperatures = Some([2850.0, 6500.0]);
        p.fm = Some([
            Matrix3::from_diagonal(&Vector3::new(0.96422, 1.0, 0.82521)),
            Matrix3::from_row_slice(&[0.8, 0.1, 0.06422, 0.1, 0.8, 0.1, 0.02, 0.1, 0.70521]),
        ]);
        let m = p
            .transform([(1.0 / xyz[0]) as f32, 1.0, (1.0 / xyz[2]) as f32, 1.0])
            .unwrap();
        let expected = [0.32543299, 0.61868257, 1.30782714];
        for r in 0..3 {
            let result = m[r][0] as f64 * 0.3 + m[r][1] as f64 * 0.6 + m[r][2] as f64 * 1.2;
            assert!((result - expected[r]).abs() < 0.0002, "{r}: {result}");
        }
    }

    #[test]
    fn dual_illuminant_interpolates_forward_matrix_in_reciprocal_temperature() {
        let mut p = profile();
        let first = p.fm.unwrap()[0];
        let second =
            Matrix3::from_row_slice(&[0.8, 0.1, 0.06422, 0.1, 0.8, 0.1, 0.02, 0.1, 0.70521]);
        p.temperatures = Some([2850.0, 6500.0]);
        p.fm = Some([first, second]);
        let mixed = p.transform([1.0; 4]).unwrap();
        p.fm = Some([first; 2]);
        let a = p.transform([1.0; 4]).unwrap();
        p.fm = Some([second; 2]);
        let b = p.transform([1.0; 4]).unwrap();
        // D50 has approximately 5000 K CCT; interpolate in reciprocal
        // temperature and check within the published illuminant tolerance.
        let w = 0.766_f32;
        for r in 0..3 {
            for c in 0..3 {
                assert!((mixed[r][c] - (a[r][c] * (1.0 - w) + b[r][c] * w)).abs() < 0.001);
            }
        }
    }

    #[test]
    fn color_matrix_fallback_adapts_neutral() {
        let mut p = profile();
        p.fm = None;
        let m = p.transform([2.0, 1.0, 4.0, 1.0]).unwrap();
        let sums = m.map(|r| r[..3].iter().sum::<f32>());
        assert!((sums[1] - 1.0).abs() < 1e-5);
        assert!((sums[0] / sums[1] - 0.95047).abs() < 1e-5);
        assert!((sums[2] / sums[1] - 1.08883).abs() < 1e-5);
    }

    /// Writes the default develop of `AURASTITCH_DNG_DEVELOP_PROBE` (a DNG)
    /// as an sRGB PNG to `<path>.develop.png`, for colour comparisons
    /// against other RAW engines.
    #[test]
    #[ignore = "needs a local DNG; set AURASTITCH_DNG_DEVELOP_PROBE"]
    fn develop_probe() {
        let path = std::env::var_os("AURASTITCH_DNG_DEVELOP_PROBE")
            .expect("AURASTITCH_DNG_DEVELOP_PROBE is not set");
        let path = Path::new(&path);
        let img = if std::env::var_os("AURASTITCH_DNG_DEVELOP_NO_SHADING").is_some() {
            super::super::RawProcessor::process_to_f32_without_lens_shading(
                path,
                &Default::default(),
                None,
            )
            .unwrap()
            .expect("file has GainMaps")
        } else {
            super::super::RawProcessor::process_to_f32(path, &Default::default(), None).unwrap()
        }
        .to_rgb32f();
        let enc = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            let s = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            (s * 255.0 + 0.5) as u8
        };
        let out = image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
            let p = img.get_pixel(x, y);
            image::Rgb([enc(p[0]), enc(p[1]), enc(p[2])])
        });
        out.save(format!("{}.develop.png", path.display())).unwrap();
    }

    #[test]
    fn inspect_requested_dng_profile() {
        if let Some(path) = std::env::var_os("AURASTITCH_DNG_PROFILE_PROBE") {
            let profile = Profile::read(Path::new(&path)).expect("DNG profile metadata");
            assert!(profile.fm.is_some(), "forward matrix missing");
            assert!(profile.temperatures.is_some(), "dual illuminants missing");
            assert!(profile.transform([2.0, 1.0, 1.5, 1.0]).is_some());
        }
    }
}
