use std::collections::BTreeMap;
use std::path::Path;

use crate::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcioConfigInfo {
    /// display -> views
    pub displays: BTreeMap<String, Vec<String>>,
}

impl OcioConfigInfo {
    pub fn empty() -> Self {
        Self {
            displays: BTreeMap::new(),
        }
    }
}

/// Very small, best-effort parser for OCIO v2 YAML configs.
///
/// We only need display/view names for UI and basic validation. We intentionally do not attempt
/// to evaluate arbitrary OCIO transforms here.
pub fn parse_displays_and_views_from_ocio_yaml(text: &str) -> OcioConfigInfo {
    let mut out = OcioConfigInfo::empty();

    // Find the `displays:` block and parse YAML-ish indentation.
    let mut in_displays = false;
    let mut current_display: Option<String> = None;

    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let trimmed = line.trim_start();
        let indent = line.len().saturating_sub(trimmed.len());

        if !in_displays {
            if trimmed == "displays:" {
                in_displays = true;
                current_display = None;
            }
            continue;
        }

        // End of displays block when we return to top-level keys.
        if indent == 0 && !trimmed.starts_with('#') && trimmed.ends_with(':') {
            break;
        }

        // Display names look like: "  sRGB:" (indent 2, ends with ':', not '-').
        if indent == 2 && trimmed.ends_with(':') && !trimmed.starts_with('-') {
            let name = strip_quotes(trimmed.trim_end_matches(':').trim());
            if !name.is_empty() {
                current_display = Some(name.to_string());
                out.displays.entry(name.to_string()).or_default();
            }
            continue;
        }

        // View entries often look like:
        //   - !<View> {name: ACES 1.0 SDR-video, colorspace: Output - sRGB}
        // Extract `name:` from the inline mapping.
        // View entries often look like:
        //   - !<View> {name: ACES 1.0 SDR-video, colorspace: Output - sRGB}
        // or:
        //   - {name: "ACES 1.0 SDR-video", colorspace: Output - sRGB}
        if (trimmed.contains("!<View>") || trimmed.trim_start().starts_with('-'))
            && trimmed.contains("name:")
        {
            let Some(disp) = current_display.as_ref() else {
                continue;
            };
            if let Some(name) = extract_inline_mapping_value(trimmed, "name") {
                let views = out.displays.entry(disp.clone()).or_default();
                if !views.iter().any(|v| v == &name) {
                    views.push(name);
                }
            }
        }
    }

    out
}

fn extract_inline_mapping_value(s: &str, key: &str) -> Option<String> {
    // Best-effort parse for inline YAML mapping inside `{ ... }`.
    // Not a general parser; good enough for OCIO view lines.
    let key_pat = format!("{key}:");
    let idx = s.find(&key_pat)?;
    let mut rest = &s[idx + key_pat.len()..];
    rest = rest.trim_start();
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    let val = strip_quotes(rest[..end].trim());
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn strip_quotes(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2 {
        let b = s.as_bytes();
        if (b[0] == b'\'' && b[s.len() - 1] == b'\'') || (b[0] == b'"' && b[s.len() - 1] == b'"') {
            return &s[1..(s.len() - 1)];
        }
    }
    s
}

pub fn load_ocio_config_info(path: &Path) -> anyhow::Result<OcioConfigInfo> {
    let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
        .map_err(|e| anyhow::anyhow!("read OCIO config {}: {e}", path.display()))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| anyhow::anyhow!("OCIO config is not UTF-8 {}: {e}", path.display()))?;
    Ok(parse_displays_and_views_from_ocio_yaml(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_displays_and_views_block() {
        let cfg = r#"
ocio_profile_version: 2

displays:
  sRGB:
    - !<View> {name: Unmanaged, colorspace: Output - sRGB}
    - !<View> {name: ACES 1.0 SDR-video, colorspace: Output - sRGB}
  Rec.709:
    - !<View> {name: Raw, colorspace: Output - Rec.709}

roles:
  default: Output - sRGB
"#;
        let info = parse_displays_and_views_from_ocio_yaml(cfg);
        assert!(info.displays.contains_key("sRGB"));
        assert!(info.displays.contains_key("Rec.709"));
        assert!(info.displays["sRGB"].contains(&"Unmanaged".to_string()));
        assert!(info.displays["sRGB"].contains(&"ACES 1.0 SDR-video".to_string()));
        assert!(info.displays["Rec.709"].contains(&"Raw".to_string()));
    }

    #[test]
    fn parses_quoted_names_and_non_view_tag_lines() {
        let cfg = r#"
displays:
  "sRGB":
    - {name: "ACES 1.0 SDR-video", colorspace: Output - sRGB}
    - {name: 'Unmanaged', colorspace: Output - sRGB}
"#;
        let info = parse_displays_and_views_from_ocio_yaml(cfg);
        assert!(info.displays.contains_key("sRGB"));
        assert!(info.displays["sRGB"].contains(&"ACES 1.0 SDR-video".to_string()));
        assert!(info.displays["sRGB"].contains(&"Unmanaged".to_string()));
    }

    #[test]
    fn ignores_view_lines_outside_displays() {
        let cfg = r#"
roles:
  default: Output - sRGB
  - !<View> {name: ACES 1.0 SDR-video, colorspace: Output - sRGB}
"#;
        let info = parse_displays_and_views_from_ocio_yaml(cfg);
        assert!(info.displays.is_empty());
    }
}
