use aurastitch_core::panorama::{EditorState, ProjectionSettingsV1};
use aurastitch_core::render::{
    bearing_from_pixel_for_editor_base, world_direction_for_output_with_editor,
};
use aurastitch_core::types::Projection;
use nalgebra::Matrix3;
use sha2::{Digest, Sha256};

fn hash_projection_grid(editor: &EditorState) -> String {
    let (w, h) = editor.output_size();
    let w = w.max(1);
    let h = h.max(1);

    let rot_inv = Matrix3::<f64>::identity();
    let mut hasher = Sha256::new();

    // Quantize to make the fixture robust to tiny FP noise.
    let q = |v: f64| -> i64 {
        let v = if v.is_finite() { v } else { 0.0 };
        (v * 1e9).round() as i64
    };

    for y in 0..h {
        for x in 0..w {
            let d = world_direction_for_output_with_editor(editor, &rot_inv, x, y);
            hasher.update(q(d.x).to_le_bytes());
            hasher.update(q(d.y).to_le_bytes());
            hasher.update(q(d.z).to_le_bytes());
        }
    }
    hex::encode(hasher.finalize())
}

fn editor_for_projection(projection: Projection) -> EditorState {
    EditorState {
        projection,
        output_width: 33,
        output_height: 17,
        rectilinear_hfov_deg: Some(90.0),
        projection_settings: ProjectionSettingsV1::default(),
        ..Default::default()
    }
}

#[test]
fn projection_bearing_roundtrip_for_centerish_samples() {
    let projections = [
        Projection::Spherical,
        Projection::Cylindrical,
        Projection::Mercator,
        Projection::TransverseEquirectangular,
        Projection::TransverseCylindrical,
        Projection::TransverseMercator,
        Projection::Rectilinear,
        Projection::CircularFisheye,
        Projection::FullframeFisheye,
        Projection::Vedutismo,
        Projection::TransverseVedutismo,
        Projection::Stereographic,
        Projection::StereographicDown,
    ];

    let rot_inv = Matrix3::<f64>::identity();
    for &p in &projections {
        let editor = editor_for_projection(p);
        let (w, h) = editor.output_size();
        let w = w.max(2);
        let h = h.max(2);
        let samples = [
            (w / 2, h / 2),
            (w / 4, h / 2),
            (3 * w / 4, h / 2),
            (w / 2, h / 4),
            (w / 2, 3 * h / 4),
        ];

        for (x, y) in samples {
            let wdir = world_direction_for_output_with_editor(&editor, &rot_inv, x, y);
            let Some((bx, by)) = bearing_from_pixel_for_editor_base(&editor, wdir) else {
                panic!("bearing failed for {} at ({x},{y})", p.as_str());
            };
            let err = ((bx - (x as f64)).abs()).max((by - (y as f64)).abs());
            assert!(
                err < 1e-6,
                "projection {} roundtrip err={err} at ({x},{y}) -> ({bx},{by})",
                p.as_str()
            );
        }
    }
}

