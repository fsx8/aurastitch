use serde_json::{Map, Value};

pub const PTS_SCHEMA_BASE: &str = "https://www.ptgui.com/schemas/project_v";
/// Read-acceptance ceiling: PTGui 13.x writes v55; higher versions are
/// rejected as forward-incompatible. This is deliberately NOT the version
/// AuraStitch writes — see `PTS_SCHEMA_VERSION_WRITE`.
pub const PTS_SCHEMA_VERSION_CURRENT: u32 = 55;
/// Version declared by `$schema` on files AuraStitch emits. PTGui readers
/// are version-strict and PTGui 12.27 writes project_v33, so files meant for PTGui 12.x must declare v33 —
/// the v55 ceiling above is PTGui 13.x-only and would be rejected there.
/// `PtsDocument::to_string` echoes the parsed version on roundtrip; future
/// authoring sites (the project<->PTS bridge) must declare this constant.
pub const PTS_SCHEMA_VERSION_WRITE: u32 = 33;
pub const PTS_SCHEMA_SUFFIX: &str = ".schema.json";
pub const PTS_CONTENT_TYPE_MARKER: &str = "contenttype";
pub const PTS_SCHEMA_FIELD: &str = "$schema";
/// Header key `software` (product name + version string, e.g. "PTGui 12.18").
pub const PTS_SOFTWARE_FIELD: &str = "software";
/// Header key `fileversion` (int; equals the `$schema` N on every PTGui file
/// inspected so far).
pub const PTS_FILEVERSION_FIELD: &str = "fileversion";
/// Header key `compatibleversion` (int).
pub const PTS_COMPATIBLE_VERSION_FIELD: &str = "compatibleversion";
/// Header key `compatibleapplication` (string).
pub const PTS_COMPATIBLE_APPLICATION_FIELD: &str = "compatibleapplication";

/// `compatibleversion` header value: the minimum reader-format family.
/// Verified against PTGui 12.10- and 12.18-written project files; both write
/// int 6 (stable across the 12.x line).
pub const PTS_COMPATIBLE_VERSION_VALUE: u32 = 6;
/// `compatibleapplication` header value. Verified against PTGui 12.10/12.18:
/// string "PTGui 11" — the minimum application family, not the writing
/// version.
pub const PTS_COMPATIBLE_APPLICATION_VALUE: &str = "PTGui 11";

/// `software` value stamped on documents AuraStitch authors (product name +
/// crate version, mirroring PTGui's "PTGui <version>" shape).
pub fn authored_software_value() -> String {
    format!("AuraStitch {}", env!("CARGO_PKG_VERSION"))
}

const PTS_CONTENT_TYPE_PROJECT: &str = "com.ptgui.project";
const PTS_CONTENT_TYPE_PROJECT_PRO: &str = "com.ptgui.project_pro";

#[derive(Debug, thiserror::Error)]
pub enum PtsJsonError {
    #[error("unsupported PTGui schema version: {found}")]
    UnsupportedSchemaVersion { found: String },
    #[error("missing PTGui content type marker '{PTS_CONTENT_TYPE_MARKER}'")]
    MissingContentType,
    #[error("unknown PTGui content type: {found}")]
    UnknownContentType { found: String },
    #[error("fileversion {found} does not match the $schema version {expected}")]
    FileVersionMismatch { found: i64, expected: u32 },
    #[error("invalid pts json: {message}")]
    Json { message: String },
}

impl From<serde_json::Error> for PtsJsonError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json {
            message: err.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtsContentType {
    Project,
    ProjectPro,
}

impl PtsContentType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => PTS_CONTENT_TYPE_PROJECT,
            Self::ProjectPro => PTS_CONTENT_TYPE_PROJECT_PRO,
        }
    }

    pub fn from_marker(value: &str) -> Option<Self> {
        match value {
            PTS_CONTENT_TYPE_PROJECT => Some(Self::Project),
            PTS_CONTENT_TYPE_PROJECT_PRO => Some(Self::ProjectPro),
            _ => None,
        }
    }
}

