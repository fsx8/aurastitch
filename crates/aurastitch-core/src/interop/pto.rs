use std::collections::BTreeMap;

use anyhow::Context as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PtoParseOptions {
    /// When true, reject any unsupported line kinds or tokens.
    pub strict: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PtoValue {
    Number(f64),
    String(String),
    /// Hugin linked-parameter back-reference (`=N`: same value as image N).
    /// Parsed so real multi-image Hugin lines do not abort the parser;
    /// numeric accessors report None (the reference is not resolved).
    Link(i64),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PtoPanorama {
    pub projection_f: Option<i32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub hfov_deg: Option<f64>,
    pub extras: BTreeMap<String, PtoValue>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PtoImage {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub projection_f: Option<i32>,
    pub hfov_deg: Option<f64>,
    pub yaw_deg: Option<f64>,
    pub pitch_deg: Option<f64>,
    pub roll_deg: Option<f64>,
    pub filename: Option<String>,
    pub extras: BTreeMap<String, PtoValue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PtoControlPoint {
    pub image_i: u32,
    pub image_j: u32,
    pub x_i: f64,
    pub y_i: f64,
    pub x_j: f64,
    pub y_j: f64,
    pub t: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PtoDocument {
    pub panorama: PtoPanorama,
    pub images: Vec<PtoImage>,
    pub control_points: Vec<PtoControlPoint>,
    pub comments: Vec<String>,
}

fn parse_quoted(s: &str) -> anyhow::Result<(String, &str)> {
    // s starts with a quote. Panotools/Hugin quoted values are RAW text up to
    // the next `"` — backslash has no escape meaning there, so Windows paths
    // like `n"C:\Pano\IMG_01.JPG"` must keep their separators verbatim.
    let mut out = String::new();
    if !s.starts_with('"') {
        anyhow::bail!("expected quoted string");
    }
    for (off, ch) in s[1..].char_indices() {
        let idx = 1 + off;
        match ch {
            '"' => return Ok((out, &s[(idx + 1)..])),
            _ => out.push(ch),
        }
    }
    anyhow::bail!("unterminated quoted string")
}

fn take_key(s: &str) -> (&str, &str) {
    let mut i = 0usize;
    for (idx, ch) in s.char_indices() {
        if ch.is_ascii_alphabetic() {
            i = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    (&s[..i], &s[i..])
}

fn parse_tokens(rest: &str, strict: bool) -> anyhow::Result<Vec<(String, PtoValue)>> {
    let mut out = Vec::new();
    let mut s = rest.trim();
    while !s.is_empty() {
        // skip whitespace
        let ws = s.find(|c: char| !c.is_whitespace()).unwrap_or(s.len());
        s = &s[ws..];
        if s.is_empty() {
            break;
        }

        let (k, after_k) = take_key(s);
        if k.is_empty() {
            // Unrecognized token start.
            if strict {
                anyhow::bail!("unsupported token encoding near: {s:?}");
            }
            break;
        }
        s = after_k;

        if s.starts_with('"') {
            let (v, after) = parse_quoted(s)?;
            out.push((k.to_string(), PtoValue::String(v)));
            s = after;
            continue;
        }

        // numeric: read until whitespace
        let end = s.find(|c: char| c.is_whitespace()).unwrap_or(s.len());
        let num_str = &s[..end];
        if let Some(linked) = num_str.strip_prefix('=') {
            // Hugin linked-parameter back-reference: keep it losslessly.
            let n: i64 = linked
                .parse()
                .map_err(|_| anyhow::anyhow!("malformed linked-parameter value '{num_str}'"))?;
            out.push((k.to_string(), PtoValue::Link(n)));
            s = &s[end..];
            continue;
        }
        let v: f64 = num_str.parse()?;
        out.push((k.to_string(), PtoValue::Number(v)));
        s = &s[end..];
    }
    Ok(out)
}

/// Strictly supported line kinds (`#` = comment), exposed as the single
/// source of truth for the compatibility-matrix cross-pin
/// (`crates/aurastitch-cli` compat_matrix).
pub const SUPPORTED_PANOTOOLS_LINE_KINDS: &[char] = &['p', 'i', 'c', '#'];
/// Strictly supported token subsets per line kind, exposed for the same
/// cross-pin: the parser and the published matrix must not drift apart.
pub const SUPPORTED_PANOTOOLS_P_TOKENS: &[&str] = &["w", "h", "f", "v"];
pub const SUPPORTED_PANOTOOLS_I_TOKENS: &[&str] = &["w", "h", "f", "v", "y", "p", "r", "n"];
pub const SUPPORTED_PANOTOOLS_C_TOKENS: &[&str] = &["n", "N", "x", "y", "X", "Y", "t"];

fn is_supported_key(kind: char, key: &str) -> bool {
    let tokens: &[&str] = match kind {
        'p' => SUPPORTED_PANOTOOLS_P_TOKENS,
        'i' => SUPPORTED_PANOTOOLS_I_TOKENS,
        'c' => SUPPORTED_PANOTOOLS_C_TOKENS,
        _ => &[],
    };
    tokens.contains(&key)
}

fn require_supported_subset(
    kind: char,
    line_no: usize,
    kv: &BTreeMap<String, PtoValue>,
) -> anyhow::Result<()> {
    for k in kv.keys() {
        if !is_supported_key(kind, k) {
            anyhow::bail!(
                "unsupported PTO token '{k}' on line {line_no} for '{kind}' line (supported subset only)"
            );
        }
    }

    match kind {
        'p' => {
            for k in ["w", "h", "f", "v"] {
                if !kv.contains_key(k) {
                    anyhow::bail!(
                        "unsupported PTO panorama line on line {line_no}: missing required token '{k}'"
                    );
                }
            }
        }
        'i' => {
            if !kv.contains_key("n") {
                anyhow::bail!(
                    "unsupported PTO image line on line {line_no}: missing required token 'n' (filename)"
                );
            }
        }
        'c' => {
            for k in ["n", "N", "x", "y", "X", "Y"] {
                if !kv.contains_key(k) {
                    anyhow::bail!(
                        "unsupported PTO control point line on line {line_no}: missing required token '{k}'"
                    );
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn get_num(map: &BTreeMap<String, PtoValue>, key: &str) -> Option<f64> {
    map.get(key).and_then(|v| match v {
        PtoValue::Number(x) => Some(*x),
        _ => None,
    })
}

fn get_str(map: &BTreeMap<String, PtoValue>, key: &str) -> Option<String> {
    map.get(key).and_then(|v| match v {
        PtoValue::String(s) => Some(s.clone()),
        _ => None,
    })
}

pub fn parse_pto_with_options(s: &str, opts: PtoParseOptions) -> anyhow::Result<PtoDocument> {
    let mut doc = PtoDocument::default();

    for (line_idx, raw) in s.lines().enumerate() {
        let line_no = line_idx + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            doc.comments.push(line.to_string());
            continue;
        }

        let kind = line
            .chars()
            .next()
            .ok_or_else(|| anyhow::anyhow!("empty line"))?;

        // '#' comment lines are handled above, so only p/i/c can reach this
        // check; the shared const keeps it pinned to the compat matrix.
        if opts.strict && !SUPPORTED_PANOTOOLS_LINE_KINDS.contains(&kind) {
            anyhow::bail!(
                "unsupported PTO line kind '{kind}' on line {line_no} (supported subset: p/i/c/#)"
            );
        }
        // Char-boundary safe: a multi-byte first character (e.g. a BOM left
        // by an editor) must not panic the non-strict parser.
        let first_len = line.chars().next().map_or(0, char::len_utf8);
        let rest = line[first_len..].trim();
        let tokens = parse_tokens(rest, opts.strict)
            .with_context(|| format!("parse PTO tokens on line {line_no}"))?;
        let mut kv: BTreeMap<String, PtoValue> = BTreeMap::new();
        for (k, v) in tokens {
            kv.insert(k, v);
        }

        if opts.strict && matches!(kind, 'p' | 'i' | 'c') {
            require_supported_subset(kind, line_no, &kv)?;
        }

        match kind {
            'p' => {
                doc.panorama.extras.extend(kv.clone());
                doc.panorama.projection_f = get_num(&kv, "f").map(|v| v.round() as i32);
                doc.panorama.width = get_num(&kv, "w").map(|v| v.round() as u32);
                doc.panorama.height = get_num(&kv, "h").map(|v| v.round() as u32);
                doc.panorama.hfov_deg = get_num(&kv, "v");
            }
            'i' => {
                let img = PtoImage {
                    extras: kv.clone(),
                    projection_f: get_num(&kv, "f").map(|v| v.round() as i32),
                    width: get_num(&kv, "w").map(|v| v.round() as u32),
                    height: get_num(&kv, "h").map(|v| v.round() as u32),
                    hfov_deg: get_num(&kv, "v"),
                    roll_deg: get_num(&kv, "r"),
                    pitch_deg: get_num(&kv, "p"),
                    yaw_deg: get_num(&kv, "y"),
                    filename: get_str(&kv, "n"),
                };
                doc.images.push(img);
            }
            'c' => {
                // Control point line uses specific keys.
                let image_i = get_num(&kv, "n")
                    .ok_or_else(|| anyhow::anyhow!("control point missing n"))?
                    .round() as u32;
                let image_j = get_num(&kv, "N")
                    .ok_or_else(|| anyhow::anyhow!("control point missing N"))?
                    .round() as u32;
                let x_i = get_num(&kv, "x").ok_or_else(|| anyhow::anyhow!("cp missing x"))?;
                let y_i = get_num(&kv, "y").ok_or_else(|| anyhow::anyhow!("cp missing y"))?;
                let x_j = get_num(&kv, "X").ok_or_else(|| anyhow::anyhow!("cp missing X"))?;
                let y_j = get_num(&kv, "Y").ok_or_else(|| anyhow::anyhow!("cp missing Y"))?;
                let t = get_num(&kv, "t").map(|v| v.round() as i32);
                doc.control_points.push(PtoControlPoint {
                    image_i,
                    image_j,
                    x_i,
                    y_i,
                    x_j,
                    y_j,
                    t,
                });
            }
            _ => {
                // Ignore other lines in non-strict mode.
            }
        }
    }

    Ok(doc)
}

pub fn parse_pto(s: &str) -> anyhow::Result<PtoDocument> {
    parse_pto_with_options(s, PtoParseOptions { strict: true })
}

fn fmt_f64(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn fmt_value(v: &PtoValue) -> String {
    match v {
        PtoValue::Number(x) => fmt_f64(*x),
        PtoValue::Link(n) => format!("={n}"),
        PtoValue::String(s) => {
            // Backslashes are emitted verbatim (Hugin/PTGui quote nothing, and
            // doubling them breaks Windows path consumers). A literal `"` has
            // no representation inside a quoted value, so it is replaced with
            // an apostrophe — documented lossy, vanishingly rare in paths.
            format!("\"{}\"", s.replace('"', "'"))
        }
    }
}

pub fn write_pto(doc: &PtoDocument) -> String {
    let mut out = String::new();
    for c in &doc.comments {
        out.push_str(c);
        out.push('\n');
    }

    if !doc.panorama.extras.is_empty() {
        out.push('p');
        // Emit common tokens in a conventional order first.
        for k in ["w", "h", "f", "v"] {
            if let Some(v) = doc.panorama.extras.get(k) {
                out.push(' ');
                out.push_str(k);
                out.push_str(&fmt_value(v));
            }
        }
        for (k, v) in &doc.panorama.extras {
            if k == "w" || k == "h" || k == "f" || k == "v" {
                continue;
            }
            out.push(' ');
            out.push_str(k);
            out.push_str(&fmt_value(v));
        }
        out.push('\n');
    }

    for img in &doc.images {
        out.push('i');
        // Conventional camera ordering.
        for k in ["w", "h", "f", "v", "y", "p", "r", "n"] {
            if let Some(v) = img.extras.get(k) {
                out.push(' ');
                out.push_str(k);
                out.push_str(&fmt_value(v));
            }
        }
        for (k, v) in &img.extras {
            if matches!(k.as_str(), "w" | "h" | "f" | "v" | "y" | "p" | "r" | "n") {
                continue;
            }
            out.push(' ');
            out.push_str(k);
            out.push_str(&fmt_value(v));
        }
        out.push('\n');
    }

    for cp in &doc.control_points {
        out.push_str(&format!(
            "c n{} N{} x{} y{} X{} Y{}",
            cp.image_i,
            cp.image_j,
            fmt_f64(cp.x_i),
            fmt_f64(cp.y_i),
            fmt_f64(cp.x_j),
            fmt_f64(cp.y_j)
        ));
        if let Some(t) = cp.t {
            out.push_str(&format!(" t{}", t));
        }
        out.push('\n');
    }
    out
}

/// `.pts` is treated as the same strict, subset-compatible line format as `.pto`.
pub fn write_pts(doc: &PtoDocument) -> String {
    write_pto(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_pto_parses_and_roundtrips_supported_subset() {
        let s = include_str!("../../tests/fixtures/pto/minimal.pto");
        let doc = parse_pto(s).unwrap();
        assert_eq!(doc.images.len(), 2);
        assert_eq!(doc.control_points.len(), 1);
        assert_eq!(doc.panorama.width, Some(4000));
        assert_eq!(doc.panorama.height, Some(2000));

        let out = write_pto(&doc);
        let doc2 = parse_pto(&out).unwrap();
        assert_eq!(doc2.images.len(), doc.images.len());
        assert_eq!(doc2.control_points, doc.control_points);
        assert_eq!(doc2.panorama.width, doc.panorama.width);
    }

    #[test]
    fn strict_parser_rejects_unknown_line_kinds() {
        let s = "p w10 h10 f2 v360\nq something\n";
        let err = parse_pto_with_options(s, PtoParseOptions { strict: true }).unwrap_err();
        assert!(err.to_string().contains("unsupported PTO line kind"));
    }

    /// Quoted values are RAW text: backslashes must survive parsing and be
    /// written back verbatim (Hugin/PTGui never escape them; the previous
    /// backslash-escaping broke Windows paths in both directions).
    #[test]
    fn windows_paths_roundtrip_through_quoted_values() {
        let s = "i w100 h50 f0 n\"C:\\Pano\\IMG_01.JPG\"\n";
        let doc = parse_pto_with_options(s, PtoParseOptions { strict: false }).unwrap();
        assert_eq!(doc.images.len(), 1);
        let doc = parse_pto(s.replace("f0", "f2").as_str()).unwrap();
        let name = doc.images[0].filename.as_deref().unwrap_or("");
        assert_eq!(
            name, "C:\\Pano\\IMG_01.JPG",
            "backslashes must survive parsing"
        );
        let written = write_pto(&doc);
        assert!(
            written.contains("n\"C:\\Pano\\IMG_01.JPG\""),
            "written output must keep single backslashes, got: {written}"
        );
        let reparsed = parse_pto(&written).unwrap();
        assert_eq!(
            reparsed.images[0].filename.as_deref(),
            Some("C:\\Pano\\IMG_01.JPG")
        );
    }

    /// Hugin linked-parameter back-references (`=N`) parse losslessly instead
    /// of aborting the numeric parse; numeric accessors report None.
    #[test]
    fn linked_parameter_references_parse_losslessly() {
        let s = "i w100 h50 f2 y=0 p=0 r=0 n\"a.jpg\"\n";
        let doc = parse_pto_with_options(s, PtoParseOptions { strict: false }).unwrap();
        assert_eq!(doc.images.len(), 1);
        // The raw `=0` text must survive a write so Hugin sees it back.
        let written = write_pto(&doc);
        assert!(
            written.contains("=0"),
            "linked reference must be written back, got: {written}"
        );
        let reparsed = parse_pto(&written).unwrap();
        assert_eq!(reparsed.images.len(), 1);
    }

    /// A multi-byte first character (e.g. a UTF-8 BOM remnant) must not panic
    /// the non-strict parser (byte-slicing used to cut inside a char). The
    /// malformed line surfaces as a regular parse Err, not a crash.
    #[test]
    fn non_strict_parser_handles_multibyte_first_character() {
        let s = "λ i w100 h50 f2 n\"a.jpg\"\n";
        // The contract is "no panic": Err is fine, Ok is fine.
        let _ = parse_pto_with_options(s, PtoParseOptions { strict: false });
        // And a well-formed document still parses.
        let doc = parse_pto_with_options(
            "p w100 h50 f2 v100\ni w100 h50 f2 n\"a.jpg\"\n",
            PtoParseOptions { strict: false },
        )
        .unwrap();
        assert_eq!(doc.images.len(), 1);
    }

    #[test]
    fn strict_parser_rejects_unknown_tokens() {
        let s = "p w10 h10 f2 v360 z1\n";
        let err = parse_pto_with_options(s, PtoParseOptions { strict: true }).unwrap_err();
        assert!(err.to_string().contains("unsupported PTO token"));
    }

    #[test]
    fn strict_parser_requires_required_tokens() {
        let s = "p w10 h10 f2\n";
        let err = parse_pto_with_options(s, PtoParseOptions { strict: true }).unwrap_err();
        assert!(err.to_string().contains("missing required token"));
    }

    #[test]
    fn write_pts_is_alias_of_write_pto() {
        let s = include_str!("../../tests/fixtures/pto/minimal.pto");
        let doc = parse_pto(s).unwrap();
        assert_eq!(write_pts(&doc), write_pto(&doc));
    }

    #[test]
    fn golden_pts_parses_supported_subset() {
        let s = include_str!("../../tests/fixtures/pto/minimal.pts");
        let doc = parse_pto(s).unwrap();
        assert_eq!(doc.images.len(), 2);
        assert_eq!(doc.control_points.len(), 1);
        assert_eq!(doc.panorama.width, Some(4000));
    }
}