/// Directions known without the code: the hashes below only notice a change,
/// not a projection that was mirrored from the start. The world is y-up, looks
/// along +z and has +x on the right.
#[test]
fn known_canvas_points_look_in_the_known_direction() {
    const RIGHT: [f64; 3] = [1.0, 0.0, 0.0];
    const LEFT: [f64; 3] = [-1.0, 0.0, 0.0];
    const UP: [f64; 3] = [0.0, 1.0, 0.0];
    const DOWN: [f64; 3] = [0.0, -1.0, 0.0];
    const AHEAD: [f64; 3] = [0.0, 0.0, 1.0];
    const BEHIND: [f64; 3] = [0.0, 0.0, -1.0];
    // The canvas is 33 x 17: its center is (16, 8).
    let aspect = 17.0 / 33.0;
    let half_height = aspect * std::f64::consts::PI;
    let corner = (16.0f64 / 16.0f64.hypot(8.0)) * std::f64::consts::FRAC_PI_2;
    type Looks = [(u32, u32, [f64; 3])];
    let cases: [(Projection, &Looks); 13] = [
        (
            Projection::Spherical,
            &[
                (16, 8, AHEAD),
                (24, 8, RIGHT),
                (8, 8, LEFT),
                (16, 0, UP),
                (16, 16, DOWN),
            ],
        ),
        (
            Projection::Cylindrical,
            &[
                (16, 8, AHEAD),
                (24, 8, RIGHT),
                (16, 0, [0.0, half_height, 1.0]),
            ],
        ),
        (
            Projection::Mercator,
            &[
                (16, 8, AHEAD),
                (24, 8, RIGHT),
                (16, 0, [0.0, half_height.sinh(), 1.0]),
            ],
        ),
        (
            Projection::TransverseEquirectangular,
            &[
                (16, 8, UP),
                (24, 8, RIGHT),
                (16, 16, AHEAD),
                (16, 0, BEHIND),
            ],
        ),
        (
            Projection::TransverseCylindrical,
            &[(16, 8, UP), (24, 8, RIGHT)],
        ),
        (
            Projection::TransverseMercator,
            &[(16, 8, UP), (24, 8, RIGHT)],
        ),
        (
            Projection::Rectilinear,
            &[
                (16, 8, AHEAD),
                (32, 8, [1.0, 0.0, 1.0]),
                (16, 0, [0.0, aspect, 1.0]),
            ],
        ),
        (
            Projection::CircularFisheye,
            &[(16, 8, AHEAD), (24, 8, RIGHT), (16, 0, UP)],
        ),
        (
            Projection::FullframeFisheye,
            &[(16, 8, AHEAD), (32, 8, [corner.sin(), 0.0, corner.cos()])],
        ),
        (
            Projection::Vedutismo,
            &[(16, 8, AHEAD), (32, 8, [1.0, 0.0, 1.0])],
        ),
        (
            Projection::TransverseVedutismo,
            &[(16, 8, UP), (32, 8, [1.0, 1.0, 0.0])],
        ),
        (
            Projection::Stereographic,
            &[(16, 8, AHEAD), (32, 8, RIGHT), (0, 8, LEFT)],
        ),
        (
            Projection::StereographicDown,
            &[(16, 8, DOWN), (32, 8, RIGHT)],
        ),
    ];
    for (projection, points) in cases {
        let editor = editor_for_projection(projection);
        for &(x, y, expected) in points {
            let got = world_direction_for_output_with_editor(&editor, &Matrix3::identity(), x, y);
            let expected = nalgebra::Vector3::from(expected).normalize();
            assert!(
                (got - expected).norm() < 1e-9,
                "{} at ({x},{y}): {got:?}, expected {expected:?}",
                projection.as_str()
            );
        }
    }
}