pub fn schema_url(version: u32) -> String {
    format!("{PTS_SCHEMA_BASE}{version}{PTS_SCHEMA_SUFFIX}")
}

fn parse_schema_version(schema: &str) -> Result<u32, PtsJsonError> {
    let rejected = || PtsJsonError::UnsupportedSchemaVersion {
        found: schema.to_string(),
    };
    let tail = schema.strip_prefix(PTS_SCHEMA_BASE).ok_or_else(rejected)?;
    let version = tail.strip_suffix(PTS_SCHEMA_SUFFIX).ok_or_else(rejected)?;
    version.parse::<u32>().map_err(|_| rejected())
}

#[derive(Debug, Clone, PartialEq)]
pub struct PtsDocument {
    content_type: PtsContentType,
    schema_version: u32,
    extra: Map<String, Value>,
}

impl PtsDocument {
    pub fn content_type(&self) -> PtsContentType {
        self.content_type
    }

    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn extra(&self) -> &Map<String, Value> {
        &self.extra
    }

    /// Parsed `software` header value (product name + version string), when
    /// present. Verified shape against PTGui 12.10/12.18-written project
    /// files: string (e.g. "PTGui 12.18").
    pub fn software(&self) -> Option<&str> {
        self.extra.get(PTS_SOFTWARE_FIELD).and_then(Value::as_str)
    }

    /// Parsed `fileversion` header value, when present. Verified shape: int,
    /// equal to the `$schema` N (enforced by [`Self::from_str`]).
    pub fn fileversion(&self) -> Option<u32> {
        self.extra
            .get(PTS_FILEVERSION_FIELD)
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
    }

    /// Parsed `compatibleversion` header value, when present. Verified
    /// against PTGui 12.10/12.18-written project files: int (both write 6).
    pub fn compatible_version(&self) -> Option<u32> {
        self.extra
            .get(PTS_COMPATIBLE_VERSION_FIELD)
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
    }

