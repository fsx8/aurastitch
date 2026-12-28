//! Output format, color management and the metadata written into exports.

use serde::{Deserialize, Serialize};

use crate::PanobellaProjectV1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputSettingsV1 {
    #[serde(default = "default_output_format")]
    pub format: String, // "png"|"png16"|"jpg"|"tiff16"|"tiff16f"|"tiff32f"|"exr"|"dng"|"jxl"|"jxl16"|"jp2"|"psd"|"psd16"|"psb"|"psb16"

    /// Requested LDR (SDR) output profile.
    ///
    /// Supported values:
    /// - "auto"
    /// - "srgb" | "linear"
    /// - "display_p3" | "linear_display_p3"
    /// - "rec2020" | "linear_rec2020"
    /// - "aces_cg" | "aces2065_1" (scene-linear ACES encodings)
    ///
    /// If omitted, Panobella falls back to the legacy `output.colorspace` field.
    #[serde(default)]
    pub ldr_profile: Option<String>,

    /// Requested HDR (float) output profile.
    ///
    /// Supported values are the same as `ldr_profile`, but HDR exports must be
    /// linear (this includes the scene-linear ACES encodings "aces_cg" and
    /// "aces2065_1").
    /// If omitted, Panobella defaults to "linear" for backwards compatibility.
    #[serde(default)]
    pub hdr_profile: Option<String>,

    #[serde(default = "default_colorspace")]
    pub colorspace: String, // "srgb"|"linear"
    #[serde(default = "default_input_assume")]
    pub input_assume: String, // "srgb"|"linear"

    /// Preferred layout for stereoscopic exports.
    ///
    /// Supported values:
    /// - "separate" (default): write per-eye files ("*_L" and "*_R")
    /// - "sbs": side-by-side (combined)
    /// - "ou": over-under (combined)
    #[serde(default = "default_output_stereo_layout")]
    pub stereo_layout: String,

    /// Dithering applied at the 8-bit output quantization boundary
    /// ("dither"). Only affects 8-bit RGB(A) outputs
    /// (png / jpeg / 8-bit tiff); 16-bit and float outputs are never
    /// dithered. Default `off` = historical round-to-nearest, byte-identical.
    #[serde(
        default,
        skip_serializing_if = "panobella_core::dither::DitherMode::is_off"
    )]
    pub dither: panobella_core::dither::DitherMode,

    /// Blend planes output: when enabled, the create/export flow additionally
    /// writes one full-canvas RGBA 8-bit LZW TIFF **per exposure group**
    /// (distinct exposure-time/ISO/aperture triple; no bracketing = a single
    /// plane) next to the main output as `<stem>_exposure_<n>.tif`. Default false
    /// — skipped at serialization so legacy JSON round-trips byte-identically.
    /// Rejected by validation for DNG output (blend planes are not available
    /// for DNG output).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blend_planes: bool,

    /// HDR blend planes: when enabled INSTEAD of `blend_planes`, the plane
    /// emission renders each exposure group's composite in **scene-linear f32**
    /// and writes it as a 32-bit-float TIFF at the same `<stem>_exposure_<n>.tif`
    /// names, normalized by the group's exposure scale so plane luminances
    /// match the merged HDR panorama. Mutually exclusive with
    /// `blend_planes` (same files, one format) and rejected for DNG output like
    /// the LDR flag. Default false, skipped at serialization.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hdr_blend_planes: bool,
}

fn default_cm_display() -> String {
    "sRGB".to_string()
}

