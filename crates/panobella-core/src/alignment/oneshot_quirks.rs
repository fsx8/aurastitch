//! Per-rig quirk table for one-shot 360 / dual-fisheye rigs.
//!
//! Some one-shot 360 rigs write orientation metadata that needs a per-model
//! workaround on import. This module is a static table keyed on EXIF make/model
//! that maps a recognized rig to its known quirks, plus the single place where
//! quirks are folded into
//! [`crate::alignment::dual_fisheye::DualFisheyeParams`].
//!
//! Rules of the table:
//! - Entries exist only for rigs whose quirks are sourced confidently
//!   (vendor/version-history documentation). An unrecognized rig (or absent
//!   EXIF make/model) resolves to `None` = no quirk applied.
//! - Every entry carries a `provenance` string naming where the quirk is
//!   documented from; the ingest flows log it when a quirk is applied.
//! - The table never guesses: model matching is a lowercase `contains` check
//!   on the EXIF model string against the entry's `model_match` tokens, gated
//!   on the EXIF make string containing `make_match`.

use crate::alignment::dual_fisheye::DualFisheyeParams;

/// Known import quirks for one 360-camera rig.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OneShotRigQuirks {
    /// Stable identifier (used in logs/diagnostics).
    pub rig_id: &'static str,
    /// Human-readable rig name.
    pub display_name: &'static str,
    /// The EXIF make string must contain this token (lowercase) for the
    /// entry to match.
    pub make_match: &'static str,
    /// The EXIF model string must contain at least one of these tokens
    /// (lowercase) for the entry to match.
    pub model_match: &'static [&'static str],
    /// On import the *second* fisheye eye is placed at the
    /// center of the panorama (back eye yaw 0, front eye yaw 180), matching
    /// the vendor's own stitcher orientation.
    pub second_eye_centered: bool,
    /// The rig embeds incorrect orientation metadata that
    /// rotates imported images 180 degrees; the workaround rotates both eyes
    /// back on import. `0` = no rotation fix.
    pub metadata_rotation_fix_deg: u16,
    /// Where this quirk is documented from (evidence string).
    pub provenance: &'static str,
}

/// The quirk table. Ordered; the first matching entry wins (no entry
/// currently overlaps, but the scan is deterministic either way).
pub const KNOWN_RIG_QUIRKS: &[OneShotRigQuirks] = &[
    OneShotRigQuirks {
        rig_id: "insta360_x3_x4_x5",
        display_name: "Insta360 X3/X4/X5",
        make_match: "insta360",
        model_match: &["x3", "x4", "x5"],
        second_eye_centered: true,
        metadata_rotation_fix_deg: 0,
        provenance: "PTGui version history 13.3 (2025-08-27): Insta360 X3/X4/X5 images are imported with the second fisheye image in the center of the panorama, matching the orientation in Insta360 Studio",
    },
    OneShotRigQuirks {
        rig_id: "dji_osmo_pocket_3",
        display_name: "DJI Osmo Pocket 3",
        make_match: "dji",
        model_match: &["pocket 3", "pocket3"],
        second_eye_centered: false,
        metadata_rotation_fix_deg: 180,
        provenance: "PTGui version history 13.10 (2026-08-31): DJI Pocket 3 embeds incorrect metadata that rotated imported images 180 degrees; the workaround rotates them back",
    },
];

/// Resolve the quirks for an EXIF-identified rig. `None` = unrecognized rig
/// (or absent make/model) = no quirk applied.
pub fn quirks_for_rig(
    make: Option<&str>,
    model: Option<&str>,
) -> Option<&'static OneShotRigQuirks> {
    let make = make?.trim().to_ascii_lowercase();
    if make.is_empty() {
        return None;
    }
    let model = model.unwrap_or_default().trim().to_ascii_lowercase();
    KNOWN_RIG_QUIRKS.iter().find(|quirks| {
        make.contains(quirks.make_match)
            && quirks.model_match.iter().any(|token| model.contains(token))
    })
}

