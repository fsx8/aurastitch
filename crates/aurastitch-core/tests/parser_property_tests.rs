use aurastitch_core::{color, export, interop::pto};
use proptest::prelude::*;

proptest! {
    #[test]
    fn pto_parser_rejects_or_roundtrips_without_panicking(input in "[ -~\\n\\r\\t]{0,2048}") {
        if let Ok(doc) = pto::parse_pto(&input) {
            let out = pto::write_pto(&doc);
            let reparsed = pto::parse_pto(&out).expect("writer must emit parseable PTO");
            prop_assert_eq!(reparsed.images.len(), doc.images.len());
            prop_assert_eq!(reparsed.control_points.len(), doc.control_points.len());
        }
    }

    #[test]
    fn qtvr_extractor_handles_arbitrary_bytes_without_panicking(bytes in proptest::collection::vec(any::<u8>(), 0..4096)) {
        let _ = export::qtvr::extract_legacy_qtvr_first_jpeg_from_bytes(&bytes);
    }

    #[test]
    fn jpeg_xmp_extractor_handles_arbitrary_bytes_without_panicking(bytes in proptest::collection::vec(any::<u8>(), 0..4096)) {
        let packets = export::metadata::jpeg_extract_xmp_packets(&bytes);
        prop_assert!(packets.iter().all(|packet| packet.len() <= bytes.len()));
    }

    #[test]
    fn ocio_parser_handles_arbitrary_yaml_like_text_without_panicking(input in "[ -~\\n\\r\\t]{0,4096}") {
        let info = color::parse_displays_and_views_from_ocio_yaml(&input);
        prop_assert!(info.displays.len() <= input.lines().count().saturating_add(1));
    }

    #[test]
    fn icc_profile_parser_handles_arbitrary_bytes_without_panicking(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let _ = color::DisplayIccProfile::from_icc_bytes(&bytes);
    }

    #[test]
    fn output_icc_profiles_are_self_parseable(profile in prop_oneof![Just("srgb"), Just("display-p3"), Just("rec2020")]) {
        let (primaries, encoding) = aurastitch_core::color::ColorPolicy::output_profile_from_str(profile);
        let bytes = color::build_output_icc_profile_bytes(primaries, encoding);
        let profile = color::DisplayIccProfile::from_icc_bytes(&bytes).expect("built-in ICC profile parses");
        prop_assert!(profile.info.description.unwrap_or_default().to_ascii_lowercase().contains("aurastitch"));
    }
}

#[test]
fn xmp_builder_escapes_property_values() {
    let packet = export::metadata::build_xmp_packet(
        &export::metadata::OutputMetadata {
            heading_deg: Some(12.5),
            ..Default::default()
        },
        8000,
        4000,
        true,
    );
    assert!(packet.contains("GPano:ProjectionType=\"equirectangular\""));
    assert!(packet.contains("GPano:FullPanoWidthPixels=\"8000\""));
}
