//! EMoR (Empirical Model of Response) tables — Grossberg & Nayar,
//! "Modeling the Space of Camera Response Functions", IEEE PAMI 26(10), 2004
//! (Columbia CAVE lab). The lab publishes the files without a licence, so
//! they are not part of this repository: `AURASTITCH_EMOR_DIR` names the
//! folder that holds them (`docs/reference/third_party_notices.md` says where
//! to get them).
//!
//! The two files are read and parsed once per process and must match the
//! published SHA-256, so every consumer sees bit-identical tables: `emor.txt` carries the response model (grid `E`, mean `f0`,
//! basis `h(1..25)`) and `invemor.txt` the inverse model (grid `B`, mean
//! `g0`, basis `hinv(1..25)`), each 1024 samples per section.
//!
//! Curve convention (measured on the published data):
//! - `response_mean(x)` / `response_basis(x, j)` evaluate the FORWARD
//!   response `f` (scene-linear irradiance → measured intensity) on the `E`
//!   grid. `f0` is monotone 0→1.
//! - `inverse_mean(p)` / `inverse_basis(p, j)` evaluate the INVERSE response
//!   `g` (measured intensity → scene-linear irradiance) on the `B` grid.
//!   `g0` is monotone 0→1.
//! - Every basis vector vanishes at both endpoints, so any linear
//!   combination keeps the curve pinned: `curve(0) = 0`, `curve(1) = 1`.
//! - `g0` is the mean of the individually inverted DoRF curves, NOT the
//!   numerical inverse of `f0` (published model property): the round trip
//!   `g0(f0(x))` deviates from `x` by up to ≈0.0572 on [0,1]. Fitters must
//!   use the inverse tables, which is what they are published for.
//!
//! All evaluation is linear interpolation over the parsed grid with input
//! clamping to `[0, 1]` — deterministic, no allocation on the hot path.

/// Number of samples per table section (measured on the published files).
pub const EMOR_SAMPLES: usize = 1024;

/// Number of PCA basis vectors per direction (measured on the published files).
pub const EMOR_BASIS_COUNT: usize = 25;

/// Names the folder with `emor.txt` and `invemor.txt`.
pub const EMOR_DIR_ENV: &str = "AURASTITCH_EMOR_DIR";

const EMOR_SHA256: &str = "7cb62d511e936a4d597f2323d3c914b334fd2e0757a05c944f12f7d164d5cc78";
const INVEMOR_SHA256: &str = "86dd5444b1d6bbfbabb02c39519909226a77774543a82a69a6f2b962914d82ee";

fn read_table(dir: &std::path::Path, name: &str, sha256: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let path = dir.join(name);
    let bytes = std::fs::read(&path).map_err(|err| {
        format!(
            "the EMoR response needs {name}, which could not be read from {} ({err}); set \
             {EMOR_DIR_ENV} to the folder that holds the tables",
            dir.display()
        )
    })?;
    if hex::encode(Sha256::digest(&bytes)) != sha256 {
        return Err(format!(
            "{} is not the published EMoR table",
            path.display()
        ));
    }
    String::from_utf8(bytes).map_err(|err| format!("{}: {err}", path.display()))
}

/// The parsed, validated EMoR tables.
#[derive(Debug)]
pub struct EmorTables {
    /// Response-domain grid (`E = ` section), 1024 points spanning 0..1.
    pub response_grid: Vec<f64>,
    /// Mean forward response `f0` on `response_grid`.
    pub response_mean: Vec<f64>,
    /// 25 forward basis vectors `h(1..25)` on `response_grid`.
    pub response_basis: Vec<Vec<f64>>,
    /// Inverse-domain grid (`B = ` section), 1024 points spanning 0..1.
    pub inverse_grid: Vec<f64>,
    /// Mean inverse response `g0` on `inverse_grid`.
    pub inverse_mean: Vec<f64>,
    /// 25 inverse basis vectors `hinv(1..25)` on `inverse_grid`.
    pub inverse_basis: Vec<Vec<f64>>,
}

/// Parse one published file into its labeled sections. Section format (as
/// published): a header line `name =` (optionally with trailing values)
/// followed by whitespace-separated data lines. A line whose first character
/// is alphabetic starts a new section; everything else appends to the
/// current one. This matches the actual CAVE layout (27 sections × 1024
/// samples, 4 values per line, CRLF) — NOT the "1024 lines × 26 columns"
/// shape sometimes cited.
fn parse_sections(text: &str) -> Result<Vec<(String, Vec<f64>)>, String> {
    let mut sections: Vec<(String, Vec<f64>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let first = line.as_bytes()[0];
        if first.is_ascii_alphabetic() {
            let name_end = line
                .find('=')
                .ok_or_else(|| format!("EMoR section header without '=': {line:?}"))?;
            let name = line[..name_end].trim().to_string();
            if name.is_empty() {
                return Err(format!("EMoR section header with empty name: {line:?}"));
            }
            let mut values = Vec::new();
            let rest = line[name_end + 1..].trim();
            for tok in rest.split_whitespace() {
                let v: f64 = tok
                    .parse()
                    .map_err(|_| format!("EMoR parse error in {name}: {tok:?}"))?;
                values.push(v);
            }
            sections.push((name, values));
        } else {
            let Some((_, values)) = sections.last_mut() else {
                return Err(format!("EMoR data before any section header: {line:?}"));
            };
            for tok in line.split_whitespace() {
                let v: f64 = tok
                    .parse()
                    .map_err(|_| format!("EMoR parse error: {tok:?}"))?;
                values.push(v);
            }
        }
    }
    Ok(sections)
}

