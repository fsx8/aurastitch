use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputPixelKind {
    Ldr,
    Hdr,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutputProfileDecision {
    pub requested: String,
    pub resolved: String,
    pub reason: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

pub fn supported_output_profiles() -> &'static [&'static str] {
    &[
        "srgb",
        "linear",
        "display_p3",
        "linear_display_p3",
        "rec2020",
        "linear_rec2020",
        "aces_cg",
        "aces2065_1",
        "auto",
    ]
}

fn canonicalize_profile_id(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('-', "_")
}

fn is_linear_profile(id: &str) -> bool {
    matches!(
        id,
        "linear"
            | "linear_srgb"
            | "linear_bt709"
            | "linear_display_p3"
            | "linear_rec2020"
            // The ACES encodings are scene-linear by definition.
            | "aces_cg"
            | "aces2065_1"
    )
}

fn is_known_profile(id: &str) -> bool {
    supported_output_profiles().contains(&id)
}

fn canonicalize_format(s: &str) -> String {
    let raw = s.trim().to_ascii_lowercase();
    match raw.as_str() {
        "jpg" => "jpeg".to_string(),
        "tif" => "tiff16".to_string(),
        "tiff" => "tiff16".to_string(),
        "tiff32" => "tiff32f".to_string(),
        other => other.to_string(),
    }
}

fn default_auto_profile_for(kind: OutputPixelKind, format: &str) -> (String, String) {
    // Keep defaults conservative. "auto" is only used when explicitly requested.
    //
    // For LDR, prioritize broad compatibility for JPEG; for PNG/TIFF16, choose a wider gamut
    // profile that is still commonly supported.
    // For HDR (float), use wide-gamut linear to preserve intent without clipping.
    let fmt = canonicalize_format(format);
    match kind {
        OutputPixelKind::Hdr => (
            "linear_rec2020".to_string(),
            "HDR output uses a wide-gamut linear profile (linear_rec2020)".to_string(),
        ),
        OutputPixelKind::Ldr => match fmt.as_str() {
            "jpeg" => (
                "srgb".to_string(),
                "JPEG auto defaults to sRGB for compatibility".to_string(),
            ),
            "png" | "tiff16" => (
                "display_p3".to_string(),
                "Auto picks Display P3 (sRGB transfer) for wide-gamut LDR".to_string(),
            ),
            // Unknown/other: stay conservative.
            _ => (
                "srgb".to_string(),
                "Auto defaults to sRGB for compatibility".to_string(),
            ),
        },
    }
}

fn is_profile_compatible_with_kind(profile: &str, kind: OutputPixelKind) -> bool {
    match kind {
        OutputPixelKind::Hdr => is_linear_profile(profile),
        OutputPixelKind::Ldr => true,
    }
}

pub fn resolve_output_profile(
    requested_profile: &str,
    format: &str,
    kind: OutputPixelKind,
) -> OutputProfileDecision {
    let req = canonicalize_profile_id(requested_profile);
    let fmt = canonicalize_format(format);
    let mut warnings = Vec::new();

    let (resolved, reason) = if req.is_empty() || req == "auto" {
        default_auto_profile_for(kind, &fmt)
    } else if !is_known_profile(req.as_str()) {
        warnings.push(format!(
            "unsupported output profile '{req}'; falling back to auto"
        ));
        default_auto_profile_for(kind, &fmt)
    } else if !is_profile_compatible_with_kind(req.as_str(), kind) {
        warnings.push(format!(
            "output profile '{req}' is incompatible with {kind:?} exports; using auto"
        ));
        default_auto_profile_for(kind, &fmt)
    } else {
        (req.clone(), format!("User-selected output profile '{req}'"))
    };

    // One last normalization pass (treat legacy synonyms).
    let resolved = canonicalize_profile_id(&resolved);
    let resolved = match resolved.as_str() {
        "linear_srgb" | "linear_bt709" => "linear".to_string(),
        other => other.to_string(),
    };

    if !is_known_profile(resolved.as_str()) {
        // Should never happen.
        warnings.push(format!(
            "internal: resolved profile '{resolved}' not in supported set; forcing srgb"
        ));
        return OutputProfileDecision {
            requested: req,
            resolved: "srgb".to_string(),
            reason: "Internal fallback".to_string(),
            warnings,
        };
    }
    if !is_profile_compatible_with_kind(resolved.as_str(), kind) {
        warnings.push(format!(
            "internal: resolved profile '{resolved}' is incompatible with {kind:?}; forcing linear"
        ));
        return OutputProfileDecision {
            requested: req,
            resolved: "linear".to_string(),
            reason: "Internal fallback".to_string(),
            warnings,
        };
    }

    OutputProfileDecision {
        requested: req,
        resolved,
        reason,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_policy_is_deterministic_and_format_sensitive() {
        let a = resolve_output_profile("auto", "jpg", OutputPixelKind::Ldr);
        assert_eq!(a.resolved, "srgb");
        let b = resolve_output_profile("auto", "png", OutputPixelKind::Ldr);
        assert_eq!(b.resolved, "display_p3");
        let c = resolve_output_profile("auto", "exr", OutputPixelKind::Hdr);
        assert_eq!(c.resolved, "linear_rec2020");
    }

    #[test]
    fn hdr_rejects_nonlinear_profiles() {
        let d = resolve_output_profile("srgb", "exr", OutputPixelKind::Hdr);
        assert_eq!(d.resolved, "linear_rec2020");
        assert!(!d.warnings.is_empty());
    }

    #[test]
    fn explicit_profile_wins_when_compatible() {
        let d = resolve_output_profile("display_p3", "png", OutputPixelKind::Ldr);
        assert_eq!(d.resolved, "display_p3");
        assert!(d.warnings.is_empty());
    }

    #[test]
    fn aces_profiles_are_supported_linear_hdr_profiles() {
        // Both ACES ids resolve unchanged for HDR exports (scene-linear ->
        // HDR-appropriate, mirroring linear_rec2020).
        let cg = resolve_output_profile("aces_cg", "exr", OutputPixelKind::Hdr);
        assert_eq!(cg.resolved, "aces_cg");
        assert!(cg.warnings.is_empty());
        let ap0 = resolve_output_profile("aces2065-1", "exr", OutputPixelKind::Hdr);
        assert_eq!(ap0.resolved, "aces2065_1");
        assert!(ap0.warnings.is_empty());

        // Auto policy is untouched: HDR auto still prefers linear_rec2020.
        let auto = resolve_output_profile("auto", "exr", OutputPixelKind::Hdr);
        assert_eq!(auto.resolved, "linear_rec2020");
    }
}
