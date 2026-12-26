//! Cross-pin: the published compatibility matrix's declared PanoTools subset
//! must exactly match the strict PTO parser's supported token sets
//! (`aurastitch_core::interop::pto`).
//!
//! Chain: matrix JSON ↔ `compat_matrix.rs` constants are pinned by the
//! in-crate unit tests; the constants ↔ parser are pinned by the
//! `matrix_constants_match_pto_parser_token_sets` unit test; this integration
//! test closes the loop JSON ↔ parser directly, so a drift anywhere in that
//! chain fails a test instead of shipping a stale matrix.

use serde_json::Value;

fn matrix_path() -> std::path::PathBuf {
    // Same layout the compat_matrix module uses (CARGO_MANIFEST_DIR-relative).
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/compatibility/compatibility_matrix.json")
}

fn sorted_strings(values: &[Value]) -> Vec<String> {
    let mut v: Vec<String> = values
        .iter()
        .map(|x| x.as_str().expect("token must be a string").to_string())
        .collect();
    v.sort();
    v
}

fn parser_sorted(tokens: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = tokens.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

#[test]
fn published_matrix_panotools_subset_matches_pto_parser_token_sets() {
    let bytes = std::fs::read(matrix_path()).expect("read compatibility_matrix.json");
    let m: Value = serde_json::from_slice(&bytes).expect("parse compatibility_matrix.json");
    let this = env!("CARGO_PKG_VERSION");
    let rel = m["releases"]
        .as_array()
        .expect("releases array")
        .iter()
        .find(|r| r["app_version"].as_str() == Some(this))
        .unwrap_or_else(|| panic!("compatibility matrix missing release for app_version={this}"));
    let subset = &rel["interop"]["panotools"]["supported_subset_v1"];

    let pto_line_kinds = aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_LINE_KINDS;
    let mut pto_line_kinds: Vec<String> = pto_line_kinds.iter().map(|c| c.to_string()).collect();
    pto_line_kinds.sort();
    assert_eq!(
        sorted_strings(subset["line_kinds"].as_array().expect("line_kinds")),
        pto_line_kinds,
        "published matrix line kinds drifted from the strict PTO parser"
    );
    assert_eq!(
        sorted_strings(subset["p_tokens"].as_array().expect("p_tokens")),
        parser_sorted(aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_P_TOKENS),
        "published matrix p-line tokens drifted from the strict PTO parser"
    );
    assert_eq!(
        sorted_strings(subset["i_tokens"].as_array().expect("i_tokens")),
        parser_sorted(aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_I_TOKENS),
        "published matrix i-line tokens drifted from the strict PTO parser"
    );
    assert_eq!(
        sorted_strings(subset["c_tokens"].as_array().expect("c_tokens")),
        parser_sorted(aurastitch_core::interop::pto::SUPPORTED_PANOTOOLS_C_TOKENS),
        "published matrix c-line tokens drifted from the strict PTO parser"
    );
}
