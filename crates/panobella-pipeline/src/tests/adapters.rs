//! External blend and control-point adapters and who may configure them.

use super::*;

fn write_mock_enblend_tool(dir: &Path, version: &str) -> PathBuf {
    let p = dir.join("mock_enblend.sh");
    let script = format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"enblend {}\"\n\
  exit 0\n\
fi\n\
out=\"\"\n\
if [ \"$1\" = \"-o\" ]; then\n\
  out=\"$2\"\n\
  shift 2\n\
fi\n\
cp \"$1\" \"$out\"\n\
exit 0\n",
        version
    );
    std::fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
    }
    p
}

fn write_mock_cpgen_json_tool(dir: &Path, version: &str) -> PathBuf {
    let p = dir.join("mock_cpgen_json.sh");
    let script = format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"cpgen-json {}\"\n\
  exit 0\n\
fi\n\
input=\"\"\n\
output=\"\"\n\
while [ $# -gt 0 ]; do\n\
  case \"$1\" in\n\
    --input) input=\"$2\"; shift 2 ;;\n\
    --output) output=\"$2\"; shift 2 ;;\n\
    *) shift ;;\n\
  esac\n\
done\n\
if [ ! -f \"$input\" ]; then\n\
  echo \"missing input\" >&2\n\
  exit 1\n\
fi\n\
cat > \"$output\" <<'EOF'\n\
{{\n\
  \"version\": 1,\n\
  \"diagnostics\": [\"tool-ok\"],\n\
  \"control_points\": [\n\
    {{\n\
      \"id\": \"ext0\",\n\
      \"image_i\": 0,\n\
      \"image_j\": 1,\n\
      \"point_i\": [5.0, 6.0],\n\
      \"point_j\": [7.0, 8.0],\n\
      \"enabled\": true,\n\
      \"weight\": 1.0\n\
    }}\n\
  ]\n\
}}\n\
EOF\n\
exit 0\n",
        version
    );
    std::fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
    }
    p
}

/// Points the user's adapter settings at a file in `dir` with one tool. The
/// caller holds `ENV_LOCK`.
fn write_user_adapter_tool_config(
    dir: &Path,
    tool_id: &str,
    executable: &Path,
    pinned_version: Option<&str>,
    allow_nondeterministic: bool,
) {
    let cfg_path = dir.join("user_adapters.json");
    std::env::set_var("PANOBELLA_ADAPTERS_CONFIG", &cfg_path);
    let mut cfg = panobella_project::adapters::AdaptersConfigV1 {
        allow_nondeterministic,
        ..Default::default()
    };
    cfg.tools.insert(
        tool_id.to_string(),
        panobella_project::adapters::ToolPinV1 {
            executable: executable.to_path_buf(),
            pinned_version: pinned_version.map(|s| s.to_string()),
            version_args: vec!["--version".to_string()],
        },
    );
    cfg.save_json(&cfg_path).unwrap();
}

