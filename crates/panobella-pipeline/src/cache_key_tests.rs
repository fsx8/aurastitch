//! Which project edit reaches which stage key. The tables below name the
//! exact set of keys an edit may change: a missing key would serve a stale
//! result, an extra one would cost the user a needless recompute.

use super::*;
use panobella_core::{
    ba_backend::BaBackend,
    hdr::{HdrWorkflow, ResponseCurveAssetV1, ResponseCurveChannelsV1, ResponseCurveSelectionV1},
    photometric::response_fit::ResponseFitResult,
};
use panobella_project::PanobellaProjectV1;

type Edit = fn(&mut PanobellaProjectV1);

fn curve(id: &str, power: i32) -> ResponseCurveAssetV1 {
    let mut asset = ResponseCurveAssetV1::identity(id, id);
    asset.channels = ResponseCurveChannelsV1::Mono {
        samples: (0..256).map(|i| (i as f32 / 255.0).powi(power)).collect(),
    };
    asset.refresh_content_hash();
    asset
}

/// Two textured frames with every photometric stage switched on.
fn textured_project(dir: &Path) -> PanobellaProjectV1 {
    let mut project = crate::tests::minimal_renderable_project(dir);
    for (name, shift) in [("a.png", 0u32), ("b.png", 3)] {
        image::RgbImage::from_fn(32, 16, |x, y| {
            let v = ((x + shift) * 7 + y * 5) as u8;
            image::Rgb([v, v / 2 + 40, 200 - v / 2])
        })
        .save(dir.join(name))
        .unwrap();
    }
    project.photometric.seam = "on".into();
    project.photometric.deghost = "on".into();
    project.optimize = Some(panobella_project::ProjectOptimizeV1 {
        ca: "estimate".into(),
        vignetting: "estimate".into(),
        ..Default::default()
    });
    project
}

/// Runs the stages before the response fit and stores a made-up fit under
/// the key the pipeline will look up, so EMoR projects render without the
/// published tables.
fn store_response_fit(p: &mut Pipeline, dir: &Path, project: &PanobellaProjectV1) {
    let mut stats = PipelineRunStats::default();
    let (images, masks, groups, refreshed, clipping) =
        p.load_and_merge_images(dir, project).unwrap();
    let project = p.remap_project_for_brackets(&refreshed, &groups);
    let obs = p
        .compute_observations_schema(&project, &images, &mut stats)
        .unwrap();
    let (ba, _) = p
        .compute_bundle_adjust_with_images(
            &project,
            &obs,
            BaBackend::Noop,
            &mut stats,
            Some(&images),
        )
        .unwrap();
    let exposure = p
        .compute_exposure(
            &project,
            &images,
            &ba.cameras,
            &masks,
            &clipping,
            &mut stats,
        )
        .unwrap();
    let key = p
        .response_fit_cache_key(
            &project,
            &images,
            &ba.cameras,
            &masks,
            &clipping,
            &obs,
            &response_fit_seed_gains(&project, &exposure),
            &exposure.edges_used,
        )
        .unwrap();
    let fit = ResponseFitResult {
        emor_coefficients: vec![0.0; 3],
        log_exposure: vec![0.0; 2],
        wb_log_gain: vec![[0.0; 2]; 2],
        flare: vec![0.0; 2],
        vignetting: BTreeMap::new(),
        image_lens_group_ids: obs.image_lens_group_ids,
        warnings: Vec::new(),
        residual_rms: 0.0,
        iterations: 1,
        converged: true,
        used_fallback: false,
        response_curve: curve("fit", 2),
    };
    p.cache.put_json("resp", &key, &fit).unwrap();
}