#[test]
fn projection_grid_hash_fixtures() {
    // Each case is a deterministic "golden" fixture for projection math.
    // If any of these hashes change, it likely indicates a change in projection semantics.
    let mut cases: Vec<(String, EditorState)> = Vec::new();

    // Defaults for all projections.
    for p in [
        Projection::Spherical,
        Projection::Cylindrical,
        Projection::Mercator,
        Projection::TransverseEquirectangular,
        Projection::TransverseCylindrical,
        Projection::TransverseMercator,
        Projection::Rectilinear,
        Projection::CircularFisheye,
        Projection::FullframeFisheye,
        Projection::Vedutismo,
        Projection::TransverseVedutismo,
        Projection::Stereographic,
        Projection::StereographicDown,
    ] {
        cases.push((format!("{}:default", p.as_str()), editor_for_projection(p)));
    }

    // Compression sweeps for projections that support it.
    for (p, field) in [
        (Projection::Spherical, "equirectangular"),
        (Projection::Cylindrical, "cylindrical"),
        (Projection::Mercator, "mercator"),
        (Projection::Vedutismo, "vedutismo"),
    ] {
        for (name, c) in [("min", 0.0), ("mid", 0.5), ("max", 1.0)] {
            let mut e = editor_for_projection(p);
            match field {
                "equirectangular" => e.projection_settings.equirectangular_compression = c,
                "cylindrical" => e.projection_settings.cylindrical_compression = c,
                "mercator" => e.projection_settings.mercator_compression = c,
                _ => e.projection_settings.vedutismo_compression = c,
            }
            cases.push((format!("{}:compression:{name}", p.as_str()), e));
        }
    }

    // Expected hashes are generated from a reference run and checked in.
    // If this test fails, update the expected value *intentionally*.
    let expected: std::collections::BTreeMap<&'static str, &'static str> = [
        // Intentionally exhaustive; keep keys stable.
        // If you add a new case, update this table.
        (
            "circular-fisheye:default",
            "671b646548e689db547b5f63f1533517219b501af4c3fa9881069c8626c22f2c",
        ),
        (
            "cylindrical:compression:max",
            "ea942cc8c83f7beee2a0e01681ca883f1f24569efeb359d83bd42ca1cad18495",
        ),
        (
            "cylindrical:compression:mid",
            "237606b6c6b6c5fac956e7202815fc74784b11aeca83af4447e6cbed94223ae6",
        ),
        (
            "cylindrical:compression:min",
            "d726c89a554f770e2a366156bbe4d1db85c4c0e973f1bb1001c74f1f273bc0cc",
        ),
        (
            "cylindrical:default",
            "d726c89a554f770e2a366156bbe4d1db85c4c0e973f1bb1001c74f1f273bc0cc",
        ),
        (
            "fullframe-fisheye:default",
            "0bf90896e8d22a1e3bfaa5e73f1fd0d9a7feef308132ce27ddb6d71593a07cf0",
        ),
        (
            "mercator:compression:max",
            "3b9c824fa00bf76819445d102d26aef9645e0c481c62a4b00b612c0818f1d311",
        ),
        (
            "mercator:compression:mid",
            "f9b3ea9a9d3644ba8c2e910d2d3cde1822e964a82f5e1cfda68da7e5cdc01b29",
        ),
        (
            "mercator:compression:min",
            "12b55ca33e11c82a41baf2f1dc0bd3347235d1bf748e897759d9d967281e54ed",
        ),
        (
            "mercator:default",
            "12b55ca33e11c82a41baf2f1dc0bd3347235d1bf748e897759d9d967281e54ed",
        ),
        (
            "rectilinear:default",
            "d1b2c3282a128624387e9a97edf0e2f022a0a8afa57a86c7d51042739d0abd85",
        ),
        (
            "spherical:compression:max",
            "cb2b0661cfea13cd4c786f42fcbb06d474f7ddfd891eff466ee40bcbc322b1cb",
        ),
        (
            "spherical:compression:mid",
            "d9c8a7b4e88e03414ff779a1511794fb9ac112e8f316f42288b4927618436308",
        ),
        (
            "spherical:compression:min",
            "7c2a95dc0119d09e0fe9978285375fe25a88f17e5fc6285caceee81a937c2701",
        ),
        (
            "spherical:default",
            "7c2a95dc0119d09e0fe9978285375fe25a88f17e5fc6285caceee81a937c2701",
        ),
        (
            "stereographic-down:default",
            "4bc1d6ed35dac6f6f7ea799d3f35bdd3fea2f62b0b54514f903b2dd1cd90d5f8",
        ),
        (
            "stereographic:default",
            "08debe2a51accc8b0402c4531171c57033168fcb948ccd9447340dea8e7f5568",
        ),
        (
            "transverse-cylindrical:default",
            "2fdaa81d140f58e04b6344dc62e4de260d05c6aa0cc8607bee5dd8023603c249",
        ),
        (
            "transverse-equirectangular:default",
            "12b10833834fe738e7fa9ef6a39fb74a2ac456ea23247a68d7cfa0292e2b3bfb",
        ),
        (
            "transverse-mercator:default",
            "69b0905e0d2b47b4961241bd0955179f67f1ffd11ce961593e166ef6ada8e235",
        ),
        (
            "transverse-vedutismo:default",
            "74957f3a6c14d49ce6735e7a2c2195031f4ba4780b59ef8a0c1f2291795ff6b1",
        ),
        (
            "vedutismo:compression:max",
            "6857b19c1fe407c0d1ad4861dbf6b3befa97eaef9bc9f6d0efb900552369c743",
        ),
        (
            "vedutismo:compression:mid",
            "c254a317b8c96c5d7114065bbd3c4210998f38199bbf1d5d0d96cc025b6db70c",
        ),
        (
            "vedutismo:compression:min",
            "d1b2c3282a128624387e9a97edf0e2f022a0a8afa57a86c7d51042739d0abd85",
        ),
        (
            "vedutismo:default",
            "d1b2c3282a128624387e9a97edf0e2f022a0a8afa57a86c7d51042739d0abd85",
        ),
    ]
    .into_iter()
    .collect();

    let mut missing_or_changed: Vec<String> = Vec::new();
    for (id, editor) in cases {
        let got = hash_projection_grid(&editor);
        match expected.get(id.as_str()) {
            None => {
                missing_or_changed.push(format!("(\"{id}\", \"{got}\"),"));
            }
            Some(&want) if want != got => {
                missing_or_changed.push(format!("(\"{id}\", \"{got}\"), // was {want}",));
            }
            _ => {}
        }
    }
    if !missing_or_changed.is_empty() {
        panic!(
            "projection fixture table needs update ({} entries):\n{}",
            missing_or_changed.len(),
            missing_or_changed.join("\n")
        );
    }
}