    /// Parsed `compatibleapplication` header value, when present. Verified
    /// against PTGui 12.10/12.18-written project files: string ("PTGui 11").
    pub fn compatible_application(&self) -> Option<&str> {
        self.extra
            .get(PTS_COMPATIBLE_APPLICATION_FIELD)
            .and_then(Value::as_str)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(input: &str) -> Result<Self, PtsJsonError> {
        let value: Value = serde_json::from_str(input)?;
        let obj = value.as_object().ok_or_else(|| PtsJsonError::Json {
            message: "expected a JSON object at the top level".to_string(),
        })?;
        let schema = obj
            .get(PTS_SCHEMA_FIELD)
            .and_then(Value::as_str)
            .ok_or_else(|| PtsJsonError::UnsupportedSchemaVersion {
                found: String::new(),
            })?;
        let version = parse_schema_version(schema)?;
        if version > PTS_SCHEMA_VERSION_CURRENT {
            return Err(PtsJsonError::UnsupportedSchemaVersion {
                found: schema.to_string(),
            });
        }
        let marker = obj
            .get(PTS_CONTENT_TYPE_MARKER)
            .and_then(Value::as_str)
            .ok_or(PtsJsonError::MissingContentType)?;
        let content_type = PtsContentType::from_marker(marker).ok_or_else(|| {
            PtsJsonError::UnknownContentType {
                found: marker.to_string(),
            }
        })?;
        // PTGui's own files keep `fileversion` equal to the `$schema` N
        // (verified against PTGui 12.10/v31 and 12.18/v32 writes); treat a
        // divergence as a malformed envelope rather than guessing.
        if let Some(found) = obj.get(PTS_FILEVERSION_FIELD).map(|value| {
            value.as_i64().ok_or_else(|| PtsJsonError::Json {
                message: format!("'{PTS_FILEVERSION_FIELD}' must be an integer"),
            })
        }) {
            let found = found?;
            if found != version as i64 {
                return Err(PtsJsonError::FileVersionMismatch {
                    found,
                    expected: version,
                });
            }
        }
        let mut extra = obj.clone();
        extra.remove(PTS_SCHEMA_FIELD);
        extra.remove(PTS_CONTENT_TYPE_MARKER);
        Ok(Self {
            content_type,
            schema_version: version,
            extra,
        })
    }

    /// Serialize the document. The `$schema` version echoes the parsed input
    /// on roundtrip (a v55 doc re-emits as v55, a v33 doc as v33); documents
    /// authored for PTGui 12.x readers must declare
    /// `PTS_SCHEMA_VERSION_WRITE` instead.
    ///
    /// Header fields: when the document lacks `software`, `fileversion`,
    /// `compatibleversion`, or `compatibleapplication`, the writer emits the
    /// AuraStitch defaults —
    /// `software` = [`authored_software_value`] ("AuraStitch <crate
    /// version>", mirroring PTGui's "PTGui <version>" shape),
    /// `fileversion` = the written `$schema` N (33 for authored docs via
    /// `PTS_SCHEMA_VERSION_WRITE`; PTGui 12.10→v31, 12.18→v32, 12.27→v33),
    /// `compatibleversion` = [`PTS_COMPATIBLE_VERSION_VALUE`] (int 6) and
    /// `compatibleapplication` = [`PTS_COMPATIBLE_APPLICATION_VALUE`]
    /// ("PTGui 11"). Field shapes verified against PTGui 12.10- and
    /// 12.18-written project files (types: int/int/string/string). Parsed
    /// values are preserved untouched — the writer only fills absences.
    #[allow(clippy::inherent_to_string)]
    pub fn to_string(&self) -> Result<String, PtsJsonError> {
        let mut obj = self.extra.clone();
        obj.insert(
            PTS_SCHEMA_FIELD.to_string(),
            Value::String(schema_url(self.schema_version)),
        );
        obj.insert(
            PTS_CONTENT_TYPE_MARKER.to_string(),
            Value::String(self.content_type.as_str().to_string()),
        );
        obj.entry(PTS_SOFTWARE_FIELD.to_string())
            .or_insert_with(|| Value::String(authored_software_value()));
        obj.entry(PTS_FILEVERSION_FIELD.to_string())
            .or_insert_with(|| Value::from(self.schema_version));
        obj.entry(PTS_COMPATIBLE_VERSION_FIELD.to_string())
            .or_insert_with(|| Value::from(PTS_COMPATIBLE_VERSION_VALUE));
        obj.entry(PTS_COMPATIBLE_APPLICATION_FIELD.to_string())
            .or_insert_with(|| Value::String(PTS_COMPATIBLE_APPLICATION_VALUE.to_string()));
        serde_json::to_string_pretty(&Value::Object(obj)).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(content_type: &str, schema_version: u32) -> String {
        let doc = json!({
            PTS_CONTENT_TYPE_MARKER: content_type,
            PTS_SCHEMA_FIELD: schema_url(schema_version),
            "images": [{"filename": "a.jpg"}, {"filename": "b.jpg"}],
            "com.ptgui.lensdatabase": {"entries": []},
            "panorama": {"width": 8000, "height": 4000},
        });
        serde_json::to_string(&doc).unwrap()
    }

    #[test]
    fn schema_url_matches_ptgui_pattern() {
        assert_eq!(
            schema_url(55),
            "https://www.ptgui.com/schemas/project_v55.schema.json"
        );
    }

    /// The write side must declare PTGui 12.x's version (12.27 writes v33),
    /// never the v55 read ceiling — PTGui readers are version-strict.
    #[test]
    fn write_version_is_ptgui_12_compatible() {
        assert!(schema_url(PTS_SCHEMA_VERSION_WRITE).ends_with("project_v33.schema.json"));
        const { assert!(PTS_SCHEMA_VERSION_WRITE < PTS_SCHEMA_VERSION_CURRENT) };
    }

    /// Roundtrip policy: the parsed `$schema` version is echoed, so both a
    /// PTGui 12.27-era v33 doc and a ceiling v55 doc re-emit at their own
    /// version. (Echoing v55 stays readable by AuraStitch but is not
    /// guaranteed acceptable to PTGui 12.x — write-side docs must use
    /// `PTS_SCHEMA_VERSION_WRITE`.)
    #[test]
    fn roundtrip_echoes_parsed_schema_version() {
        for version in [PTS_SCHEMA_VERSION_WRITE, PTS_SCHEMA_VERSION_CURRENT] {
            let doc = PtsDocument::from_str(&sample(PTS_CONTENT_TYPE_PROJECT, version)).unwrap();
            let out = doc.to_string().unwrap();
            assert!(out.contains(&schema_url(version)));
        }
    }

    #[test]
    fn roundtrip_preserves_unknown_fields_and_version() {
        let input = sample(PTS_CONTENT_TYPE_PROJECT, 54);
        let doc = PtsDocument::from_str(&input).unwrap();
        assert_eq!(doc.schema_version(), 54);
        assert_eq!(doc.content_type(), PtsContentType::Project);
        assert!(doc.extra().contains_key("images"));
        assert!(doc.extra().contains_key("com.ptgui.lensdatabase"));
        let out = doc.to_string().unwrap();
        let reparsed = PtsDocument::from_str(&out).unwrap();
        assert_eq!(doc.extra()["images"], reparsed.extra()["images"]);
        assert_eq!(doc.extra()["panorama"], reparsed.extra()["panorama"]);
        // The first write fills the header defaults (software/fileversion/
        // compatibleversion/compatibleapplication); the second pass must be a
        // fixed point — roundtripping must not drift or re-stamp values.
        let out2 = reparsed.to_string().unwrap();
        assert_eq!(out, out2);
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["images"][1]["filename"], "b.jpg");
        assert_eq!(value["panorama"]["width"], 8000);
        assert_eq!(
            value[PTS_SCHEMA_FIELD],
            "https://www.ptgui.com/schemas/project_v54.schema.json"
        );
    }

    #[test]
    fn content_type_roundtrip_project_and_pro() {
        for (marker, expected) in [
            (PTS_CONTENT_TYPE_PROJECT, PtsContentType::Project),
            (PTS_CONTENT_TYPE_PROJECT_PRO, PtsContentType::ProjectPro),
        ] {
            let doc = PtsDocument::from_str(&sample(marker, PTS_SCHEMA_VERSION_CURRENT)).unwrap();
            assert_eq!(doc.content_type(), expected);
            let out = doc.to_string().unwrap();
            let value: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(value[PTS_CONTENT_TYPE_MARKER], marker);
        }
    }

    #[test]
    fn missing_content_type_rejected() {
        let mut doc = json!({
            PTS_SCHEMA_FIELD: schema_url(PTS_SCHEMA_VERSION_CURRENT),
            "panorama": {},
        });
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        assert!(matches!(err, PtsJsonError::MissingContentType));
        doc[PTS_CONTENT_TYPE_MARKER] = json!(42);
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        assert!(matches!(err, PtsJsonError::MissingContentType));
    }

    #[test]
    fn unknown_content_type_rejected() {
        let doc = json!({
            PTS_CONTENT_TYPE_MARKER: "com.ptgui.template",
            PTS_SCHEMA_FIELD: schema_url(PTS_SCHEMA_VERSION_CURRENT),
        });
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        assert!(matches!(err, PtsJsonError::UnknownContentType { .. }));
    }

    #[test]
    fn missing_schema_rejected() {
        let doc = json!({ PTS_CONTENT_TYPE_MARKER: PTS_CONTENT_TYPE_PROJECT });
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        assert!(matches!(err, PtsJsonError::UnsupportedSchemaVersion { .. }));
    }

    #[test]
    fn malformed_schema_rejected() {
        for schema in [
            "https://example.com/schema.json",
            "https://www.ptgui.com/schemas/project_vabc.schema.json",
            "https://www.ptgui.com/schemas/project_v55",
            "https://www.ptgui.com/schemas/project_v55.schema.jsonx",
        ] {
            let doc = json!({
                PTS_CONTENT_TYPE_MARKER: PTS_CONTENT_TYPE_PROJECT,
                PTS_SCHEMA_FIELD: schema,
            });
            let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
            assert!(
                matches!(err, PtsJsonError::UnsupportedSchemaVersion { .. }),
                "schema {schema} should be rejected"
            );
        }
    }

    #[test]
    fn forward_version_rejected() {
        let doc = json!({
            PTS_CONTENT_TYPE_MARKER: PTS_CONTENT_TYPE_PROJECT,
            PTS_SCHEMA_FIELD: schema_url(99),
        });
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        match err {
            PtsJsonError::UnsupportedSchemaVersion { found } => assert_eq!(
                found,
                "https://www.ptgui.com/schemas/project_v99.schema.json"
            ),
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn deterministic_output() {
        let doc = PtsDocument::from_str(&sample(
            PTS_CONTENT_TYPE_PROJECT_PRO,
            PTS_SCHEMA_VERSION_CURRENT,
        ))
        .unwrap();
        let a = doc.to_string().unwrap();
        let b = doc.to_string().unwrap();
        assert_eq!(a, b);
        let first: Value = serde_json::from_str(&a).unwrap();
        let second: Value = serde_json::from_str(&a).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn invalid_json_maps_to_json_error() {
        let err = PtsDocument::from_str("{not json").unwrap_err();
        assert!(matches!(err, PtsJsonError::Json { .. }));
        let err = PtsDocument::from_str("[1, 2, 3]").unwrap_err();
        assert!(matches!(err, PtsJsonError::Json { .. }));
    }

    /// Synthetic fixture reproducing the header shape of PTGui-written
    /// project files (verified against PTGui 12.10/v31 and 12.18/v32 files;
    /// placeholder values only). Header key types: `$schema` string,
    /// `contenttype` string, `software` string, `fileversion` int,
    /// `compatibleversion` int, `compatibleapplication` string.
    #[test]
    fn fixture_header_key_types() {
        let raw = include_str!("../../tests/fixtures/pto/minimal_json.pts");
        let value: Value = serde_json::from_str(raw).unwrap();
        assert!(value[PTS_SCHEMA_FIELD].is_string());
        assert!(value[PTS_CONTENT_TYPE_MARKER].is_string());
        assert!(value[PTS_SOFTWARE_FIELD].is_string());
        assert!(value[PTS_FILEVERSION_FIELD].is_i64());
        assert!(value[PTS_COMPATIBLE_VERSION_FIELD].is_i64());
        assert!(value[PTS_COMPATIBLE_APPLICATION_FIELD].is_string());
        let doc = PtsDocument::from_str(raw).unwrap();
        assert_eq!(doc.content_type(), PtsContentType::Project);
        assert_eq!(doc.schema_version(), 33);
        assert_eq!(doc.software(), Some("PTGui 12.18"));
        assert_eq!(doc.fileversion(), Some(33));
        assert_eq!(doc.compatible_version(), Some(PTS_COMPATIBLE_VERSION_VALUE));
        assert_eq!(
            doc.compatible_application(),
            Some(PTS_COMPATIBLE_APPLICATION_VALUE)
        );
    }

    /// `project.blend` vocabulary and types as written by PTGui 12.x
    /// (checked against PTGui 12-written files): `engine` is one of exactly
    /// two strings, `seamfindingprecision` is an int (default -3, a negative
    /// log2 downscale), the rest are bools.
    #[test]
    fn fixture_blend_key_vocabulary_and_types() {
        let raw = include_str!("../../tests/fixtures/pto/minimal_json.pts");
        let value: Value = serde_json::from_str(raw).unwrap();
        let blend = &value["project"]["blend"];
        assert!(blend["seamfinding"].is_boolean());
        assert!(blend["seamfindingprecision"].is_i64());
        assert_eq!(blend["seamfindingprecision"], -3);
        assert!(blend["redmasktransparent"].is_boolean());
        assert!(blend["fillholes"].is_boolean());
        assert!(blend["maskpushseams"].is_boolean());
        assert!(
            blend["engine"] == "zerooverlap" || blend["engine"] == "multiband",
            "engine must be one of the two PTGui blend-engine strings"
        );
    }

    /// Roundtrip of a parsed document must preserve the header fields
    /// verbatim (never overwrite or re-stamp parsed values).
    #[test]
    fn roundtrip_preserves_parsed_header_fields() {
        let raw = include_str!("../../tests/fixtures/pto/minimal_json.pts");
        let doc = PtsDocument::from_str(raw).unwrap();
        let out = doc.to_string().unwrap();
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value[PTS_SOFTWARE_FIELD], "PTGui 12.18");
        assert_eq!(value[PTS_FILEVERSION_FIELD], 33);
        assert_eq!(value[PTS_COMPATIBLE_VERSION_FIELD], 6);
        assert_eq!(value[PTS_COMPATIBLE_APPLICATION_FIELD], "PTGui 11");
        let reparsed = PtsDocument::from_str(&out).unwrap();
        assert_eq!(doc, reparsed);
    }

    /// Authored documents (no parsed header fields) get the AuraStitch
    /// defaults on write: `software` "AuraStitch <crate version>",
    /// `fileversion` = the written schema N, `compatibleversion` int 6,
    /// `compatibleapplication` "PTGui 11".
    #[test]
    fn authored_doc_emits_header_defaults() {
        let doc =
            PtsDocument::from_str(&sample(PTS_CONTENT_TYPE_PROJECT, PTS_SCHEMA_VERSION_WRITE))
                .unwrap();
        assert_eq!(doc.software(), None);
        assert_eq!(doc.fileversion(), None);
        let out = doc.to_string().unwrap();
        let value: Value = serde_json::from_str(&out).unwrap();
        let software = value[PTS_SOFTWARE_FIELD].as_str().unwrap();
        assert!(
            software.starts_with("AuraStitch "),
            "authored software stamp should be \"AuraStitch <version>\", got {software}"
        );
        assert_eq!(value[PTS_FILEVERSION_FIELD], PTS_SCHEMA_VERSION_WRITE);
        assert_eq!(
            value[PTS_FILEVERSION_FIELD].as_i64(),
            Some(PTS_SCHEMA_VERSION_WRITE as i64)
        );
        assert_eq!(value[PTS_COMPATIBLE_VERSION_FIELD].as_i64(), Some(6));
        assert_eq!(value[PTS_COMPATIBLE_APPLICATION_FIELD], "PTGui 11");
        // The emitted header must re-parse cleanly under our own
        // fileversion==schema invariant.
        PtsDocument::from_str(&out).unwrap();
    }

    /// PTGui keeps `fileversion` equal to the `$schema` N; a divergent value
    /// is a malformed envelope.
    #[test]
    fn fileversion_schema_mismatch_rejected() {
        let doc = json!({
            PTS_CONTENT_TYPE_MARKER: PTS_CONTENT_TYPE_PROJECT,
            PTS_SCHEMA_FIELD: schema_url(33),
            PTS_FILEVERSION_FIELD: 32,
        });
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        match err {
            PtsJsonError::FileVersionMismatch { found, expected } => {
                assert_eq!(found, 32);
                assert_eq!(expected, 33);
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn fileversion_non_integer_rejected() {
        let doc = json!({
            PTS_CONTENT_TYPE_MARKER: PTS_CONTENT_TYPE_PROJECT,
            PTS_SCHEMA_FIELD: schema_url(33),
            PTS_FILEVERSION_FIELD: "33",
        });
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        assert!(matches!(err, PtsJsonError::Json { .. }));
        let doc = json!({
            PTS_CONTENT_TYPE_MARKER: PTS_CONTENT_TYPE_PROJECT,
            PTS_SCHEMA_FIELD: schema_url(33),
            PTS_FILEVERSION_FIELD: 33.5,
        });
        let err = PtsDocument::from_str(&serde_json::to_string(&doc).unwrap()).unwrap_err();
        assert!(matches!(err, PtsJsonError::Json { .. }));
    }
}
