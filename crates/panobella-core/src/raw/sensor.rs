//! Decoded sensor data, independent of the decoder that produced it.
//!
//! `SensorImage` carries what the RAW developer (`raw::RawProcessor`) needs:
//! the sensor samples, their per-colour black/white levels, the CFA layout,
//! the as-shot white balance, the XYZ-to-camera matrix, the active-area crop
//! and the orientation. Colour slots follow the R, G, B, E convention (the E
//! slot of three-colour cameras is NaN in the white balance).
//!
//! The matrix helpers keep a fixed f32 operation order: changing it changes
//! decoded colours in the last bits (see `RAW_COLOR_DECODE_VERSION`).

/// Sensor samples: integers as stored, or floating point.
#[derive(Debug, Clone, PartialEq)]
pub enum SensorData {
    Integer(Vec<u16>),
    Float(Vec<f32>),
}

/// TIFF orientation (tag 274).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Normal,
    HorizontalFlip,
    Rotate180,
    VerticalFlip,
    Transpose,
    Rotate90,
    Transverse,
    Rotate270,
    Unknown,
}

impl Orientation {
    pub fn from_tiff(value: u32) -> Self {
        match value {
            1 => Self::Normal,
            2 => Self::HorizontalFlip,
            3 => Self::Rotate180,
            4 => Self::VerticalFlip,
            5 => Self::Transpose,
            6 => Self::Rotate90,
            7 => Self::Transverse,
            8 => Self::Rotate270,
            _ => Self::Unknown,
        }
    }

    /// Whether displaying the image swaps its width and height.
    pub fn swaps_axes(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270
        )
    }

    pub fn to_image(self) -> image::metadata::Orientation {
        use image::metadata::Orientation as O;
        match self {
            Self::HorizontalFlip => O::FlipHorizontal,
            Self::Rotate180 => O::Rotate180,
            Self::VerticalFlip => O::FlipVertical,
            Self::Transpose => O::Rotate90FlipH,
            Self::Rotate90 => O::Rotate90,
            Self::Transverse => O::Rotate270FlipH,
            Self::Rotate270 => O::Rotate270,
            Self::Normal | Self::Unknown => O::NoTransforms,
        }
    }
}

/// Colour filter array: a repeating `width x height` tile of colour indexes
/// (0 R, 1 G, 2 B, 3 E). An empty CFA (LinearRaw, demosaiced data) reports
/// colour 0 everywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cfa {
    pub width: usize,
    pub height: usize,
    pattern: Vec<u8>,
}

impl Cfa {
    /// No mosaic.
    pub fn none() -> Self {
        Self {
            width: 0,
            height: 0,
            pattern: Vec::new(),
        }
    }

    /// A `width x height` tile in row-major order; `None` on a size
    /// mismatch or a colour index above 3.
    pub fn from_pattern(width: usize, height: usize, colors: &[u8]) -> Option<Self> {
        (width > 0
            && height > 0
            && colors.len() == width * height
            && colors.iter().all(|&c| c <= 3))
        .then(|| Self {
            width,
            height,
            pattern: colors.to_vec(),
        })
    }

    #[cfg(test)]
    /// Pattern from a row-major colour string (`"RGGB"`; `R G B E`). The
    /// tile size follows from the length: 4 = 2x2, 16 = 2 wide x 8 high,
    /// 36 = 6x6, 144 = 12x12.
    pub fn from_name(name: &str) -> Option<Self> {
        let (width, height) = match name.len() {
            0 => return Some(Self::none()),
            4 => (2, 2),
            16 => (2, 8),
            36 => (6, 6),
            144 => (12, 12),
            _ => return None,
        };
        let colors: Option<Vec<u8>> = name
            .bytes()
            .map(|c| match c {
                b'R' => Some(0),
                b'G' => Some(1),
                b'B' => Some(2),
                b'E' => Some(3),
                _ => None,
            })
            .collect();
        Self::from_pattern(width, height, &colors?)
    }

    #[inline]
    pub fn color_at(&self, row: usize, col: usize) -> usize {
        if self.width == 0 {
            return 0;
        }
        usize::from(self.pattern[(row % self.height) * self.width + col % self.width])
    }
}

/// One decoded RAW frame.
#[derive(Debug, Clone, PartialEq)]
pub struct SensorImage {
    /// TIFF `Make`/`Model`, trimmed.
    pub make: String,
    pub model: String,
    pub width: usize,
    pub height: usize,
    /// Samples per pixel: 1 for a mosaic, 3 for LinearRaw/demosaiced data.
    pub cpp: usize,
    /// As-shot white balance multipliers (R, G, B, E); NaN when unknown.
    pub wb_coeffs: [f32; 4],
    pub data: SensorData,
    pub blacklevels: [u16; 4],
    pub whitelevels: [u16; 4],
    /// XYZ to camera (rows R, G, B, E).
    pub xyz_to_cam: [[f32; 3]; 4],
    pub cfa: Cfa,
    /// Active-area margins: top, right, bottom, left.
    pub crops: [usize; 4],
    pub orientation: Orientation,
}