/// The EMoR stage bakes gains, white balance and vignetting into the pixels
/// and hands identity gains to the later stages, so those stages must see
/// the bake itself in their keys.
#[test]
fn baked_response_corrections_invalidate_the_later_stages() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = textured_project(dir.path());
    project.photometric.response = "emor".into();
    let path = dir.path().join("p.json");
    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut run = |project: &PanobellaProjectV1| {
        store_response_fit(&mut p, dir.path(), project);
        p.stitch_preview(&path, project, BaBackend::Noop)
            .unwrap()
            .stats
    };
    let later = [VIGNETTING_V3, CA_V1, DEGHOST_V1, SEAM_V2, RENDER_PREVIEW_V1];
    let first = run(&project);
    for stage in later {
        assert!(first.computed.contains_key(stage), "{stage} runs cold");
    }
    let warm = run(&project);
    for stage in later {
        assert!(warm.reused.contains_key(stage), "{stage} is reused warm");
    }

    let edits: [(&str, Edit); 3] = [
        ("image gain", |p| {
            p.images[1].exposure_gain_rgb = Some([1.6, 1.1, 0.7]);
        }),
        ("image white balance", |p| {
            p.images[1].wb_kelvin_offset = -900
        }),
        ("global white balance", |p| p.photometric.wb_kelvin = 7000),
    ];
    for (name, edit) in edits {
        let mut edited = project.clone();
        edit(&mut edited);
        let stats = run(&edited);
        for stage in later {
            assert!(
                stats.computed.contains_key(stage),
                "{name}: {stage} served a result for other pixels"
            );
        }
    }
}

/// Solves that carry camera translations return cameras without the lens
/// group's chromatic aberration, so the camera part of a key does not cover
/// the correction already applied to the pixels.
#[test]
fn chromatic_aberration_edits_invalidate_the_later_stages() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = textured_project(dir.path());
    let point = |id: u32, x: f64, y: f64| panobella_core::control_points::ControlPoint {
        id: Some(format!("cp{id}")),
        image_i: 0,
        image_j: 1,
        point_i: [x, y],
        point_j: [x - 3.0, y],
        enabled: Some(true),
        weight: Some(1.0),
    };
    project.control_points = Some(panobella_core::control_points::ControlPoints::V1(
        panobella_core::control_points::ControlPointsV1 {
            version: 1,
            points: (0..12)
                .map(|i| {
                    point(
                        i,
                        6.0 + f64::from(i % 4) * 7.0,
                        2.0 + f64::from(i / 4) * 5.0,
                    )
                })
                .collect(),
        },
    ));
    project.images[1].viewpoint_correction = true;
    project.optimize.as_mut().unwrap().ca = "on".into();
    let (mut lens_groups, ids) = panobella_core::lens::grouping::infer_lens_groups(
        &[(32, 16); 2],
        &[None, None],
        &Default::default(),
    );
    lens_groups[0].chromatic_aberration = Some(panobella_core::color::ChromaticAberrationParams {
        enabled: true,
        ..Default::default()
    });
    project.lens_groups = lens_groups;
    for (image, id) in project.images.iter_mut().zip(ids) {
        image.lens_group_id = Some(id);
    }

    let path = dir.path().join("p.json");
    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut run = |project: &PanobellaProjectV1| {
        p.stitch_preview(&path, project, BaBackend::InProcess)
            .unwrap()
            .stats
    };
    run(&project);
    let warm = run(&project);
    assert!(warm.reused.contains_key(SEAM_V2) && warm.reused.contains_key(DEGHOST_V1));
    let ca = project.lens_groups[0]
        .chromatic_aberration
        .as_mut()
        .unwrap();
    ca.s_r = 1.05;
    let edited = run(&project);
    assert!(edited.computed.contains_key(DEGHOST_V1));
    assert!(edited.computed.contains_key(SEAM_V2));
}

const ALL: &[&str] = &[
    "obs",
    "exposure",
    "response",
    "vignetting",
    "ca",
    "localwarp",
    "deghost",
    "seam",
    "preview",
];
const PLAN_NODES: &[(&str, panobella_preview::PipelineNode)] = {
    use panobella_preview::PipelineNode as Node;
    &[
        ("obs", Node::Observations),
        ("exposure", Node::Exposure),
        ("vignetting", Node::Vignetting),
        ("ca", Node::ChromaticAberration),
        ("localwarp", Node::LocalWarp),
        ("deghost", Node::Deghost),
        ("seam", Node::Seam),
        ("preview", Node::RenderPreview),
    ]
};
/// Everything that looks at gained pixels.
const FROM_EXPOSURE: &[&str] = &[
    "exposure",
    "response",
    "vignetting",
    "localwarp",
    "deghost",
    "seam",
    "preview",
];