fn expect_section(sections: &mut Vec<(String, Vec<f64>)>, name: &str) -> Result<Vec<f64>, String> {
    let idx = sections
        .iter()
        .position(|(n, _)| n == name)
        .ok_or_else(|| format!("EMoR file missing section {name:?}"))?;
    let (_, values) = sections.swap_remove(idx);
    if values.len() != EMOR_SAMPLES {
        return Err(format!(
            "EMoR section {name:?} has {} samples (expected {EMOR_SAMPLES})",
            values.len()
        ));
    }
    Ok(values)
}

/// One parsed model direction: (domain grid, mean curve, 25 basis vectors).
type ParsedModel = (Vec<f64>, Vec<f64>, Vec<Vec<f64>>);

fn parse_tables(text: &str, mean_name: &str, basis_prefix: &str) -> Result<ParsedModel, String> {
    let mut sections = parse_sections(text)?;
    let grid = expect_section(&mut sections, if basis_prefix == "h(" { "E" } else { "B" })?;
    let mean = expect_section(&mut sections, mean_name)?;
    let mut basis = Vec::with_capacity(EMOR_BASIS_COUNT);
    for j in 1..=EMOR_BASIS_COUNT {
        basis.push(expect_section(
            &mut sections,
            &format!("{basis_prefix}{j})"),
        )?);
    }
    if !sections.is_empty() {
        return Err(format!(
            "EMoR file has {} unexpected extra sections (e.g. {:?})",
            sections.len(),
            sections[0].0
        ));
    }
    Ok((grid, mean, basis))
}

fn validate_grid(grid: &[f64], label: &str) -> Result<(), String> {
    if grid.len() != EMOR_SAMPLES {
        return Err(format!("EMoR {label} grid has {} points", grid.len()));
    }
    if grid[0].abs() > 1e-12 || (grid[EMOR_SAMPLES - 1] - 1.0).abs() > 1e-12 {
        return Err(format!("EMoR {label} grid must span 0..1"));
    }
    for w in grid.windows(2) {
        if w[1] <= w[0] {
            return Err(format!("EMoR {label} grid is not strictly monotone"));
        }
    }
    Ok(())
}

fn validate_curve(values: &[f64], label: &str) -> Result<(), String> {
    for (i, w) in values.windows(2).enumerate() {
        if w[1] < w[0] {
            return Err(format!("EMoR {label} not monotone at sample {i}"));
        }
    }
    Ok(())
}

fn load_tables() -> Result<EmorTables, String> {
    let dir = std::env::var_os(EMOR_DIR_ENV).ok_or_else(|| {
        format!(
            "the EMoR response needs the published EMoR tables; set {EMOR_DIR_ENV} to the \
             folder that holds emor.txt and invemor.txt"
        )
    })?;
    let dir = std::path::Path::new(&dir);
    let emor = read_table(dir, "emor.txt", EMOR_SHA256)?;
    let invemor = read_table(dir, "invemor.txt", INVEMOR_SHA256)?;
    let (response_grid, response_mean, response_basis) = parse_tables(&emor, "f0", "h(")?;
    let (inverse_grid, inverse_mean, inverse_basis) = parse_tables(&invemor, "g0", "hinv(")?;

    validate_grid(&response_grid, "response")?;
    validate_grid(&inverse_grid, "inverse")?;
    validate_curve(&response_mean, "f0")?;
    validate_curve(&inverse_mean, "g0")?;
    // NOTE: basis vectors are PCA components oscillating around zero by
    // design — deliberately NOT monotonicity-checked.

    Ok(EmorTables {
        response_grid,
        response_mean,
        response_basis,
        inverse_grid,
        inverse_mean,
        inverse_basis,
    })
}

/// The process-wide EMoR tables, or why they are not available.
pub fn try_tables() -> Result<&'static EmorTables, &'static str> {
    static TABLES: std::sync::OnceLock<Result<EmorTables, String>> = std::sync::OnceLock::new();
    TABLES
        .get_or_init(load_tables)
        .as_ref()
        .map_err(String::as_str)
}

