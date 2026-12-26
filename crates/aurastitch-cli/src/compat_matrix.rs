use serde::Deserialize;
use std::path::PathBuf;

pub const SUPPORTED_EXPORT_FORMATS_V1: &[&str] =
    &["png", "jpeg", "tiff16", "tiff16f", "tiff32f", "exr", "dng"];

pub const SUPPORTED_PANOTOOLS_LINE_KINDS_V1: &[&str] = &["#", "p", "i", "c"];
pub const SUPPORTED_PANOTOOLS_P_TOKENS_V1: &[&str] = &["w", "h", "f", "v"];
pub const SUPPORTED_PANOTOOLS_I_TOKENS_V1: &[&str] = &["w", "h", "f", "v", "y", "p", "r", "n"];
pub const SUPPORTED_PANOTOOLS_C_TOKENS_V1: &[&str] = &["n", "N", "x", "y", "X", "Y", "t"];

#[derive(Debug, Clone, Deserialize)]
pub struct CompatibilityMatrixV1 {
    pub schema_version: u32,
    pub releases: Vec<CompatibilityReleaseV1>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompatibilityReleaseV1 {
    pub app_version: String,
    pub outputs: CompatibilityOutputsV1,
    pub interop: CompatibilityInteropV1,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompatibilityOutputsV1 {
    pub formats: Vec<String>,
    #[serde(default)]
    pub legacy_formats: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompatibilityInteropV1 {
    pub panotools: CompatibilityPanoToolsV1,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompatibilityPanoToolsV1 {
    pub formats: Vec<String>,
    pub supported_subset_v1: CompatibilityPanoToolsSubsetV1,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompatibilityPanoToolsSubsetV1 {
    pub line_kinds: Vec<String>,
    pub p_tokens: Vec<String>,
    pub i_tokens: Vec<String>,
    pub c_tokens: Vec<String>,
}

pub fn matrix_json_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/compatibility/compatibility_matrix.json")
}

pub fn matrix_md_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/compatibility/compatibility_matrix.md")
}

pub fn load_compatibility_matrix_v1() -> anyhow::Result<CompatibilityMatrixV1> {
    let p = matrix_json_path();
    let bytes = std::fs::read(&p)?;
    let m: CompatibilityMatrixV1 = serde_json::from_slice(&bytes)?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_matrix_files_exist() {
        assert!(matrix_json_path().is_file());
        assert!(matrix_md_path().is_file());
    }

    #[test]
    fn matrix_schema_is_v1() {
        let m = load_compatibility_matrix_v1().unwrap();
        assert_eq!(m.schema_version, 1);
    }

    #[test]
    fn matrix_includes_current_app_version_and_supported_formats() {
        let m = load_compatibility_matrix_v1().unwrap();
        let this = env!("CARGO_PKG_VERSION");
        let rel = m
            .releases
            .iter()
            .find(|r| r.app_version == this)
            .unwrap_or_else(|| {
                panic!("compatibility matrix missing release entry for app_version={this}")
            });

        let mut got = rel.outputs.formats.clone();
        got.sort();
        let mut expected = SUPPORTED_EXPORT_FORMATS_V1
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        expected.sort();
        assert_eq!(got, expected);

        let mut legacy = rel.outputs.legacy_formats.clone();
        legacy.sort();
        assert_eq!(legacy, vec!["qtvr.mov".to_string()]);
    }

    #[test]
    fn matrix_panotools_subset_matches_strict_parser_contract() {
        let m = load_compatibility_matrix_v1().unwrap();
        let this = env!("CARGO_PKG_VERSION");
        let rel = m
            .releases
            .iter()
            .find(|r| r.app_version == this)
            .expect("release entry");

        let subset = &rel.interop.panotools.supported_subset_v1;

        let mut got_line_kinds = subset.line_kinds.clone();
        got_line_kinds.sort();
        let mut exp_line_kinds = SUPPORTED_PANOTOOLS_LINE_KINDS_V1
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        exp_line_kinds.sort();
        assert_eq!(got_line_kinds, exp_line_kinds);

        let mut got_p = subset.p_tokens.clone();
        got_p.sort();
        let mut exp_p = SUPPORTED_PANOTOOLS_P_TOKENS_V1
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        exp_p.sort();
        assert_eq!(got_p, exp_p);

        let mut got_i = subset.i_tokens.clone();
        got_i.sort();
        let mut exp_i = SUPPORTED_PANOTOOLS_I_TOKENS_V1
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        exp_i.sort();
        assert_eq!(got_i, exp_i);

        let mut got_c = subset.c_tokens.clone();
        got_c.sort();
        let mut exp_c = SUPPORTED_PANOTOOLS_C_TOKENS_V1
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        exp_c.sort();
        assert_eq!(got_c, exp_c);

        let mut formats = rel.interop.panotools.formats.clone();
        formats.sort();
        assert_eq!(formats, vec!["pto".to_string(), "pts".to_string()]);
    }

    /// Cross-pin: these constants duplicate the strict PTO parser's supported
    /// token sets (`aurastitch_core::interop::pto`), so they must move
    /// together — the parser derives its checks from its own exported consts,
    /// and this test fails on any drift between the two sides.
    #[test]
    fn matrix_constants_match_pto_parser_token_sets() {
        let sorted = |items: &[&str]| {
            let mut v: Vec<String> = items.iter().map(|s| s.to_string()).collect();
            v.sort();
            v
        };
        let pto_line_kinds = aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_LINE_KINDS;
        let mut pto_line_kinds: Vec<String> =
            pto_line_kinds.iter().map(|c| c.to_string()).collect();
        pto_line_kinds.sort();

        assert_eq!(
            sorted(SUPPORTED_PANOTOOLS_LINE_KINDS_V1),
            pto_line_kinds,
            "matrix line kinds drifted from the strict PTO parser"
        );
        assert_eq!(
            sorted(SUPPORTED_PANOTOOLS_P_TOKENS_V1),
            sorted(aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_P_TOKENS),
            "matrix p-line tokens drifted from the strict PTO parser"
        );
        assert_eq!(
            sorted(SUPPORTED_PANOTOOLS_I_TOKENS_V1),
            sorted(aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_I_TOKENS),
            "matrix i-line tokens drifted from the strict PTO parser"
        );
        assert_eq!(
            sorted(SUPPORTED_PANOTOOLS_C_TOKENS_V1),
            sorted(aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_C_TOKENS),
            "matrix c-line tokens drifted from the strict PTO parser"
        );
    }
}