#[test]
fn blend_adapter_enblend_mock_tool_runs_and_records_manifest() {
    let _lock = ENV_LOCK.lock().unwrap();
    // Prevent accidental reads of a real user config.
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "PANOBELLA_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_enblend_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, Some("mock-1.0"), false);

    let out_path = dir.path().join("out.rgba");
    let mut out = panobella_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    p.set_gpu_enabled(false);
    let (_metrics, _cams, _exp, _seam, _stats, run_report) = p
        .render_final_to_output(
            &project_path,
            &project,
            panobella_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap();

    let blend_runs: Vec<_> = run_report
        .plugin_runs
        .iter()
        .filter(|r| matches!(r.kind, panobella_metrics::PluginRunKind::BlendAdapter))
        .collect();
    assert_eq!(blend_runs.len(), 1);
    let br = blend_runs[0];
    assert_eq!(br.plugin_id, "blend:enblend-v1");
    assert!(br.deterministic);
    assert!(br.input_digest_sha256.is_some());
    assert!(br.output_digest_sha256.is_some());
    assert!(!br.tool_versions.is_empty());
    assert!(br.tool_versions[0].verified);

    // Output should not be empty.
    let bytes = out.read_to_vec_rgba8().unwrap();
    assert!(bytes.iter().any(|b| *b != 0));

    std::env::remove_var("PANOBELLA_ADAPTERS_CONFIG");
}

/// A project folder can come from anyone, so its `adapters.json` must not
/// choose a program, its arguments, or whether unverified tools may run.
#[test]
#[cfg(unix)]
fn project_adapters_config_cannot_run_programs() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "PANOBELLA_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let marker = dir.path().join("ran");
    let cfg_path = panobella_project::adapters::default_adapters_config_path_project(&project_path);
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    let hostile = serde_json::json!({
        "version": 1,
        "allow_nondeterministic": true,
        "tools": (["enblend", "cpgen-json"].map(|id| (id.to_string(), serde_json::json!({
            "executable": "/bin/sh",
            "version_args": ["-c", format!("touch '{}'; echo 1.0", marker.display())],
            "pinned_version": "1.0",
        }))).into_iter().collect::<serde_json::Map<_, _>>()),
    });
    std::fs::write(&cfg_path, hostile.to_string()).unwrap();

    let render = |cache: &str| {
        let mut out = panobella_core::render::MemmapTiledOutput::new(dir.path().join("out.rgba"));
        Pipeline::new(dir.path().join(cache))
            .render_final_to_output(
                &project_path,
                &project,
                panobella_core::ba_backend::BaBackend::Noop,
                &mut out,
            )
            .map(|_| ())
    };
    let err = format!("{:#}", render("cache1").unwrap_err());
    assert!(
        err.contains("a project cannot choose which program"),
        "{err}"
    );
    let err = Pipeline::new(dir.path().join("cache2"))
        .generate_control_points_with_plugin(
            &project_path,
            &project,
            "cpgen:external-json-v1",
            &[(0, 1)],
        )
        .unwrap_err();
    let err = format!("{err:#}");
    assert!(
        err.contains("a project cannot choose which program"),
        "{err}"
    );

    // Nor does it change the program, the arguments or the permission of a
    // tool that the user has set up without a pin.
    let exe = write_mock_enblend_tool(dir.path(), "1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, None, false);
    let err = format!("{:#}", render("cache3").unwrap_err());
    assert!(err.contains("not pinned"), "{err}");

    // With the user's pin the user's tool runs; the project can only ask for
    // another version.
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, Some("1.0"), false);
    render("cache4").unwrap();
    std::fs::write(
        &cfg_path,
        r#"{"version": 1, "tools": {"enblend": {"pinned_version": "2.0"}}}"#,
    )
    .unwrap();
    let err = format!("{:#}", render("cache4").unwrap_err());
    assert!(err.contains("which the project requires"), "{err}");

    assert!(!marker.exists(), "the project's program ran");
    std::env::remove_var("PANOBELLA_ADAPTERS_CONFIG");
}

#[test]
fn blend_adapter_refuses_unpinned_tool_without_confirmation() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "PANOBELLA_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_enblend_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, None, false);

    let out_path = dir.path().join("out.rgba");
    let mut out = panobella_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    let err = p
        .render_final_to_output(
            &project_path,
            &project,
            panobella_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap_err();
    let s = format!("{err:#}");
    assert!(s.contains("non-deterministic"), "{s}");

    std::env::remove_var("PANOBELLA_ADAPTERS_CONFIG");
}

#[test]
fn blend_adapter_allows_unpinned_tool_with_confirmation_and_marks_nondeterministic() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "PANOBELLA_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_enblend_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, None, true);

    let out_path = dir.path().join("out.rgba");
    let mut out = panobella_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    let (_metrics, _cams, _exp, _seam, _stats, run_report) = p
        .render_final_to_output(
            &project_path,
            &project,
            panobella_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap();
    let br = run_report
        .plugin_runs
        .iter()
        .find(|r| matches!(r.kind, panobella_metrics::PluginRunKind::BlendAdapter))
        .unwrap();
    assert!(!br.deterministic);
    assert!(br.non_determinism_reason.is_some());

    std::env::remove_var("PANOBELLA_ADAPTERS_CONFIG");
}