/// The tables for code that runs behind a [`try_tables`] check.
///
/// # Panics
/// When the tables are not available.
pub fn tables() -> &'static EmorTables {
    try_tables().unwrap_or_else(|message| panic!("{message}"))
}

/// Lets a test return early on a machine without the tables.
#[doc(hidden)]
pub fn missing_for_test() -> bool {
    let missing = std::env::var_os(EMOR_DIR_ENV)
        .is_none_or(|dir| !std::path::Path::new(&dir).join("emor.txt").is_file());
    if missing {
        eprintln!("skipped: {EMOR_DIR_ENV} has no EMoR tables");
    }
    missing
}

/// Linear interpolation of `values` on `grid` at `x`, clamping `x` to the
/// grid domain. Deterministic; exact at grid nodes.
fn interp(grid: &[f64], values: &[f64], x: f64) -> f64 {
    debug_assert_eq!(grid.len(), values.len());
    let last = grid.len() - 1;
    let xc = x.clamp(grid[0], grid[last]);
    // Upper-bound binary search; hi stays in 1..len.
    let mut lo = 0usize;
    let mut hi = last;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if grid[mid] <= xc {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t = (xc - grid[lo]) / (grid[hi] - grid[lo]);
    values[lo] * (1.0 - t) + values[hi] * t
}

/// Mean forward response `f0(x)` — measured intensity for scene-linear
/// irradiance `x ∈ [0, 1]` (clamped). Monotone 0→1.
pub fn response_mean(x: f64) -> f64 {
    let t = tables();
    interp(&t.response_grid, &t.response_mean, x)
}

/// Forward basis vector `h(j+1)(x)` (j in 0..25, clamped x). All basis
/// vectors vanish at both endpoints.
pub fn response_basis(x: f64, j: usize) -> f64 {
    let t = tables();
    interp(&t.response_grid, &t.response_basis[j], x)
}

/// Mean inverse response `g0(p)` — scene-linear irradiance for measured
/// intensity `p ∈ [0, 1]` (clamped). Monotone 0→1. Note: the mean of the
/// inverted DoRF curves, not the exact numerical inverse of `response_mean`.
pub fn inverse_mean(p: f64) -> f64 {
    let t = tables();
    interp(&t.inverse_grid, &t.inverse_mean, p)
}

/// Inverse basis vector `hinv(j+1)(p)` (j in 0..25, clamped p). All basis
/// vectors vanish at both endpoints.
pub fn inverse_basis(p: f64, j: usize) -> f64 {
    let t = tables();
    interp(&t.inverse_grid, &t.inverse_basis[j], p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64, what: &str) {
        assert!(
            (a - b).abs() <= tol,
            "{what}: {a} vs {b} (|Δ|={})",
            (a - b).abs()
        );
    }

    #[test]
    fn table_shape_matches_published_files() {
        if missing_for_test() {
            return;
        }
        let t = tables();
        assert_eq!(t.response_grid.len(), EMOR_SAMPLES);
        assert_eq!(t.response_mean.len(), EMOR_SAMPLES);
        assert_eq!(t.response_basis.len(), EMOR_BASIS_COUNT);
        assert_eq!(t.inverse_grid.len(), EMOR_SAMPLES);
        assert_eq!(t.inverse_mean.len(), EMOR_SAMPLES);
        assert_eq!(t.inverse_basis.len(), EMOR_BASIS_COUNT);
        for b in t.response_basis.iter().chain(t.inverse_basis.iter()) {
            assert_eq!(b.len(), EMOR_SAMPLES);
        }
        // Endpoint pins (measured on the published data).
        assert_eq!(t.response_grid[0], 0.0);
        assert_eq!(t.response_grid[EMOR_SAMPLES - 1], 1.0);
        close(t.response_mean[0], 0.0, 0.0, "f0(0)");
        close(t.response_mean[EMOR_SAMPLES - 1], 1.0, 0.0, "f0(1)");
        close(t.inverse_mean[0], 0.0, 0.0, "g0(0)");
        close(t.inverse_mean[EMOR_SAMPLES - 1], 1.0, 0.0, "g0(1)");
    }

    /// Sample values pinned against the published tables (grid node 256 and
    /// 512 of each series; exact digits as printed in the files).
    #[test]
    fn pinned_sample_values() {
        if missing_for_test() {
            return;
        }
        let t = tables();
        // Grid nodes are not exactly k/1023-fractions; evaluate at the stored
        // nodes (interp at an exact node returns the node value exactly).
        let n = EMOR_SAMPLES;
        close(
            response_mean(t.response_grid[256]),
            0.5200108,
            1e-7,
            "f0@256",
        );
        close(
            response_mean(t.response_grid[512]),
            0.7581269,
            1e-7,
            "f0@512",
        );
        close(inverse_mean(t.inverse_grid[256]), 0.1121078, 1e-7, "g0@256");
        close(inverse_mean(t.inverse_grid[512]), 0.2496098, 1e-7, "g0@512");
        close(
            response_basis(t.response_grid[512], 0),
            -0.03714247,
            1e-8,
            "h(1)@512",
        );
        close(
            response_basis(t.response_grid[256], 1),
            -0.01862081,
            1e-8,
            "h(2)@256",
        );
        close(
            inverse_basis(t.inverse_grid[256], 0),
            -0.02277493,
            1e-8,
            "hinv(1)@256",
        );
        close(
            inverse_basis(t.inverse_grid[n / 2], 0),
            -0.03623546,
            1e-8,
            "hinv(1)@512",
        );
        // Off-node interpolation (values cross-checked against an independent
        // Python parse of the vendored files).
        close(response_mean(0.5), 0.75778595, 1e-7, "f0(0.5)");
        close(inverse_mean(0.5), 0.2492811, 1e-7, "g0(0.5)");
        close(response_basis(0.5, 0), -0.037169985, 1e-8, "h(1)(0.5)");
    }

    #[test]
    fn means_are_monotone_and_clamp() {
        if missing_for_test() {
            return;
        }
        // Monotonicity is validated at parse time; re-assert on the accessors
        // over the full grid plus clamped out-of-domain inputs.
        let t = tables();
        for i in 1..EMOR_SAMPLES {
            assert!(response_mean(t.response_grid[i]) >= response_mean(t.response_grid[i - 1]));
            assert!(inverse_mean(t.inverse_grid[i]) >= inverse_mean(t.inverse_grid[i - 1]));
        }
        close(response_mean(-0.5), 0.0, 0.0, "f0 clamp low");
        close(response_mean(1.5), 1.0, 0.0, "f0 clamp high");
        close(inverse_mean(-0.5), 0.0, 0.0, "g0 clamp low");
        close(inverse_mean(1.5), 1.0, 0.0, "g0 clamp high");
        close(response_basis(-1.0, 3), 0.0, 1e-12, "h clamp low");
        close(
            response_basis(2.0, 3),
            response_basis(1.0, 3),
            1e-12,
            "h clamp high",
        );
    }

    /// Basis vectors are endpoint-anchored: every linear combination stays
    /// pinned to 0/1 at the domain ends.
    #[test]
    fn basis_vectors_are_endpoint_anchored() {
        if missing_for_test() {
            return;
        }
        for j in 0..EMOR_BASIS_COUNT {
            close(response_basis(0.0, j), 0.0, 1e-15, "h(0)");
            assert!(
                response_basis(1.0, j).abs() <= 1e-15,
                "h({}) endpin {}",
                j + 1,
                response_basis(1.0, j)
            );
            close(inverse_basis(0.0, j), 0.0, 1e-15, "hinv(0)");
            assert!(
                inverse_basis(1.0, j).abs() <= 1e-15,
                "hinv({}) endpin {}",
                j + 1,
                inverse_basis(1.0, j)
            );
        }
    }

    /// Published model property (as published): the
    /// inverse mean is the mean of the inverted DoRF curves, not the exact
    /// numerical inverse of f0. The round trip must therefore stay within
    /// the measured published deviation (max ≈0.0572), exact at the
    /// endpoints only.
    #[test]
    fn mean_roundtrip_within_published_model_deviation() {
        if missing_for_test() {
            return;
        }
        let t = tables();
        let mut max_err = 0.0f64;
        for i in 0..EMOR_SAMPLES {
            let x = t.response_grid[i];
            let err = (inverse_mean(response_mean(x)) - x).abs();
            max_err = max_err.max(err);
        }
        assert!(
            max_err <= 0.058,
            "g0(f0(x)) round-trip deviation {max_err} exceeds the published model gap"
        );
        // Endpoints are exact.
        close(inverse_mean(response_mean(0.0)), 0.0, 1e-12, "roundtrip 0");
        close(inverse_mean(response_mean(1.0)), 1.0, 1e-12, "roundtrip 1");
    }

    /// A combined inverse curve g0 + Σ c_j·hinv_j stays within [0,1] bounds
    /// for moderate coefficients (the shape the photometric fitter uses).
    #[test]
    fn combined_inverse_curve_stays_bounded_for_moderate_coeffs() {
        if missing_for_test() {
            return;
        }
        let t = tables();
        let coeffs = [0.5, -0.5, 0.25];
        for i in 0..EMOR_SAMPLES {
            let p = t.inverse_grid[i];
            let mut g = inverse_mean(p);
            for (j, &c) in coeffs.iter().enumerate() {
                g += c * inverse_basis(p, j);
            }
            assert!(
                (-0.2..=1.2).contains(&g),
                "combined inverse curve out of bounds at p={p}: {g}"
            );
        }
    }
}