struct Fixture {
    dir: tempfile::TempDir,
    pipeline: Pipeline,
    images: Vec<image::DynamicImage>,
    project: PanobellaProjectV1,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = textured_project(dir.path());
        Self {
            pipeline: Pipeline::new(dir.path().join("cache")),
            images: vec![image::DynamicImage::new_rgb8(32, 16); 2],
            project,
            dir,
        }
    }

    /// Every stage key for `project` with the cameras and exposure solve
    /// held fixed. White balance enters the gains as it does in
    /// `compute_exposure`.
    fn keys(&self, project: &PanobellaProjectV1) -> BTreeMap<&'static str, String> {
        let groups = self.pipeline.group_images_by_bracket(project);
        let project = &self.pipeline.remap_project_for_brackets(project, &groups);
        let images = &self.images[..project.images.len()];
        let n = images.len();
        let masks = BTreeMap::new();
        let camera = panobella_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 30.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let cameras = &vec![camera; n];
        let obs = panobella_core::observations::schema::ObservationsV2 {
            version: 2,
            observations: Vec::new(),
            image_sizes: vec![(32, 16); n],
            initial_cameras: cameras.clone(),
            lens_groups: project.lens_groups.clone(),
            image_lens_group_ids: vec!["lg0".into(); n],
            optimize: Default::default(),
            viewpoint_images: Vec::new(),
            rig: None,
        };
        let mut exposure = ExposureResult {
            gains: vec![Default::default(); n],
            warnings: Vec::new(),
            edges_used: vec![(0, 1)],
        };
        let seed = exposure.gains.clone();
        let (global_wb, per_image_wb) = white_balance_params_from_project(project);
        let (_, wb_groups) = group_id_maps_from_project(project);
        apply_white_balance_to_gains(
            &global_wb,
            &per_image_wb,
            Some(&wb_groups),
            &mut exposure.gains,
        );
        let exp = key_for_exposure(project, images, cameras, &masks, &[]).unwrap();
        let warp = key_for_localwarp(project, images, cameras, &masks, &exposure).unwrap();
        let deghost =
            key_for_deghost(project, images, cameras, &masks, &exposure, Some(&warp)).unwrap();
        let seam = key_for_seam(
            project,
            images,
            cameras,
            &masks,
            &exposure,
            Some(&warp),
            (project.photometric.deghost != "off").then_some(&deghost),
            "seam",
            project.seam_constraints.as_ref(),
        )
        .unwrap();
        let preview = key_for_preview(
            project,
            cameras,
            &masks,
            &exp,
            Some(&seam),
            Some(&warp),
            None,
            None,
            false,
            &external_file_stamps(self.dir.path(), project),
        )
        .unwrap();
        BTreeMap::from([
            ("obs", key_for_observations(project, images).unwrap().0),
            (
                "response",
                self.pipeline
                    .response_fit_cache_key(
                        project,
                        images,
                        cameras,
                        &masks,
                        &[],
                        &obs,
                        &seed,
                        &exposure.edges_used,
                    )
                    .unwrap()
                    .0,
            ),
            (
                "vignetting",
                key_for_vignetting(project, images, cameras, &masks, &[], &exposure, &obs)
                    .unwrap()
                    .0,
            ),
            ("ca", key_for_ca(project, images, cameras, &obs).unwrap().0),
            ("exposure", exp.0),
            ("localwarp", warp.0),
            ("deghost", deghost.0),
            ("seam", seam.0),
            ("preview", preview.0),
        ])
    }

    fn changed(
        &self,
        before: &PanobellaProjectV1,
        after: &PanobellaProjectV1,
    ) -> Vec<&'static str> {
        let (a, b) = (self.keys(before), self.keys(after));
        ALL.iter().copied().filter(|k| a[k] != b[k]).collect()
    }

    fn check(&self, base: &PanobellaProjectV1, table: &[(&str, Edit, &[&str])]) {
        let mut wrong = Vec::new();
        for (name, edit, expected) in table {
            let mut edited = base.clone();
            edit(&mut edited);
            let changed = self.changed(base, &edited);
            let plan = Pipeline::explain_preview_invalidation_for_change(base, &edited, Vec::new());
            for (stage, node) in PLAN_NODES {
                if changed.contains(stage) && !plan.invalidates(*node) {
                    wrong.push(format!("{name}: the preview plan leaves out {stage}"));
                }
            }
            if changed != *expected {
                wrong.push(format!(
                    "{name}: changed {changed:?}, expected {expected:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[test]
fn project_edits_reach_the_stages_that_read_them() {
    let f = Fixture::new();
    f.check(
        &f.project,
        &[
            ("nothing", |_| {}, &[]),
            (
                "image content",
                |p| p.images[1].image.content_hash = Some("other".into()),
                ALL,
            ),
            (
                "RAW settings",
                |p| {
                    let raw = &mut p.photometric.raw_preprocess;
                    *raw = serde_json::from_value({
                        let mut v = serde_json::to_value(&*raw).unwrap();
                        let field = v
                            .as_object_mut()
                            .unwrap()
                            .values_mut()
                            .find(|v| v.is_boolean())
                            .unwrap();
                        *field = (!field.as_bool().unwrap()).into();
                        v
                    })
                    .unwrap();
                },
                ALL,
            ),
            (
                "input transfer",
                |p| p.output.input_assume = "linear".into(),
                ALL,
            ),
            (
                "projection",
                |p| p.editor.projection = panobella_core::types::Projection::Cylindrical,
                FROM_EXPOSURE_WITHOUT_VIGNETTING,
            ),
            (
                "image gain",
                |p| p.images[1].exposure_gain_rgb = Some([2.0; 3]),
                &["exposure", "preview"],
            ),
            (
                "image white balance",
                |p| p.images[1].wb_kelvin_offset = 500,
                &[
                    "exposure",
                    "vignetting",
                    "localwarp",
                    "deghost",
                    "seam",
                    "preview",
                ],
            ),
            (
                "white balance group",
                |p| p.images[1].wb_group_id = Some("w".into()),
                &["exposure", "preview"],
            ),
            (
                "exposure group",
                |p| p.images[1].exposure_group_id = Some("e".into()),
                &["exposure", "preview"],
            ),
            (
                "seam priority",
                |p| p.images[1].priority = 3,
                &["seam", "preview"],
            ),
            (
                "blend priority",
                |p| p.images[1].blend_priority = 3,
                &["preview"],
            ),
            (
                "output size",
                |p| p.editor.output_width += 2,
                &["localwarp", "deghost", "seam", "preview"],
            ),
            (
                "saturation threshold",
                |p| p.photometric.saturation_threshold = 0.9,
                FROM_EXPOSURE,
            ),
            (
                "viewpoint",
                |p| p.images[1].viewpoint_correction = true,
                &["obs"],
            ),
            (
                "lens metadata",
                |p| p.images[1].exif = Some(Default::default()),
                &["obs"],
            ),
            (
                "lens group",
                |p| p.images[1].lens_group_id = Some("lg1".into()),
                &["obs"],
            ),
            (
                "embedded lens profile",
                |p| {
                    p.images[1].embedded_lens_profile =
                        Some(panobella_core::raw::EmbeddedLensProfile {
                            distortion: vec![0.01],
                            vignetting: Vec::new(),
                            rectilinear_warp: None,
                        });
                },
                ALL,
            ),
            (
                "solve options",
                |p| p.optimize.as_mut().unwrap().optimize_distortion = true,
                &["obs", "localwarp", "deghost", "seam", "preview"],
            ),
            (
                "lens parameters",
                |p| {
                    p.lens_groups = panobella_core::lens::grouping::infer_lens_groups(
                        &[(32, 16); 2],
                        &[None, None],
                        &Default::default(),
                    )
                    .0;
                },
                &["obs", "response", "ca"],
            ),
            (
                "stereo",
                |p| {
                    p.stereo = Some(panobella_project::StereoSettingsV1 {
                        enabled: true,
                        ..Default::default()
                    });
                },
                &["obs", "preview"],
            ),
            (
                "disabled image",
                |p| p.images[1].enabled = false,
                &["preview"],
            ),
            (
                "seam constraints",
                |p| p.seam_constraints = Some(seam_pins("one")),
                &["seam", "preview"],
            ),
            (
                "seam alignment",
                |p| p.photometric.seam_align ^= true,
                RENDER_SETTING,
            ),
            (
                "seam leveling",
                |p| p.photometric.seam_level ^= true,
                RENDER_SETTING,
            ),
            (
                "exposure fusion algorithm",
                |p| {
                    p.photometric.exposure_fusion_algorithm =
                        panobella_core::blend::score::FusionAlgorithm::ExposureWeighted;
                },
                RENDER_SETTING,
            ),
            (
                "automatic exposure fusion",
                |p| p.photometric.exposure_fusion_auto ^= true,
                RENDER_SETTING,
            ),
            (
                "exposure value without a merge",
                |p| p.images[1].exposure_value = Some(4.0),
                &[],
            ),
        ],
    );
}

/// The stages keyed on the whole photometric block.
const RENDER_SETTING: &[&str] = &["localwarp", "deghost", "seam", "preview"];

fn seam_pins(hash: &str) -> panobella_project::SeamConstraintsV1 {
    serde_json::from_value(serde_json::json!({
        "canvas_width": 32,
        "canvas_height": 16,
        "layer": { "path": "assets/pins.png", "content_hash": hash },
    }))
    .unwrap()
}

/// Pins whose file is missing are dropped from the seam, but the automatic
/// blend still stands down for them.
#[test]
fn seam_constraints_reach_the_preview_without_their_file() {
    let f = Fixture::new();
    let mut pinned = f.project.clone();
    pinned.seam_constraints = Some(seam_pins("one"));
    let key = |project: &PanobellaProjectV1| {
        key_for_preview(
            project,
            &[],
            &BTreeMap::new(),
            &CacheKey::from_bytes(b"exposure"),
            Some(&CacheKey::from_bytes(b"seam")),
            None,
            None,
            None,
            false,
            &[],
        )
        .unwrap()
        .0
    };
    assert_ne!(key(&f.project), key(&pinned));
    let one = key(&pinned);
    pinned.seam_constraints = Some(seam_pins("two"));
    assert_eq!(one, key(&pinned), "the pins are in the seam key");
}

/// The merged pixels depend on the exposures, on the motion handling and on
/// the clipping threshold that goes with it.
#[test]
fn bracket_settings_reach_every_stage() {
    let mut f = Fixture::new();
    f.project.photometric.hdr_workflow = HdrWorkflow::MergeToHdr;
    f.project.photometric.hdr_raw_motion_rejection = true;
    let mut third = f.project.images[1].clone();
    third.id = 2;
    third.image.content_hash = Some("hc".into());
    f.project.images.push(third);
    for image in &mut f.project.images[..2] {
        image.image.path.set_extension("dng");
        image.bracket_id = Some("b0".into());
        image.exposure_value = Some(1.0);
    }
    f.check(
        &f.project,
        &[
            (
                "bracket exposure",
                |p| p.images[1].exposure_value = Some(4.0),
                ALL,
            ),
            (
                "motion rejection",
                |p| p.photometric.hdr_raw_motion_rejection = false,
                ALL,
            ),
            (
                "saturation threshold",
                |p| p.photometric.saturation_threshold = 0.9,
                ALL,
            ),
        ],
    );
}

/// The vignetting solve samples in camera space along edges it is given.
const FROM_EXPOSURE_WITHOUT_VIGNETTING: &[&str] = &[
    "exposure",
    "response",
    "localwarp",
    "deghost",
    "seam",
    "preview",
];

/// EMoR reads the encoded samples itself, so no decode version stands for
/// the input transfer and every stage that applies it must name it. Matching
/// and the local warp never do.
#[test]
fn input_transfer_reaches_the_seam_in_emor_mode() {
    let mut f = Fixture::new();
    f.project.photometric.response = "emor".into();
    f.project.photometric.deghost = "off".into();
    f.check(
        &f.project,
        &[(
            "input transfer",
            |p| p.output.input_assume = "linear".into(),
            &[
                "exposure",
                "response",
                "vignetting",
                "ca",
                "deghost",
                "seam",
                "preview",
            ],
        )],
    );
}

/// An image outside every bracket is still decoded through its response
/// curve when a merge workflow is active.
#[test]
fn response_curves_of_unbracketed_images_reach_every_stage() {
    let mut f = Fixture::new();
    f.project.photometric.hdr_workflow = HdrWorkflow::ExposureFusion;
    let plain = f.project.clone();
    f.project.response_curves = vec![curve("one", 2), curve("two", 3)];
    f.project.image_response_curves.insert(
        1,
        ResponseCurveSelectionV1::Explicit {
            asset_id: "one".into(),
        },
    );
    f.check(
        &f.project,
        &[
            (
                "other curve",
                |p| {
                    p.image_response_curves.insert(
                        1,
                        ResponseCurveSelectionV1::Explicit {
                            asset_id: "two".into(),
                        },
                    );
                },
                ALL,
            ),
            (
                "curve samples",
                |p| p.response_curves[0] = curve("one", 4),
                ALL,
            ),
            (
                "curve label",
                |p| p.response_curves[0].name = "renamed".into(),
                &[],
            ),
            (
                "unused curve",
                |p| p.response_curves[1] = curve("two", 4),
                &[],
            ),
            (
                "input transfer",
                |p| p.output.input_assume = "linear".into(),
                ALL,
            ),
        ],
    );

    // The curve follows its image when a bracket before it is merged.
    let mut bracketed = plain;
    let mut third = bracketed.images[1].clone();
    third.id = 2;
    third.image.content_hash = Some("hc".into());
    bracketed.images.push(third);
    for image in &mut bracketed.images[..2] {
        image.bracket_id = Some("b0".into());
        image.exposure_value = Some(1.0);
    }
    bracketed.response_curves = vec![curve("one", 2)];
    bracketed.image_response_curves.insert(
        2,
        ResponseCurveSelectionV1::Explicit {
            asset_id: "one".into(),
        },
    );
    f.check(
        &bracketed,
        &[(
            "curve after a bracket",
            |p| p.response_curves[0] = curve("one", 3),
            ALL,
        )],
    );
}

/// Patch layers and the OCIO config are read by path when the preview is
/// drawn; an edit in place changes nothing in the project file.
#[test]
fn files_edited_in_place_refresh_the_preview() {
    let mut f = Fixture::new();
    let layer = f.dir.path().join("layer.png");
    let config = f.dir.path().join("config.ocio");
    std::fs::write(&layer, b"one").unwrap();
    std::fs::write(&config, b"one").unwrap();
    let plain = f.keys(&f.project);
    let mut patch = panobella_core::patch::Patch::new(
        "p1".into(),
        "Layer".into(),
        panobella_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
        serde_json::from_value(serde_json::json!({
            "type": "external_layer",
            "rgb_path": "layer.png",
        }))
        .unwrap(),
    );
    patch.enabled = true;
    let mut layered = f.project.clone();
    layered.patches.push(patch);
    let mut managed = f.project.clone();
    managed.color_management.ocio_config = Some("config.ocio".into());
    let unmanaged = f.keys(&managed);
    managed.color_management.enabled = true;

    let before = [f.keys(&layered), f.keys(&managed)];
    assert_eq!(before[0], f.keys(&layered), "untouched files keep the key");
    std::fs::write(&layer, b"longer").unwrap();
    assert_ne!(before[0]["preview"], f.keys(&layered)["preview"]);
    assert_eq!(before[1], f.keys(&managed), "the layer is not its input");
    std::fs::write(&config, b"longer").unwrap();
    assert_ne!(before[1]["preview"], f.keys(&managed)["preview"]);
    std::fs::remove_file(&layer).unwrap();
    assert_ne!(before[0]["preview"], f.keys(&layered)["preview"]);

    managed.color_management.enabled = false;
    assert_eq!(unmanaged, f.keys(&managed), "an unused config is not read");
    f.project.patches.clear();
    assert_eq!(plain, f.keys(&f.project));
}
