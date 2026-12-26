use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExportFormat {
    Png,
    Jpeg,
    Tiff16,
    Dng,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum BigTiffMode {
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TiffCompression {
    None,
    Deflate,
    Lzw,
    JpegXl,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum HdrSampleFormat {
    Float16,
    Float32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExrCompression {
    None,
    Rle,
    Zip,
    Piz,
    Dwaa,
    Htj2k256,
}

/// JPEG chroma subsampling. `Yuv444` keeps full colour resolution (the
/// default, and the only mode before the option existed); `Yuv422` halves it
/// horizontally and `Yuv420` in both directions for smaller files.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum JpegChroma {
    #[default]
    #[serde(rename = "444")]
    Yuv444,
    #[serde(rename = "422")]
    Yuv422,
    #[serde(rename = "420")]
    Yuv420,
}

impl JpegChroma {
    /// Parses `444`, `422` or `420` (also with colons, e.g. `4:2:0`).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().replace(':', "").as_str() {
            "444" => Some(Self::Yuv444),
            "422" => Some(Self::Yuv422),
            "420" => Some(Self::Yuv420),
            _ => None,
        }
    }

    /// Display form, `4:4:4` / `4:2:2` / `4:2:0`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Yuv444 => "4:4:4",
            Self::Yuv422 => "4:2:2",
            Self::Yuv420 => "4:2:0",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct JpegOptions {
    pub quality: u8,
    #[serde(default)]
    pub chroma: JpegChroma,
}

impl Default for JpegOptions {
    fn default() -> Self {
        Self {
            quality: 95,
            chroma: JpegChroma::Yuv444,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct TiffOptions {
    pub bigtiff: BigTiffMode,
    pub compression: TiffCompression,
    pub hdr_sample_format: HdrSampleFormat,
    /// Half-float HDR DNG BaselineExposure workaround:
    /// shift samples by 2^-k and record `+k` EV in the DNG BaselineExposure
    /// tag (50731) so values above 1.0 survive BaselineExposure-honoring
    /// color pipelines and LDR-referenced apps always see in-range data.
    /// `None` = auto (data-dependent `k = ceil(log2(max sample))`, capped at
    /// 16; 0 when the data is already in range, leaving in-range output
    /// byte-identical), `Some(0)` = off, `Some(k)` = fixed shift.
    /// Float32 DNG and plain TIFF outputs are never shifted.
    pub dng_f16_baseline_exposure_shift: Option<u8>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExrOptions {
    pub compression: ExrCompression,
}

impl Default for TiffOptions {
    fn default() -> Self {
        Self {
            bigtiff: BigTiffMode::Auto,
            compression: TiffCompression::Deflate,
            hdr_sample_format: HdrSampleFormat::Float32,
            dng_f16_baseline_exposure_shift: None,
        }
    }
}

impl Default for ExrOptions {
    fn default() -> Self {
        Self {
            compression: ExrCompression::Zip,
        }
    }
}
