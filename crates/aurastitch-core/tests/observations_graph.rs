use aurastitch_core::control_points::ControlPoints;
use aurastitch_core::observations::{
    build_manual_tracks_from_control_points, build_observations_graph, BuildTracksOptions,
    TrackRejectReason,
};
use aurastitch_core::types::CameraPose;

fn fixture_path(name: &str) -> std::path::PathBuf {
    // Fixtures live in aurastitch-tests per Phase D.
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../aurastitch-tests/fixtures")
        .join(name)
}

fn cam() -> CameraPose {
    CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 200.0,
        lens: None,
        ca: None,
        translation: None,
    }
}

#[test]
fn manual_cps_simple_builds_four_tracks() {
    let bytes = std::fs::read(fixture_path("manual_cps_simple.json")).unwrap();
    let cps: ControlPoints = serde_json::from_slice(&bytes).unwrap();

    let tracks = build_manual_tracks_from_control_points(&cps, BuildTracksOptions::default());
    assert_eq!(tracks.tracks.len(), 4);
    assert!(tracks.rejected.is_empty());

    let graph = build_observations_graph(vec![(100, 100), (100, 100)], vec![cam(), cam()], tracks);
    assert_eq!(graph.tracks.len(), 4);
    // Each track has 2 observations.
    assert!(graph.tracks.iter().all(|t| t.observations.len() == 2));
}

#[test]
fn manual_cps_chain_builds_single_track() {
    let bytes = std::fs::read(fixture_path("manual_cps_chain.json")).unwrap();
    let cps: ControlPoints = serde_json::from_slice(&bytes).unwrap();

    let tracks = build_manual_tracks_from_control_points(&cps, BuildTracksOptions::default());
    assert_eq!(tracks.tracks.len(), 1);
    assert!(tracks.rejected.is_empty());
    assert_eq!(tracks.tracks[0].len(), 3);
}

#[test]
fn manual_cps_duplicate_obs_is_rejected() {
    let bytes = std::fs::read(fixture_path("manual_cps_duplicate_obs.json")).unwrap();
    let cps: ControlPoints = serde_json::from_slice(&bytes).unwrap();

    let tracks = build_manual_tracks_from_control_points(&cps, BuildTracksOptions::default());
    assert_eq!(tracks.tracks.len(), 0);
    assert_eq!(tracks.rejected.len(), 1);
    assert!(matches!(
        tracks.rejected[0].1,
        TrackRejectReason::DuplicateImageInTrack { .. }
    ));
}

#[test]
fn observations_serialization_is_byte_deterministic() {
    let bytes = std::fs::read(fixture_path("manual_cps_simple.json")).unwrap();
    let cps: ControlPoints = serde_json::from_slice(&bytes).unwrap();

    let tracks1 = build_manual_tracks_from_control_points(&cps, BuildTracksOptions::default());
    let graph1 =
        build_observations_graph(vec![(100, 100), (100, 100)], vec![cam(), cam()], tracks1);
    let json1 = serde_json::to_vec(&graph1.to_schema_v1()).unwrap();

    // Reparse and build again (should be identical).
    let cps2: ControlPoints = serde_json::from_slice(&bytes).unwrap();
    let tracks2 = build_manual_tracks_from_control_points(&cps2, BuildTracksOptions::default());
    let graph2 =
        build_observations_graph(vec![(100, 100), (100, 100)], vec![cam(), cam()], tracks2);
    let json2 = serde_json::to_vec(&graph2.to_schema_v1()).unwrap();

    assert_eq!(json1, json2);
}

#[test]
fn missing_linked_id_is_rejected() {
    let json =
        r#"{"version":2,"points":[{"id":"a","imageId":0,"x":1.0,"y":2.0,"linkedTo":"missing"}]}"#;
    let cps: ControlPoints = serde_json::from_str(json).unwrap();
    let tracks = build_manual_tracks_from_control_points(&cps, BuildTracksOptions::default());
    assert_eq!(tracks.tracks.len(), 0);
    assert!(!tracks.rejected.is_empty());
    assert!(tracks
        .rejected
        .iter()
        .any(|(_, r)| matches!(r, TrackRejectReason::MissingLinkedId { .. })));
}

#[test]
fn unresolved_image_ref_is_rejected_when_no_map_provided() {
    let json = r#"{"version":2,"points":[{"id":"a","imageId":"img0.png","x":1.0,"y":2.0,"linkedTo":"b"},{"id":"b","imageId":"img1.png","x":2.0,"y":2.0}]}"#;
    let cps: ControlPoints = serde_json::from_str(json).unwrap();
    let tracks = build_manual_tracks_from_control_points(&cps, BuildTracksOptions::default());
    assert_eq!(tracks.tracks.len(), 0);
    assert!(!tracks.rejected.is_empty());
    assert!(tracks
        .rejected
        .iter()
        .any(|(_, r)| matches!(r, TrackRejectReason::UnresolvedImageRef { .. })));
}

#[test]
fn disabled_duplicate_image_observation_does_not_reject_track() {
    let json = r#"{
      "version": 2,
      "points": [
        { "id": "a", "imageId": 0, "x": 10.0, "y": 10.0, "linkedTo": "b" },
        { "id": "b", "imageId": 1, "x": 11.0, "y": 10.0, "linkedTo": "c" },
        { "id": "c", "imageId": 1, "x": 99.0, "y": 99.0, "enabled": false, "linkedTo": "a" }
      ]
    }"#;
    let cps: ControlPoints = serde_json::from_str(json).unwrap();
    let tracks = build_manual_tracks_from_control_points(&cps, BuildTracksOptions::default());
    assert_eq!(tracks.tracks.len(), 1);
    assert!(tracks.rejected.is_empty());
    assert_eq!(tracks.tracks[0].len(), 3);
    assert_eq!(tracks.tracks[0].iter().filter(|o| o.enabled).count(), 2);
}