/// sRGB (D65) primaries to XYZ, the fallback colour matrix.
pub(crate) const SRGB_TO_XYZ: [[f32; 3]; 3] = [
    [0.412453, 0.357580, 0.180423],
    [0.212671, 0.715160, 0.072169],
    [0.019334, 0.119193, 0.950227],
];

impl SensorImage {
    /// Camera to XYZ: the pseudoinverse of [`Self::xyz_to_cam`].
    pub fn cam_to_xyz(&self) -> [[f32; 4]; 3] {
        pseudoinverse(self.xyz_to_cam)
    }

    /// Camera to XYZ with every camera row first normalized to sum to one.
    pub fn cam_to_xyz_normalized(&self) -> [[f32; 4]; 3] {
        let mut m = self.xyz_to_cam;
        for row in &mut m {
            let mut sum = 0.0f32;
            for v in row.iter() {
                sum += v;
            }
            for v in row.iter_mut() {
                *v = if sum == 0.0 { 0.0 } else { *v / sum };
            }
        }
        pseudoinverse(m)
    }

    /// White balance that maps a D65 neutral to equal camera values,
    /// normalized to green: the fallback when no as-shot balance exists.
    pub fn neutralwb(&self) -> [f32; 4] {
        let mut rgb_to_cam = [[0.0f32; 3]; 4];
        for (i, row) in rgb_to_cam.iter_mut().enumerate() {
            for (j, slot) in row.iter_mut().enumerate() {
                for (k, srgb) in SRGB_TO_XYZ.iter().enumerate() {
                    *slot += self.xyz_to_cam[i][k] * srgb[j];
                }
            }
        }
        let mut wb = [0.0f32; 4];
        for (slot, row) in wb.iter_mut().zip(&rgb_to_cam) {
            let mut sum = 0.0f32;
            for v in row {
                sum += v;
            }
            *slot = 1.0 / sum;
        }
        let green = wb[1];
        wb.map(|v| v / green)
    }
}

/// Least-squares inverse of a 4x3 matrix, `(MᵀM)⁻¹Mᵀ`, by Gauss-Jordan
/// elimination on `[MᵀM | I]`. Index loops keep the f32 operation order.
#[allow(clippy::needless_range_loop)]
pub fn pseudoinverse(m: [[f32; 3]; 4]) -> [[f32; 4]; 3] {
    let mut t = [[0.0f32; 6]; 3];
    for i in 0..3 {
        for j in 0..6 {
            t[i][j] = if j == i + 3 { 1.0 } else { 0.0 };
        }
        for j in 0..3 {
            for row in &m {
                t[i][j] += row[i] * row[j];
            }
        }
    }
    for i in 0..3 {
        let pivot = t[i][i];
        for j in 0..6 {
            t[i][j] /= pivot;
        }
        for k in 0..3 {
            if k == i {
                continue;
            }
            let factor = t[k][i];
            for j in 0..6 {
                t[k][j] -= t[i][j] * factor;
            }
        }
    }
    let mut out = [[0.0f32; 4]; 3];
    for i in 0..4 {
        for j in 0..3 {
            for k in 0..3 {
                out[j][i] += t[j][k + 3] * m[i][k];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfa_names_tile_and_reject_unknown_colors() {
        let cfa = Cfa::from_name("RGGB").unwrap();
        assert_eq!(
            [
                cfa.color_at(0, 0),
                cfa.color_at(0, 1),
                cfa.color_at(1, 0),
                cfa.color_at(1, 1)
            ],
            [0, 1, 1, 2]
        );
        assert_eq!(cfa.color_at(5, 7), 2);
        assert!(Cfa::from_name("RGGX").is_none());
        assert!(Cfa::from_name("RGB").is_none());
        assert_eq!(Cfa::none().color_at(3, 3), 0);
    }

    #[test]
    fn pseudoinverse_inverts_a_square_part() {
        let m = [[2.0, 0.0, 0.0], [0.0, 4.0, 0.0], [0.0, 0.0, 8.0], [0.0; 3]];
        let inv = pseudoinverse(m);
        assert_eq!(inv[0][0], 0.5);
        assert_eq!(inv[1][1], 0.25);
        assert_eq!(inv[2][2], 0.125);
        assert_eq!(inv[0][3], 0.0);
    }

    #[test]
    fn orientation_codes_map_to_image_transforms() {
        assert_eq!(Orientation::from_tiff(6), Orientation::Rotate90);
        assert!(Orientation::Rotate90.swaps_axes());
        assert_eq!(
            Orientation::from_tiff(0).to_image(),
            image::metadata::Orientation::NoTransforms
        );
        assert_eq!(
            Orientation::Transverse.to_image(),
            image::metadata::Orientation::Rotate270FlipH
        );
    }
}