fn default_cm_view() -> String {
    "Unmanaged".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorManagementSettingsV1 {
    /// Override the automatic display policy with the selected OCIO view.
    #[serde(default)]
    pub enabled: bool,

    /// OCIO config reference.
    ///
    /// - None/empty: use built-in defaults.
    /// - Otherwise: path to an `.ocio` config, absolute or relative to the project directory.
    #[serde(default)]
    pub ocio_config: Option<String>,

    /// Selected OCIO display name.
    #[serde(default = "default_cm_display")]
    pub display: String,

    /// Selected OCIO view name.
    #[serde(default = "default_cm_view")]
    pub view: String,
}

impl Default for ColorManagementSettingsV1 {
    fn default() -> Self {
        Self {
            enabled: false,
            ocio_config: None,
            display: default_cm_display(),
            view: default_cm_view(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GpsMetadataV1 {
    pub lat_deg: f64,
    pub lon_deg: f64,
    #[serde(default)]
    pub alt_m: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ProjectMetadataV1 {
    #[serde(default)]
    pub gps: Option<GpsMetadataV1>,
    #[serde(default)]
    pub heading_deg: Option<f64>,
    #[serde(default)]
    pub pitch_deg: Option<f64>,
    #[serde(default)]
    pub roll_deg: Option<f64>,
    /// Whether the output embeds the GPS/location data.
    /// `None` (older projects, migration default) keeps the historical
    /// behavior (embed when present); `Some(false)` suppresses the GPS tags
    /// at export; `Some(true)` is explicit keep.
    #[serde(default)]
    pub use_source_gps: Option<bool>,
    /// Whether the output embeds the orientation data
    /// (heading/pitch/roll). `None` keeps the historical behavior.
    #[serde(default)]
    pub use_source_orientation: Option<bool>,
    /// Output resolution in pixels per inch. Informational metadata only — the
    /// engine never resamples based on this field.
    #[serde(default)]
    pub resolution_ppi: Option<f32>,
    /// Whether outputs carry the source camera's EXIF (make, model, capture
    /// date, aperture, ISO). `None` (default) = copy; `Some(false)` = write no
    /// EXIF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_source_exif: Option<bool>,
}

fn default_output_format() -> String {
    "png".to_string()
}
fn default_colorspace() -> String {
    "srgb".to_string()
}
fn default_input_assume() -> String {
    "srgb".to_string()
}
fn default_output_stereo_layout() -> String {
    "separate".to_string()
}

impl Default for OutputSettingsV1 {
    fn default() -> Self {
        Self {
            format: default_output_format(),
            ldr_profile: None,
            hdr_profile: None,
            colorspace: default_colorspace(),
            input_assume: default_input_assume(),
            stereo_layout: default_output_stereo_layout(),
            dither: Default::default(),
            blend_planes: false,
            hdr_blend_planes: false,
        }
    }
}

impl OutputSettingsV1 {
    pub fn requested_ldr_profile(&self) -> String {
        self.ldr_profile
            .as_deref()
            .map(|s| s.to_string())
            .unwrap_or_else(|| self.colorspace.clone())
    }

    pub fn requested_hdr_profile(&self) -> String {
        self.hdr_profile
            .as_deref()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "linear".to_string())
    }
}

impl PanobellaProjectV1 {
    /// The source camera EXIF an output carries (make, model, capture date,
    /// aperture and ISO): taken from the first image with EXIF, plus the
    /// project GPS under the same `use_source_gps` flag as the XMP. `None` when
    /// the project opts out (`metadata.copy_source_exif = false`) or there is
    /// nothing to write.
    pub fn output_exif(&self) -> Option<panobella_core::export::exif::OutputExif> {
        if self.metadata.copy_source_exif == Some(false) {
            return None;
        }
        let src = self
            .images
            .iter()
            .find_map(|img| img.exif.as_ref().filter(|e| e.has_exif));
        let (date_time_original, offset_time_original) = src
            .and_then(|e| e.capture_time.as_deref())
            .and_then(panobella_core::export::exif::exif_date_time)
            .map_or((None, None), |(d, o)| (Some(d), o));
        let gps = self
            .metadata
            .gps
            .as_ref()
            .filter(|_| self.metadata.use_source_gps.unwrap_or(true))
            .map(|g| panobella_core::export::metadata::GpsMetadata {
                lat_deg: g.lat_deg,
                lon_deg: g.lon_deg,
                alt_m: g.alt_m,
            });
        let exif = panobella_core::export::exif::OutputExif {
            make: src.and_then(|e| e.make_name.clone()),
            model: src.and_then(|e| e.model_name.clone()),
            software: format!("Panobella {}", env!("CARGO_PKG_VERSION")),
            date_time_original,
            offset_time_original,
            f_number: src.and_then(|e| e.f_number),
            iso: src.and_then(|e| e.iso),
            gps,
            resolution_ppi: self.metadata.resolution_ppi.map(f64::from),
        };
        (!exif.is_empty()).then_some(exif)
    }
}

#[cfg(test)]
mod output_exif_tests {
    fn project(
        images: serde_json::Value,
        metadata: serde_json::Value,
    ) -> crate::PanobellaProjectV1 {
        let json = serde_json::json!({
            "version": 1,
            "images": images,
            "editor": serde_json::to_value(panobella_core::panorama::EditorState {
                output_width: 4,
                output_height: 2,
                ..Default::default()
            })
            .unwrap(),
            "metadata": metadata,
        });
        crate::PanobellaProjectV1::parse_bytes(json.to_string().as_bytes()).unwrap()
    }

    fn image(id: u32, exif: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "id": id, "image": { "path": format!("{id}.jpg") }, "exif": exif })
    }

    #[test]
    fn output_exif_copies_the_first_source_with_exif() {
        let images = serde_json::json!([
            image(0, serde_json::Value::Null),
            image(
                1,
                serde_json::json!({
                    "has_exif": true, "make_name": "Canon", "model_name": "Canon EOS 40D",
                    "f_number": 10.0, "iso": 100, "capture_time": "2011-04-22T06:58:14"
                })
            ),
            image(
                2,
                serde_json::json!({ "has_exif": true, "make_name": "Other" })
            ),
        ]);
        let gps = serde_json::json!({ "gps": { "lat_deg": 46.0, "lon_deg": 13.5 } });
        let e = project(images.clone(), gps.clone()).output_exif().unwrap();
        assert_eq!(e.make.as_deref(), Some("Canon"));
        assert_eq!(e.model.as_deref(), Some("Canon EOS 40D"));
        assert_eq!(e.date_time_original.as_deref(), Some("2011:04:22 06:58:14"));
        assert_eq!((e.f_number, e.iso), (Some(10.0), Some(100)));
        assert_eq!(e.gps.as_ref().map(|g| g.lat_deg), Some(46.0));

        let mut no_gps = gps.clone();
        no_gps["use_source_gps"] = serde_json::json!(false);
        assert!(project(images.clone(), no_gps)
            .output_exif()
            .unwrap()
            .gps
            .is_none());

        let mut off = gps;
        off["copy_source_exif"] = serde_json::json!(false);
        assert!(project(images, off).output_exif().is_none());

        let bare = serde_json::json!([image(0, serde_json::Value::Null)]);
        assert!(project(bare, serde_json::json!({})).output_exif().is_none());
    }
}