/// Fold a rig's quirks into dual-fisheye import params, deterministically.
///
/// Yaw placement: `second_eye_centered` swaps the default eye yaws so the
/// second (back) eye lands at the panorama center (front = 180, back = 0).
/// Rotation fix: `metadata_rotation_fix_deg == 180` sets
/// [`DualFisheyeParams::rotate_180`], which rotates both extracted eyes by
/// 180 degrees after the split.
pub fn apply_quirks_to_dual_fisheye_params(
    params: &mut DualFisheyeParams,
    quirks: &OneShotRigQuirks,
) {
    if quirks.second_eye_centered {
        params.front_yaw_offset_deg = 180.0;
        params.back_yaw_offset_deg = 0.0;
    }
    if quirks.metadata_rotation_fix_deg == 180 {
        params.rotate_180 = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrecognized_or_absent_rig_yields_no_quirks() {
        assert!(quirks_for_rig(None, None).is_none());
        assert!(quirks_for_rig(None, Some("X4")).is_none());
        assert!(quirks_for_rig(Some("Insta360"), None).is_none());
        // Absent = no quirk: models not covered by the table must not match.
        assert!(quirks_for_rig(Some("Insta360"), Some("ONE X2")).is_none());
        assert!(quirks_for_rig(Some("Insta360"), Some("X6")).is_none());
        assert!(quirks_for_rig(Some("Ricoh"), Some("Theta")).is_none());
        assert!(quirks_for_rig(Some("GoPro"), Some("MAX")).is_none());
        assert!(quirks_for_rig(Some("DJI"), Some("Mavic 4 Pro")).is_none());
    }

    #[test]
    fn insta360_x3_x4_x5_match_with_second_eye_centered() {
        for model in ["X3", "X4", "Insta360 X5", "x4 air"] {
            let quirks = quirks_for_rig(Some("Insta360"), Some(model))
                .expect("X3/X4/X5 must match the table");
            assert_eq!(quirks.rig_id, "insta360_x3_x4_x5");
            assert!(quirks.second_eye_centered);
            assert_eq!(quirks.metadata_rotation_fix_deg, 0);
            assert!(quirks.provenance.contains("13.3"));
        }
    }

    #[test]
    fn dji_pocket_3_matches_with_rotation_fix() {
        for model in ["Osmo Pocket 3", "Pocket3"] {
            let quirks =
                quirks_for_rig(Some("DJI"), Some(model)).expect("Pocket 3 must match the table");
            assert_eq!(quirks.rig_id, "dji_osmo_pocket_3");
            assert!(!quirks.second_eye_centered);
            assert_eq!(quirks.metadata_rotation_fix_deg, 180);
        }
    }

    #[test]
    fn matching_is_case_insensitive_and_make_gated() {
        assert!(quirks_for_rig(Some("insta360"), Some("X4")).is_some());
        assert!(quirks_for_rig(Some("INSTA360"), Some("x3")).is_some());
        // Model matches but make does not.
        assert!(quirks_for_rig(Some("Ricoh"), Some("X4")).is_none());
        // Make matches but model does not.
        assert!(quirks_for_rig(Some("DJI"), Some("Avata")).is_none());
    }

    #[test]
    fn apply_quirks_swaps_eye_yaws_for_second_eye_centered() {
        let mut params = DualFisheyeParams::default();
        assert_eq!(params.front_yaw_offset_deg, 0.0);
        assert_eq!(params.back_yaw_offset_deg, 180.0);
        apply_quirks_to_dual_fisheye_params(
            &mut params,
            &KNOWN_RIG_QUIRKS[0], // insta360_x3_x4_x5
        );
        assert_eq!(params.front_yaw_offset_deg, 180.0);
        assert_eq!(params.back_yaw_offset_deg, 0.0);
        assert!(!params.rotate_180);
    }

    #[test]
    fn apply_quirks_sets_rotation_fix() {
        let mut params = DualFisheyeParams::default();
        apply_quirks_to_dual_fisheye_params(
            &mut params,
            &KNOWN_RIG_QUIRKS[1], // dji_osmo_pocket_3
        );
        assert_eq!(params.front_yaw_offset_deg, 0.0);
        assert_eq!(params.back_yaw_offset_deg, 180.0);
        assert!(params.rotate_180);
    }

    #[test]
    fn table_is_deterministic_and_every_entry_documents_provenance() {
        assert!(!KNOWN_RIG_QUIRKS.is_empty());
        for (i, quirks) in KNOWN_RIG_QUIRKS.iter().enumerate() {
            assert!(!quirks.rig_id.is_empty());
            assert!(!quirks.make_match.is_empty());
            assert!(!quirks.model_match.is_empty());
            assert!(quirks.provenance.len() > 20, "entry {i} lacks provenance");
            assert!(
                quirks.metadata_rotation_fix_deg == 0 || quirks.metadata_rotation_fix_deg == 180,
                "entry {i} has an unsupported rotation fix"
            );
        }
        // First-match-wins scan: a rig cannot match two entries.
        for (i, a) in KNOWN_RIG_QUIRKS.iter().enumerate() {
            for b in &KNOWN_RIG_QUIRKS[i + 1..] {
                assert_ne!(
                    a.make_match, b.make_match,
                    "overlapping make gates make the scan order-dependent"
                );
            }
        }
    }
}