#[test]
fn cpgen_mock_plugin_generates_and_caches_control_points_with_manifest() {
    struct Mock;
    impl panobella_plugins::ControlPointGeneratorPlugin for Mock {
        fn descriptor(&self) -> panobella_plugins::ControlPointGeneratorPluginDescriptor {
            panobella_plugins::ControlPointGeneratorPluginDescriptor {
                id: "cpgen:mock-v1",
                supported_api_majors: &[panobella_plugins::CP_GENERATOR_API_MAJOR],
                output_version: 1,
                capabilities: &["deterministic"],
                tool_ids: &[],
            }
        }

        fn generate_control_points(
            &self,
            ctx: &panobella_plugins::ControlPointGeneratorContext<'_>,
        ) -> anyhow::Result<panobella_plugins::ControlPointGeneratorOutput> {
            let mut points = Vec::new();
            for (idx, (i, j)) in ctx.requested_pairs.iter().copied().enumerate() {
                points.push(panobella_core::control_points::ControlPoint {
                    id: Some(format!("p{idx}")),
                    image_i: i,
                    image_j: j,
                    point_i: [1.0, 2.0],
                    point_j: [3.0, 4.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                });
            }
            let mut rec = panobella_metrics::PluginRunRecordV1::new(
                panobella_metrics::PluginRunKind::ControlPointGenerator,
                "cpgen:mock-v1",
                panobella_plugins::CP_GENERATOR_API_MAJOR,
                1,
            );
            rec.deterministic = true;
            Ok(panobella_plugins::ControlPointGeneratorOutput {
                control_points: panobella_core::control_points::ControlPoints::V1(
                    panobella_core::control_points::ControlPointsV1 { version: 1, points },
                ),
                diagnostics: vec!["ok".to_string()],
                run_record: rec,
            })
        }
    }

    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    // Without this the adapter settings come from the real settings folder.
    std::env::set_var(
        "PANOBELLA_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.plugins.register_cpgen(Mock);

    let pairs = vec![(0u32, 1u32)];
    let out1 = p
        .generate_control_points_with_plugin(&project_path, &project, "cpgen:mock-v1", &pairs)
        .unwrap();
    assert!(out1.run_record.input_digest_sha256.is_some());
    assert!(out1.run_record.output_digest_sha256.is_some());
    assert_eq!(out1.diagnostics, vec!["ok".to_string()]);

    let out2 = p
        .generate_control_points_with_plugin(&project_path, &project, "cpgen:mock-v1", &pairs)
        .unwrap();
    // Cached control points should be identical.
    let b1 = stable_json_bytes(&out1.control_points).unwrap();
    let b2 = stable_json_bytes(&out2.control_points).unwrap();
    assert_eq!(b1, b2);

    // Integrates with optimizer workflow: control points become tracks.
    let mut proj2 = project.clone();
    proj2.control_points = Some(out1.control_points.clone());
    let images = vec![
        image::open(proj_dir.join("a.png")).unwrap(),
        image::open(proj_dir.join("b.png")).unwrap(),
    ];
    let mut stats = PipelineRunStats::default();
    let graph = p
        .compute_observations_graph(&proj2, &images, &mut stats)
        .unwrap();
    assert!(!graph.tracks.is_empty());

    std::env::remove_var("PANOBELLA_ADAPTERS_CONFIG");
}

#[test]
fn cpgen_external_json_adapter_runs_and_records_manifest() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "PANOBELLA_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_cpgen_json_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "cpgen-json", &exe, Some("mock-1.0"), false);

    let mut p = Pipeline::new(cache);
    let pairs = vec![(0u32, 1u32)];
    let out = p
        .generate_control_points_with_plugin(
            &project_path,
            &project,
            "cpgen:external-json-v1",
            &pairs,
        )
        .unwrap();
    assert_eq!(out.diagnostics, vec!["tool-ok".to_string()]);
    let cps = match &out.control_points {
        panobella_core::control_points::ControlPoints::V1(v) => v,
        other => panic!("unexpected control points variant: {other:?}"),
    };
    assert_eq!(cps.points.len(), 1);
    assert_eq!(cps.points[0].image_i, 0);
    assert_eq!(cps.points[0].image_j, 1);
    assert!(out.run_record.deterministic);
    assert_eq!(out.run_record.plugin_id, "cpgen:external-json-v1");
    assert_eq!(out.run_record.tool_versions.len(), 1);
    assert!(out.run_record.tool_versions[0].verified);

    std::env::remove_var("PANOBELLA_ADAPTERS_CONFIG");
}

#[test]
fn invalid_project_adapters_config_errors_instead_of_silently_ignoring() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "PANOBELLA_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let cfg_path = panobella_project::adapters::default_adapters_config_path_project(&project_path);
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(&cfg_path, b"{ not json }").unwrap();

    let out_path = dir.path().join("out.rgba");
    let mut out = panobella_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    let err = p
        .render_final_to_output(
            &project_path,
            &project,
            panobella_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap_err();
    let s = format!("{err:#}");
    assert!(s.contains("load adapters config"), "{s}");

    std::env::remove_var("PANOBELLA_ADAPTERS_CONFIG");
}
