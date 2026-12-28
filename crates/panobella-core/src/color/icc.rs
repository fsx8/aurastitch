use std::path::Path;

use anyhow::Context as _;
use image::{DynamicImage, ImageBuffer, Pixel, Primitive};
use moxcms::{CmsError, ColorProfile, DataColorSpace, Layout, TransformExecutor, TransformOptions};
use nalgebra::{Matrix3, Vector3};

use crate::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IccDeviceClass {
    Display,
    Input,
    Output,
    DeviceLink,
    ColorSpace,
    Abstract,
    NamedColor,
    Unknown([u8; 4]),
}

impl IccDeviceClass {
    fn from_bytes(bytes: [u8; 4]) -> Self {
        match &bytes {
            b"mntr" => Self::Display,
            b"scnr" => Self::Input,
            b"prtr" => Self::Output,
            b"link" => Self::DeviceLink,
            b"spac" => Self::ColorSpace,
            b"abst" => Self::Abstract,
            b"nmcl" => Self::NamedColor,
            _ => Self::Unknown(bytes),
        }
    }

    fn as_str(&self) -> String {
        match self {
            Self::Display => "display".to_string(),
            Self::Input => "input".to_string(),
            Self::Output => "output".to_string(),
            Self::DeviceLink => "device_link".to_string(),
            Self::ColorSpace => "color_space".to_string(),
            Self::Abstract => "abstract".to_string(),
            Self::NamedColor => "named_color".to_string(),
            Self::Unknown(sig) => tag_to_string(*sig),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IccProfileInfo {
    pub description: Option<String>,
    pub device_class: IccDeviceClass,
    pub color_space: String,
    pub pcs: String,
    pub tag_signatures: Vec<String>,
    pub uses_lut_tags: bool,
    pub supports_matrix_shaper_preview: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DisplayIccProfile {
    pub info: IccProfileInfo,
    xyz_d50_to_device: Matrix3<f32>,
    trc: [ToneCurve; 3],
}

impl DisplayIccProfile {
    pub fn apply_linear_srgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        let xyz = SRGB_TO_XYZ_D50 * Vector3::new(rgb[0], rgb[1], rgb[2]);
        let device_linear = self.xyz_d50_to_device * xyz;
        [
            self.trc[0].inverse(device_linear[0].clamp(0.0, 1.0)),
            self.trc[1].inverse(device_linear[1].clamp(0.0, 1.0)),
            self.trc[2].inverse(device_linear[2].clamp(0.0, 1.0)),
        ]
    }

    pub fn apply_to_srgb_rgba8(&self, rgba: &mut [u8]) {
        for px in rgba.as_chunks_mut::<4>().0 {
            let src = [
                super::transfer::srgb_u8_to_linear_f32(px[0]),
                super::transfer::srgb_u8_to_linear_f32(px[1]),
                super::transfer::srgb_u8_to_linear_f32(px[2]),
            ];
            let out = self.apply_linear_srgb(src);
            px[0] = (out[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            px[1] = (out[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            px[2] = (out[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    pub fn from_icc_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        let parsed = ParsedIccProfile::parse(bytes)?;
        parsed.into_display_profile()
    }
}

/// Convert an RGB raster to encoded sRGB at its original sample depth. The
/// working pipeline linearizes those samples using the usual sRGB transfer.
pub(crate) fn apply_input_profile(image: &mut DynamicImage, bytes: &[u8]) -> Result<(), CmsError> {
    let layout = match image {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgb16(_) => Layout::Rgb,
        DynamicImage::ImageRgba8(_) | DynamicImage::ImageRgba16(_) => Layout::Rgba,
        _ => return Ok(()),
    };
    let source = ColorProfile::new_from_slice(bytes)?;
    if source.color_space != DataColorSpace::Rgb {
        // Some decoders already convert a non-RGB file to RGB. Its original
        // profile cannot be applied to those converted samples.
        return Ok(());
    }
    let target = ColorProfile::new_srgb();
    let options = TransformOptions {
        rendering_intent: moxcms::RenderingIntent::RelativeColorimetric,
        // The fixed-point ARM path can return incorrect blue values
        // when transforming long, interleaved RGB16 buffers.
        prefer_fixed_point: false,
        ..Default::default()
    };
    match image {
        DynamicImage::ImageRgb8(pixels) => {
            let transform = source.create_transform_8bit(layout, &target, layout, options)?;
            *pixels = transform_buffer(pixels, &*transform)?;
        }
        DynamicImage::ImageRgba8(pixels) => {
            let transform = source.create_transform_8bit(layout, &target, layout, options)?;
            *pixels = transform_buffer(pixels, &*transform)?;
        }
        DynamicImage::ImageRgb16(pixels) => {
            let transform = source.create_transform_16bit(layout, &target, layout, options)?;
            *pixels = transform_buffer(pixels, &*transform)?;
        }
        DynamicImage::ImageRgba16(pixels) => {
            let transform = source.create_transform_16bit(layout, &target, layout, options)?;
            *pixels = transform_buffer(pixels, &*transform)?;
        }
        _ => unreachable!("only integer RGB layouts are accepted above"),
    }
    Ok(())
}

fn transform_buffer<T, P>(
    pixels: &ImageBuffer<P, Vec<T>>,
    transform: &dyn TransformExecutor<T>,
) -> Result<ImageBuffer<P, Vec<T>>, CmsError>
where
    T: Primitive + Default,
    P: Pixel<Subpixel = T>,
{
    let mut out = ImageBuffer::new(pixels.width(), pixels.height());
    transform.transform(pixels.as_raw(), out.as_mut())?;
    Ok(out)
}

const SRGB_TO_XYZ_D50: Matrix3<f32> = Matrix3::new(
    0.436_074_7,
    0.385_064_9,
    0.143_080_4,
    0.222_504_5,
    0.716_878_6,
    0.060_616_9,
    0.013_932_2,
    0.097_104_5,
    0.714_173_3,
);

pub fn inspect_icc_profile(path: &Path) -> anyhow::Result<IccProfileInfo> {
    let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
        .with_context(|| format!("read ICC profile {}", path.display()))?;
    let parsed = ParsedIccProfile::parse(&bytes)?;
    Ok(parsed.build_info())
}

pub fn load_display_icc_profile(path: &Path) -> anyhow::Result<DisplayIccProfile> {
    let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
        .with_context(|| format!("read ICC profile {}", path.display()))?;
    DisplayIccProfile::from_icc_bytes(&bytes)
}

#[derive(Debug, Clone)]
struct ParsedIccProfile {
    description: Option<String>,
    device_class: IccDeviceClass,
    color_space: [u8; 4],
    pcs: [u8; 4],
    tag_signatures: Vec<[u8; 4]>,
    uses_lut_tags: bool,
    matrix: Option<Matrix3<f32>>,
    trc: [Option<ToneCurve>; 3],
}

impl ParsedIccProfile {
    fn parse(bytes: &[u8]) -> anyhow::Result<Self> {
        if bytes.len() < 132 {
            anyhow::bail!("ICC profile is too short");
        }
        let declared_size = be_u32(bytes, 0)? as usize;
        if declared_size > bytes.len() {
            anyhow::bail!(
                "ICC profile is truncated: header declares {declared_size} bytes, file has {}",
                bytes.len()
            );
        }

        let device_class = IccDeviceClass::from_bytes(read_sig(bytes, 12)?);
        let color_space = read_sig(bytes, 16)?;
        let pcs = read_sig(bytes, 20)?;
        let tag_count = be_u32(bytes, 128)? as usize;

        let mut description = None;
        // The tag table holds 12-byte entries starting at offset 132; a hostile
        // count near 2^32 must not pre-allocate gigabytes before the bounds
        // checks run.
        let mut tag_signatures =
            Vec::with_capacity(tag_count.min(bytes.len().saturating_sub(132) / 12));
        let mut uses_lut_tags = false;
        let mut rxyz = None;
        let mut gxyz = None;
        let mut bxyz = None;
        let mut rtrc = None;
        let mut gtrc = None;
        let mut btrc = None;

        for idx in 0..tag_count {
            let base = 132 + idx * 12;
            if base + 12 > bytes.len() {
                anyhow::bail!("ICC tag table is truncated");
            }
            let sig = read_sig(bytes, base)?;
            let offset = be_u32(bytes, base + 4)? as usize;
            let size = be_u32(bytes, base + 8)? as usize;
            let data = slice_range(bytes, offset, size)?;
            tag_signatures.push(sig);
            if is_lut_tag(sig) {
                uses_lut_tags = true;
            }
            match &sig {
                b"desc" | b"mluc" if description.is_none() => {
                    description = parse_description_tag(data).ok();
                }
                b"rXYZ" => rxyz = Some(parse_xyz_tag(data)?),
                b"gXYZ" => gxyz = Some(parse_xyz_tag(data)?),
                b"bXYZ" => bxyz = Some(parse_xyz_tag(data)?),
                b"rTRC" => rtrc = Some(parse_curve_tag(data)?),
                b"gTRC" => gtrc = Some(parse_curve_tag(data)?),
                b"bTRC" => btrc = Some(parse_curve_tag(data)?),
                _ => {}
            }
        }

        let matrix = match (rxyz, gxyz, bxyz) {
            (Some(r), Some(g), Some(b)) => Some(Matrix3::from_columns(&[r, g, b])),
            _ => None,
        };

        Ok(Self {
            description,
            device_class,
            color_space,
            pcs,
            tag_signatures,
            uses_lut_tags,
            matrix,
            trc: [rtrc, gtrc, btrc],
        })
    }

    fn build_info(&self) -> IccProfileInfo {
        let mut warnings = Vec::new();
        if self.device_class != IccDeviceClass::Display {
            warnings.push(format!(
                "ICC profile class '{}' is not a display profile.",
                self.device_class.as_str()
            ));
        }
        if &self.color_space != b"RGB " {
            warnings.push(format!(
                "ICC profile color space '{}' is unsupported for preview compensation.",
                tag_to_string(self.color_space)
            ));
        }
        if &self.pcs != b"XYZ " {
            warnings.push(format!(
                "ICC profile PCS '{}' is unsupported for deterministic preview compensation.",
                tag_to_string(self.pcs)
            ));
        }
        if self.uses_lut_tags {
            warnings.push(
                "ICC profile uses LUT-heavy tags; this build only supports matrix/TRC monitor profiles."
                    .to_string(),
            );
        }
        if self.matrix.is_none() {
            warnings.push(
                "ICC profile is missing one or more RGB colorant tags (rXYZ/gXYZ/bXYZ)."
                    .to_string(),
            );
        }
        if self.trc.iter().any(|c| c.is_none()) {
            warnings.push(
                "ICC profile is missing one or more tone-curve tags (rTRC/gTRC/bTRC).".to_string(),
            );
        }

        let supports_matrix_shaper_preview = warnings.is_empty();

        IccProfileInfo {
            description: self.description.clone(),
            device_class: self.device_class.clone(),
            color_space: tag_to_string(self.color_space),
            pcs: tag_to_string(self.pcs),
            tag_signatures: self
                .tag_signatures
                .iter()
                .map(|sig| tag_to_string(*sig))
                .collect(),
            uses_lut_tags: self.uses_lut_tags,
            supports_matrix_shaper_preview,
            warnings,
        }
    }

    fn into_display_profile(self) -> anyhow::Result<DisplayIccProfile> {
        let info = self.build_info();
        if self.device_class != IccDeviceClass::Display {
            anyhow::bail!(
                "unsupported ICC profile class '{}': only display profiles are allowed",
                self.device_class.as_str()
            );
        }
        if &self.color_space != b"RGB " {
            anyhow::bail!(
                "unsupported ICC profile color space '{}': expected RGB monitor profile",
                tag_to_string(self.color_space)
            );
        }
        if &self.pcs != b"XYZ " {
            anyhow::bail!(
                "unsupported ICC profile PCS '{}': expected XYZ matrix/TRC profile",
                tag_to_string(self.pcs)
            );
        }
        if self.uses_lut_tags {
            anyhow::bail!(
                "unsupported ICC profile: LUT-heavy monitor profiles are not supported in this build"
            );
        }

        let device_to_xyz = self
            .matrix
            .with_context(|| "unsupported ICC profile: missing RGB colorant tags")?;
        let xyz_d50_to_device = device_to_xyz.try_inverse().with_context(|| {
            "unsupported ICC profile: RGB colorant matrix is singular and cannot be inverted"
        })?;

        let trc = [
            self.trc[0]
                .clone()
                .with_context(|| "unsupported ICC profile: missing rTRC tone curve")?,
            self.trc[1]
                .clone()
                .with_context(|| "unsupported ICC profile: missing gTRC tone curve")?,
            self.trc[2]
                .clone()
                .with_context(|| "unsupported ICC profile: missing bTRC tone curve")?,
        ];

        Ok(DisplayIccProfile {
            info,
            xyz_d50_to_device,
            trc,
        })
    }
}

#[derive(Debug, Clone)]
enum ToneCurve {
    Identity,
    Gamma(f32),
    Sampled(Vec<f32>),
    Parametric(ParametricCurve),
}

impl ToneCurve {
    fn inverse(&self, y: f32) -> f32 {
        let y = y.clamp(0.0, 1.0);
        match self {
            Self::Identity => y,
            Self::Gamma(gamma) => {
                if *gamma <= 0.0 {
                    y
                } else {
                    y.powf(1.0 / *gamma)
                }
            }
            Self::Sampled(samples) => invert_sampled_curve(samples, y),
            Self::Parametric(curve) => curve.inverse(y),
        }
    }
}

#[derive(Debug, Clone)]
enum ParametricCurve {
    Type0 {
        g: f32,
    },
    Type1 {
        g: f32,
        a: f32,
        b: f32,
    },
    Type2 {
        g: f32,
        a: f32,
        b: f32,
        c: f32,
    },
    Type3 {
        g: f32,
        a: f32,
        b: f32,
        c: f32,
        d: f32,
    },
    Type4 {
        g: f32,
        a: f32,
        b: f32,
        c: f32,
        d: f32,
        e: f32,
        f: f32,
    },
}

impl ParametricCurve {
    fn inverse(&self, y: f32) -> f32 {
        match self {
            Self::Type0 { g } => {
                if *g <= 0.0 {
                    y
                } else {
                    y.powf(1.0 / *g)
                }
            }
            Self::Type1 { g, a, b } => {
                if *a == 0.0 || *g <= 0.0 {
                    0.0
                } else {
                    ((y.max(0.0).powf(1.0 / *g)) - *b) / *a
                }
            }
            Self::Type2 { g, a, b, c } => {
                if *a == 0.0 || *g <= 0.0 {
                    0.0
                } else {
                    (((y - *c).max(0.0)).powf(1.0 / *g) - *b) / *a
                }
            }
            Self::Type3 { g, a, b, c, d } => {
                let breakpoint_y = c * d;
                if y < breakpoint_y {
                    if *c == 0.0 {
                        0.0
                    } else {
                        y / *c
                    }
                } else if *a == 0.0 || *g <= 0.0 {
                    0.0
                } else {
                    ((y.powf(1.0 / *g)) - *b) / *a
                }
            }
            Self::Type4 {
                g,
                a,
                b,
                c,
                d,
                e,
                f,
            } => {
                let breakpoint_y = c * d + f;
                if y < breakpoint_y {
                    if *c == 0.0 {
                        0.0
                    } else {
                        (y - *f) / *c
                    }
                } else if *a == 0.0 || *g <= 0.0 {
                    0.0
                } else {
                    (((y - *e).max(0.0)).powf(1.0 / *g) - *b) / *a
                }
            }
        }
        .clamp(0.0, 1.0)
    }
}

fn invert_sampled_curve(samples: &[f32], y: f32) -> f32 {
    if samples.is_empty() {
        return y;
    }
    if samples.len() == 1 {
        let gamma = samples[0].max(1e-6);
        return y.powf(1.0 / gamma).clamp(0.0, 1.0);
    }
    if y <= samples[0] {
        return 0.0;
    }
    for i in 0..samples.len() - 1 {
        let a = samples[i];
        let b = samples[i + 1];
        if y <= b || i + 2 == samples.len() {
            let denom = (b - a).abs().max(1e-6);
            let t = ((y - a) / denom).clamp(0.0, 1.0);
            return ((i as f32) + t) / ((samples.len() - 1) as f32);
        }
    }
    1.0
}

fn parse_description_tag(bytes: &[u8]) -> anyhow::Result<String> {
    let sig = read_sig(bytes, 0)?;
    match &sig {
        b"desc" => {
            let len = be_u32(bytes, 8)? as usize;
            if len == 0 {
                return Ok(String::new());
            }
            let start = 12;
            let raw = slice_range(bytes, start, len.min(bytes.len().saturating_sub(start)))?;
            let trimmed = raw.split(|b| *b == 0).next().unwrap_or(raw);
            Ok(String::from_utf8_lossy(trimmed).trim().to_string())
        }
        b"mluc" => {
            let count = be_u32(bytes, 8)? as usize;
            let record_size = be_u32(bytes, 12)? as usize;
            if count == 0 || record_size < 12 {
                return Ok(String::new());
            }
            let rec = slice_range(bytes, 16, record_size)?;
            let len = be_u32(rec, 4)? as usize;
            let off = be_u32(rec, 8)? as usize;
            let raw = slice_range(bytes, off, len)?;
            let utf16: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            Ok(String::from_utf16_lossy(&utf16).trim().to_string())
        }
        _ => anyhow::bail!("unsupported description tag type '{}'", tag_to_string(sig)),
    }
}

fn parse_xyz_tag(bytes: &[u8]) -> anyhow::Result<Vector3<f32>> {
    let sig = read_sig(bytes, 0)?;
    if &sig != b"XYZ " {
        anyhow::bail!("expected XYZ tag, got '{}'", tag_to_string(sig));
    }
    Ok(Vector3::new(
        s15fixed16_be(bytes, 8)?,
        s15fixed16_be(bytes, 12)?,
        s15fixed16_be(bytes, 16)?,
    ))
}

fn parse_curve_tag(bytes: &[u8]) -> anyhow::Result<ToneCurve> {
    let sig = read_sig(bytes, 0)?;
    match &sig {
        b"curv" => {
            let count = be_u32(bytes, 8)? as usize;
            match count {
                0 => Ok(ToneCurve::Identity),
                1 => {
                    let gamma = u8fixed8_be(bytes, 12)?;
                    Ok(ToneCurve::Gamma(gamma.max(1e-6)))
                }
                _ => {
                    // Each entry is a 2-byte sample starting at offset 12; cap
                    // the pre-allocation by the bytes actually present so a
                    // hostile count cannot request gigabytes up front.
                    let mut out = Vec::with_capacity(count.min(bytes.len().saturating_sub(12) / 2));
                    for i in 0..count {
                        out.push((be_u16(bytes, 12 + i * 2)? as f32) / 65535.0);
                    }
                    Ok(ToneCurve::Sampled(out))
                }
            }
        }
        b"para" => {
            let ftype = be_u16(bytes, 8)?;
            let params = match ftype {
                0 => 1,
                1 => 3,
                2 => 4,
                3 => 5,
                4 => 7,
                _ => anyhow::bail!("unsupported parametric curve type {ftype}"),
            };
            let mut vals = Vec::with_capacity(params);
            for i in 0..params {
                vals.push(s15fixed16_be(bytes, 12 + i * 4)?);
            }
            let curve = match ftype {
                0 => ParametricCurve::Type0 { g: vals[0] },
                1 => ParametricCurve::Type1 {
                    g: vals[0],
                    a: vals[1],
                    b: vals[2],
                },
                2 => ParametricCurve::Type2 {
                    g: vals[0],
                    a: vals[1],
                    b: vals[2],
                    c: vals[3],
                },
                3 => ParametricCurve::Type3 {
                    g: vals[0],
                    a: vals[1],
                    b: vals[2],
                    c: vals[3],
                    d: vals[4],
                },
                4 => ParametricCurve::Type4 {
                    g: vals[0],
                    a: vals[1],
                    b: vals[2],
                    c: vals[3],
                    d: vals[4],
                    e: vals[5],
                    f: vals[6],
                },
                _ => unreachable!(),
            };
            Ok(ToneCurve::Parametric(curve))
        }
        _ => anyhow::bail!("unsupported TRC tag type '{}'", tag_to_string(sig)),
    }
}

fn is_lut_tag(sig: [u8; 4]) -> bool {
    matches!(
        &sig,
        b"A2B0" | b"A2B1" | b"A2B2" | b"B2A0" | b"B2A1" | b"B2A2" | b"mAB " | b"mBA "
    )
}

fn slice_range(bytes: &[u8], offset: usize, size: usize) -> anyhow::Result<&[u8]> {
    let end = offset
        .checked_add(size)
        .with_context(|| "ICC tag range overflow")?;
    bytes
        .get(offset..end)
        .with_context(|| format!("ICC tag range {offset}..{end} is out of bounds"))
}

fn read_sig(bytes: &[u8], offset: usize) -> anyhow::Result<[u8; 4]> {
    bytes
        .get(offset..offset + 4)
        .map(|s| [s[0], s[1], s[2], s[3]])
        .with_context(|| format!("ICC field at {offset}..{} is out of bounds", offset + 4))
}

fn be_u32(bytes: &[u8], offset: usize) -> anyhow::Result<u32> {
    Ok(u32::from_be_bytes(read_sig(bytes, offset)?))
}

fn be_u16(bytes: &[u8], offset: usize) -> anyhow::Result<u16> {
    let s = bytes
        .get(offset..offset + 2)
        .with_context(|| format!("ICC field at {offset}..{} is out of bounds", offset + 2))?;
    Ok(u16::from_be_bytes([s[0], s[1]]))
}

fn s15fixed16_be(bytes: &[u8], offset: usize) -> anyhow::Result<f32> {
    let s = bytes
        .get(offset..offset + 4)
        .with_context(|| format!("ICC field at {offset}..{} is out of bounds", offset + 4))?;
    Ok((i32::from_be_bytes([s[0], s[1], s[2], s[3]]) as f32) / 65536.0)
}

fn u8fixed8_be(bytes: &[u8], offset: usize) -> anyhow::Result<f32> {
    Ok((be_u16(bytes, offset)? as f32) / 256.0)
}

fn tag_to_string(sig: [u8; 4]) -> String {
    String::from_utf8_lossy(&sig).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    /// A hostile tag count near 2^32 must fail the bounds checks instead of
    /// pre-allocating gigabytes from untrusted input (bounded with_capacity).
    #[test]
    fn hostile_tag_count_errors_without_huge_allocation() {
        let mut bytes = vec![0u8; 132];
        bytes[0..4].copy_from_slice(&132u32.to_be_bytes()); // declared_size = len
        bytes[128..132].copy_from_slice(&u32::MAX.to_be_bytes()); // tag_count
        let result = ParsedIccProfile::parse(&bytes);
        assert!(result.is_err(), "truncated tag table must be an error");
    }

    /// Same class of guard for a `curv` payload whose count claims billions of
    /// 2-byte samples in a 12-byte buffer.
    #[test]
    fn hostile_curv_count_errors_without_huge_allocation() {
        let mut data = Vec::with_capacity(12);
        data.extend_from_slice(b"curv");
        data.extend_from_slice(&0u16.to_be_bytes()); // reserved
        data.extend_from_slice(&u32::MAX.to_be_bytes()); // count
        let result = parse_curve_tag(&data);
        assert!(
            result.is_err(),
            "curv count beyond the buffer must be an error"
        );
    }

    fn sig(s: &str) -> [u8; 4] {
        let bytes = s.as_bytes();
        [bytes[0], bytes[1], bytes[2], bytes[3]]
    }

    fn pad4(mut data: Vec<u8>) -> Vec<u8> {
        while !data.len().is_multiple_of(4) {
            data.push(0);
        }
        data
    }

    fn be32(v: u32) -> [u8; 4] {
        v.to_be_bytes()
    }

    fn be16(v: u16) -> [u8; 2] {
        v.to_be_bytes()
    }

    fn s15(v: f32) -> [u8; 4] {
        ((v * 65536.0).round() as i32).to_be_bytes()
    }

    fn u8_8(v: f32) -> [u8; 2] {
        ((v * 256.0).round() as u16).to_be_bytes()
    }

    fn xyz_tag(x: f32, y: f32, z: f32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"XYZ ");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&s15(x));
        out.extend_from_slice(&s15(y));
        out.extend_from_slice(&s15(z));
        pad4(out)
    }

    fn gamma_curve_tag(gamma: f32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"curv");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&be32(1));
        out.extend_from_slice(&u8_8(gamma));
        pad4(out)
    }

    fn para_curve_tag_srgb() -> Vec<u8> {
        let params = [
            2.4,
            1.0 / 1.055,
            0.055 / 1.055,
            1.0 / 12.92,
            0.04045,
            0.0,
            0.0,
        ];
        let mut out = Vec::new();
        out.extend_from_slice(b"para");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&be16(4));
        out.extend_from_slice(&be16(0));
        for p in params {
            out.extend_from_slice(&s15(p));
        }
        pad4(out)
    }

    fn desc_tag(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"desc");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&be32((name.len() + 1) as u32));
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        pad4(out)
    }

    fn dummy_lut_tag() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"mAB ");
        out.extend_from_slice(&[0; 12]);
        pad4(out)
    }

    fn make_profile(device_class: &str, use_lut: bool, use_para_curve: bool) -> Vec<u8> {
        let matrix = [
            [0.436_074_7, 0.385_064_9, 0.143_080_4],
            [0.222_504_5, 0.716_878_6, 0.060_616_9],
            [0.013_932_2, 0.097_104_5, 0.714_173_3],
        ];
        let curve = if use_para_curve {
            para_curve_tag_srgb()
        } else {
            gamma_curve_tag(2.2)
        };

        let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![
            (sig("desc"), desc_tag("Test Display")),
            (
                sig("rXYZ"),
                xyz_tag(matrix[0][0], matrix[1][0], matrix[2][0]),
            ),
            (
                sig("gXYZ"),
                xyz_tag(matrix[0][1], matrix[1][1], matrix[2][1]),
            ),
            (
                sig("bXYZ"),
                xyz_tag(matrix[0][2], matrix[1][2], matrix[2][2]),
            ),
            (sig("rTRC"), curve.clone()),
            (sig("gTRC"), curve.clone()),
            (sig("bTRC"), curve.clone()),
        ];
        if use_lut {
            tags.push((sig("A2B0"), dummy_lut_tag()));
        }

        let tag_count = tags.len();
        let mut header = vec![0u8; 128];
        header[12..16].copy_from_slice(device_class.as_bytes());
        header[16..20].copy_from_slice(b"RGB ");
        header[20..24].copy_from_slice(b"XYZ ");
        header[36..40].copy_from_slice(b"acsp");

        let mut table = Vec::new();
        table.extend_from_slice(&be32(tag_count as u32));
        let mut data = Vec::new();
        let mut offset = 128 + 4 + tag_count * 12;
        for (sig, payload) in &tags {
            table.extend_from_slice(sig);
            table.extend_from_slice(&be32(offset as u32));
            table.extend_from_slice(&be32(payload.len() as u32));
            data.extend_from_slice(payload);
            offset += payload.len();
        }

        let total_size = (header.len() + table.len() + data.len()) as u32;
        header[0..4].copy_from_slice(&be32(total_size));

        let mut out = Vec::new();
        out.extend_from_slice(&header);
        out.extend_from_slice(&table);
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn parses_matrix_shaper_display_profile() {
        let bytes = make_profile("mntr", false, false);
        let profile = DisplayIccProfile::from_icc_bytes(&bytes).unwrap();
        assert_eq!(profile.info.device_class, IccDeviceClass::Display);
        assert_eq!(profile.info.description.as_deref(), Some("Test Display"));
        assert_eq!(profile.info.color_space, "RGB");
        assert_eq!(profile.info.pcs, "XYZ");
        assert!(profile.info.supports_matrix_shaper_preview);
        assert!(!profile.info.uses_lut_tags);
    }

    #[test]
    fn rejects_input_class_profile_for_monitor_preview() {
        let bytes = make_profile("scnr", false, false);
        let err = DisplayIccProfile::from_icc_bytes(&bytes)
            .unwrap_err()
            .to_string();
        assert!(err.contains("only display profiles are allowed"));
    }

    #[test]
    fn rejects_lut_heavy_profile_but_reports_warning() {
        let bytes = make_profile("mntr", true, false);
        let parsed = ParsedIccProfile::parse(&bytes).unwrap();
        let info = parsed.build_info();
        assert!(info.uses_lut_tags);
        assert!(info.warnings.iter().any(|w| w.contains("LUT-heavy tags")));

        let err = DisplayIccProfile::from_icc_bytes(&bytes)
            .unwrap_err()
            .to_string();
        assert!(err.contains("LUT-heavy monitor profiles"));
    }

    #[test]
    fn parametric_srgb_curve_is_near_identity_for_srgb_primaries() {
        let bytes = make_profile("mntr", false, true);
        let profile = DisplayIccProfile::from_icc_bytes(&bytes).unwrap();
        let out = profile.apply_linear_srgb([0.18, 0.18, 0.18]);
        let expected = [
            0.18f32.powf(1.0 / 2.4) * 1.055 - 0.055,
            0.18f32.powf(1.0 / 2.4) * 1.055 - 0.055,
            0.18f32.powf(1.0 / 2.4) * 1.055 - 0.055,
        ];
        assert_relative_eq!(out[0], expected[0], epsilon = 2e-3);
        assert_relative_eq!(out[1], expected[1], epsilon = 2e-3);
        assert_relative_eq!(out[2], expected[2], epsilon = 2e-3);
    }

    #[test]
    fn sampled_curve_inverse_interpolates_monotonic_table() {
        let curve = ToneCurve::Sampled(vec![0.0, 0.25, 0.5, 1.0]);
        assert_relative_eq!(curve.inverse(0.0), 0.0, epsilon = 1e-6);
        assert_relative_eq!(curve.inverse(0.375), 0.5, epsilon = 1e-6);
        assert_relative_eq!(curve.inverse(1.0), 1.0, epsilon = 1e-6);
    }
}
