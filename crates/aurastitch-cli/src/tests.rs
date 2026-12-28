use super::*;
use clap::Parser;

/// `Cli::try_parse_from` walks this CLI's full derive tree (the
/// flattened `StitchArgs` plus every subcommand variant, hundreds of
/// args) and runs deep in debug builds; a few parse tests sit just
/// under the default test-thread stack limit and overflow as `Command`
/// grows. Run the parse itself on a big-stack thread; the parsed `Cli`
/// moves back through the join handle, and the caller's subsequent
/// destructuring stays cheap.
fn try_parse_from_big_stack(argv: &[&str]) -> Cli {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || Cli::try_parse_from(argv).unwrap())
        .expect("spawn big-stack parse thread")
        .join()
        .expect("big-stack parse thread panicked")
}

#[test]
fn batch_job_scratch_dir_disambiguates_same_stem_projects() {
    let mk = |project_path: &str| aurastitch_batch::BatchJob {
        id: String::new(),
        name: String::new(),
        project_path: PathBuf::from(project_path),
        output_dir: PathBuf::from("/tmp/out"),
        template_path: None,
        inputs: Vec::new(),
        output_name: None,
        format: None,
        run_align_before: None,
        delete_project_after: None,
    };
    let root = Path::new("/tmp/scratch");
    let a = batch_job_scratch_dir(root, &mk("/jobs/a/project.json"));
    let b = batch_job_scratch_dir(root, &mk("/jobs/b/project.json"));
    assert_ne!(a, b, "same-stem projects must not share a scratch dir");
    assert_eq!(a.parent(), Some(root));

    let with_id = aurastitch_batch::BatchJob {
        id: "abc123".to_string(),
        ..mk("/jobs/other/project.json")
    };
    assert_eq!(
        batch_job_scratch_dir(root, &with_id),
        root.join("abc123"),
        "non-empty ids are used verbatim"
    );
}

#[test]
fn batch_job_scratch_dir_is_deterministic() {
    let job = aurastitch_batch::BatchJob {
        id: String::new(),
        name: String::new(),
        project_path: PathBuf::from("/jobs/a/project.json"),
        output_dir: PathBuf::from("/tmp/out"),
        template_path: None,
        inputs: Vec::new(),
        output_name: None,
        format: None,
        run_align_before: None,
        delete_project_after: None,
    };
    let a = batch_job_scratch_dir(Path::new("/tmp/scratch"), &job);
    let b = batch_job_scratch_dir(Path::new("/tmp/scratch"), &job);
    assert_eq!(a, b);
}

#[test]
fn parses_backcompat_stitch_flags() {
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "--input",
        "a.ppm",
        "b.ppm",
        "--output",
        "o.png",
    ]);
    assert!(cli.command.is_none());
    assert_eq!(cli.stitch.input.len(), 2);
    assert_eq!(
        cli.stitch.output.as_deref(),
        Some(std::path::Path::new("o.png"))
    );
    // New stitches seam like every new project (for_new_capture).
    assert_eq!(cli.stitch.seam, "on");
    assert_eq!(cli.stitch.seam_mode, "graphcut");
    assert_eq!(cli.stitch.seam_align, "on");
    assert_eq!(cli.stitch.seam_level, "on");
}

#[test]
fn parses_cache_subcommand() {
    // Parse through the big-stack helper: the full Cli derive tree can
    // overflow the default test-thread stack in debug builds.
    try_parse_from_big_stack(&["aurastitch", "cache", "stats"]);
}

#[test]
fn collect_crash_bundle_entries_reads_newest_reports_from_config_dir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path();
    for i in 0..2u64 {
        // Distinct stamps: RFC3339 truncates trailing zeros, so
        // same-millisecond filenames can sort ambiguously (see
        // aurastitch_diagnostics::crash tests).
        std::thread::sleep(std::time::Duration::from_millis(2));
        let payload = Box::new(format!("cli-bundle boom {i}")) as Box<dyn std::any::Any + Send>;
        aurastitch_diagnostics::crash::write_crash_report(config, "9.9.9", None, &*payload, None)
            .expect("seed crash report");
    }

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    collect_crash_bundle_entries_from(config, &mut entries);
    assert_eq!(entries.len(), 2, "newest 5 budget, 2 written");
    assert!(
        entries[0].0.starts_with("crashes/crash-"),
        "bundle name: {}",
        entries[0].0
    );
    let text = String::from_utf8(entries[0].1.clone()).expect("utf8 record");
    assert!(text.contains("aurastitch.crash.v1"));
    assert!(text.contains("9.9.9"), "app version rides along");
}

#[test]
fn collect_crash_bundle_entries_tolerates_missing_config_dir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    collect_crash_bundle_entries_from(&dir.path().join("no-such-config"), &mut entries);
    assert!(entries.is_empty());
}

#[test]
fn raw_nr_flag_defaults_to_off_and_bare_keeps_legacy_meaning() {
    // Absent: the flag defaults to "off" (no noise reduction).
    let cli = try_parse_from_big_stack(&["aurastitch", "--input", "a.ppm", "--output", "o.png"]);
    assert_eq!(cli.stitch.raw_nr, "off");
    assert_eq!(cli.stitch.raw_ca, "off");
    assert!(cli.stitch.raw_ca_scales.is_none());
    assert!(!cli.stitch.raw_highlight_recovery);

    // Bare `--raw-nr` keeps the historical meaning (legacy median filter).
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "--input",
        "a.ppm",
        "--raw-nr",
        "--output",
        "o.png",
    ]);
    assert_eq!(cli.stitch.raw_nr, "legacy");
    // Same for `--raw-ca`.
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "--input",
        "a.ppm",
        "--raw-ca",
        "--output",
        "o.png",
    ]);
    assert_eq!(cli.stitch.raw_ca, "legacy");

    // Valued forms.
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "--input",
        "a.ppm",
        "--raw-nr",
        "medium",
        "--raw-ca=adaptive",
        "--raw-highlight-recovery",
        "--output",
        "o.png",
    ]);
    assert_eq!(cli.stitch.raw_nr, "medium");
    assert_eq!(cli.stitch.raw_ca, "adaptive");
    assert!(cli.stitch.raw_highlight_recovery);

    // Unknown values are rejected by the strict dispatch-time parser,
    // never silently mapped to a default (clap itself takes any string
    // because the flag must also accept the bare historical form).
    let err = raw_preprocess_from_args("banana", "off", None, false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("off|legacy|low|medium|high"), "{err}");
    let err = raw_preprocess_from_args("off", "banana", None, false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("off|legacy|adaptive|manual"), "{err}");
}

#[test]
fn raw_preprocess_parser_maps_flags_onto_params() {
    use aurastitch_core::raw::{RawCaMode, RawNoiseReduction, RawPreprocessParams};

    // All-default flags -> serde-default params (byte-stable projects).
    let default = raw_preprocess_from_args("off", "off", None, false).unwrap();
    assert_eq!(default, RawPreprocessParams::default());

    // `legacy` = the historical median filter (old bare `--raw-nr`).
    let legacy = raw_preprocess_from_args("legacy", "legacy", None, false).unwrap();
    assert!(legacy.noise_reduction);
    assert_eq!(legacy.noise_reduction_strength, RawNoiseReduction::Legacy);
    assert!(legacy.ca_removal);
    assert_eq!(legacy.ca_mode, RawCaMode::LegacyFixed);

    // Explicit strength levels select the bilateral filter.
    let high = raw_preprocess_from_args("high", "off", None, false).unwrap();
    assert_eq!(high.noise_reduction_strength, RawNoiseReduction::High);
    assert!(high.noise_reduction);
    assert!(!high.ca_removal);
    assert_eq!(high.ca_mode, RawCaMode::LegacyFixed);

    // Adaptive CA.
    let adaptive = raw_preprocess_from_args("off", "adaptive", None, false).unwrap();
    assert!(!adaptive.noise_reduction);
    assert!(adaptive.ca_removal);
    assert_eq!(adaptive.ca_mode, RawCaMode::Adaptive);

    // Manual CA requires scales, and the offsets are added to 1.0.
    let manual = raw_preprocess_from_args("off", "manual", Some("0.0005,-0.0005"), false).unwrap();
    assert_eq!(manual.ca_mode, RawCaMode::Manual);
    assert!((manual.ca_manual_scales.r - 0.0005).abs() < 1e-12);
    assert!((manual.ca_manual_scales.b + 0.0005).abs() < 1e-12);

    // Highlight recovery.
    let hr = raw_preprocess_from_args("low", "off", None, true).unwrap();
    assert!(hr.highlight_recovery);
    assert_eq!(hr.noise_reduction_strength, RawNoiseReduction::Low);
}

#[test]
fn raw_preprocess_parser_rejects_invalid_combinations() {
    // manual without scales.
    let err = raw_preprocess_from_args("off", "manual", None, false)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("--raw-ca manual requires --raw-ca-scales"),
        "{err}"
    );

    // Scales without manual.
    let err = raw_preprocess_from_args("off", "adaptive", Some("0.1,0.1"), false)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("--raw-ca-scales requires --raw-ca manual"),
        "{err}"
    );

    // Malformed scales.
    for bad in [
        "0.1",
        "0.1,abc",
        "0.1,0.1,0.1",
        "inf,0.1",
        "nan,0.1",
        ",0.1",
    ] {
        let err = raw_preprocess_from_args("off", "manual", Some(bad), false);
        assert!(err.is_err(), "expected '{bad}' to be rejected");
    }

    // Unknown enum values.
    assert!(parse_raw_noise_reduction("banana").is_err());
    assert!(parse_raw_ca_mode("banana").is_err());
}

#[test]
fn raw_preprocess_opt_from_args_is_none_only_when_all_flags_default() {
    assert!(raw_preprocess_opt_from_args("off", "off", None, false)
        .unwrap()
        .is_none());
    assert!(raw_preprocess_opt_from_args("low", "off", None, false)
        .unwrap()
        .is_some());
    // Bare `--raw-nr` (legacy) is an explicit choice.
    assert!(raw_preprocess_opt_from_args("legacy", "off", None, false)
        .unwrap()
        .is_some());
    assert!(raw_preprocess_opt_from_args("off", "off", None, true)
        .unwrap()
        .is_some());
}

#[test]
fn parses_raw_flags_on_align_and_stitch_subcommands() {
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "align",
        "-i",
        "a.png",
        "-i",
        "b.png",
        "-o",
        "out.json",
        "--raw-nr",
        "medium",
        "--raw-ca",
        "manual",
        "--raw-ca-scales",
        "0.0005,-0.0005",
        "--raw-highlight-recovery",
    ]);
    let Command::Align {
        raw_nr,
        raw_ca,
        raw_ca_scales,
        raw_highlight_recovery,
        ..
    } = cli.command.unwrap()
    else {
        panic!("expected align subcommand");
    };
    assert_eq!(raw_nr, "medium");
    assert_eq!(raw_ca, "manual");
    assert_eq!(raw_ca_scales.as_deref(), Some("0.0005,-0.0005"));
    assert!(raw_highlight_recovery);

    // Bare flags work on the subcommands too.
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "stitch",
        "-i",
        "a.png",
        "-i",
        "b.png",
        "--out",
        "o.png",
        "--raw-nr",
        "--raw-ca",
    ]);
    let Command::Stitch { raw_nr, raw_ca, .. } = cli.command.unwrap() else {
        panic!("expected stitch subcommand");
    };
    assert_eq!(raw_nr, "legacy");
    assert_eq!(raw_ca, "legacy");
}

#[test]
fn parses_semantic_mask_suggest_flag() {
    let parsed = try_parse_from_big_stack(&[
        "aurastitch",
        "--input",
        "a.ppm",
        "b.ppm",
        "--output",
        "o.png",
        "--mask-suggest-out",
        "masks_out",
        "--mask-suggest-semantic-plugin",
        "semantic:empty-v1",
    ]);
    assert_eq!(
        parsed.stitch.mask_suggest_semantic_plugin.as_deref(),
        Some("semantic:empty-v1")
    );
}

#[test]
fn split_cap_bytes_per_job_splits_across_workers() {
    assert_eq!(split_cap_bytes_per_job(None, 4), None);
    assert_eq!(split_cap_bytes_per_job(Some(100), 4), Some(25));
    assert_eq!(split_cap_bytes_per_job(Some(100), 1), Some(100));
    assert_eq!(split_cap_bytes_per_job(Some(100), 0), Some(100));
}

#[test]
fn plan_batch_cpu_limits_caps_workers_and_inner_threads() {
    assert_eq!(
        plan_batch_cpu_limits(6, 0, Some(4)),
        BatchCpuPlan {
            effective_workers: 4,
            effective_inner_threads: 1,
        }
    );
    assert_eq!(
        plan_batch_cpu_limits(2, 8, Some(6)),
        BatchCpuPlan {
            effective_workers: 2,
            effective_inner_threads: 3,
        }
    );
    assert_eq!(
        plan_batch_cpu_limits(3, 0, None),
        BatchCpuPlan {
            effective_workers: 3,
            effective_inner_threads: 0,
        }
    );
}

#[test]
fn mask_image_to_rgb8_maps_channels_correctly() {
    let mask = aurastitch_core::render::MaskImage {
        width: 2,
        height: 1,
        values: vec![1, 2, 3, 4, 5, 6],
    };
    let img = mask_image_to_rgb8(&mask).unwrap();
    assert_eq!(img.get_pixel(0, 0).0, [1, 2, 3]);
    assert_eq!(img.get_pixel(1, 0).0, [4, 5, 6]);
}

#[test]
fn sanitize_id_for_filename_is_ascii_safe() {
    assert_eq!(
        sanitize_id_for_filename("semantic:foo-v1"),
        "semantic_foo-v1"
    );
    assert_eq!(sanitize_id_for_filename("  a/b:c  "), "a_b_c");
}

#[test]
fn parse_hdr_sample_format_accepts_aliases() {
    assert_eq!(
        parse_hdr_sample_format("float16").unwrap(),
        aurastitch_core::export::options::HdrSampleFormat::Float16
    );
    assert_eq!(
        parse_hdr_sample_format("half").unwrap(),
        aurastitch_core::export::options::HdrSampleFormat::Float16
    );
    assert_eq!(
        parse_hdr_sample_format("32f").unwrap(),
        aurastitch_core::export::options::HdrSampleFormat::Float32
    );
}

#[test]
fn parse_tiff_and_exr_options_match_epic_defaults() {
    let tiff = parse_tiff_opts(
        "zip",
        "auto",
        aurastitch_core::export::options::HdrSampleFormat::Float16,
        None,
    )
    .unwrap();
    assert_eq!(
        tiff.compression,
        aurastitch_core::export::options::TiffCompression::Deflate
    );
    assert_eq!(
        tiff.hdr_sample_format,
        aurastitch_core::export::options::HdrSampleFormat::Float16
    );
    assert_eq!(tiff.dng_f16_baseline_exposure_shift, None);

    let exr = parse_exr_opts("piz").unwrap();
    assert_eq!(
        exr.compression,
        aurastitch_core::export::options::ExrCompression::Piz
    );
}

#[test]
fn parse_dng_f16_shift_accepts_auto_off_and_fixed_range() {
    // auto / omitted == None (data-dependent policy).
    assert_eq!(parse_dng_f16_shift("auto").unwrap(), None);
    assert_eq!(parse_dng_f16_shift("AUTO").unwrap(), None);
    assert_eq!(parse_dng_f16_shift(" Auto ").unwrap(), None);
    // off == Some(0): workaround disabled, byte-identical legacy writer.
    assert_eq!(parse_dng_f16_shift("off").unwrap(), Some(0));
    assert_eq!(parse_dng_f16_shift("OFF").unwrap(), Some(0));
    // Fixed shifts span 1..=16 and tolerate surrounding whitespace.
    assert_eq!(parse_dng_f16_shift("1").unwrap(), Some(1));
    assert_eq!(parse_dng_f16_shift("16").unwrap(), Some(16));
    assert_eq!(parse_dng_f16_shift(" 2 ").unwrap(), Some(2));
}

#[test]
fn parse_dng_f16_shift_rejects_out_of_range_and_non_numeric() {
    for bad in ["0", "17", "255", "-1", "abc", "", "2.5"] {
        let err = parse_dng_f16_shift(bad)
            .err()
            .unwrap_or_else(|| panic!("expected rejection for {bad:?}"));
        assert!(
            err.to_string().contains("--dng-f16-shift"),
            "error for {bad:?} must name the flag: {err}"
        );
    }
    // Boundary errors are actionable about the accepted range.
    let err = parse_dng_f16_shift("17").unwrap_err();
    assert!(
        err.to_string().contains("1..=16"),
        "range error must state 1..=16: {err}"
    );
}

#[test]
fn parse_tiff_opts_threads_dng_f16_shift_into_tiff_options() {
    let off = parse_tiff_opts(
        "zip",
        "auto",
        aurastitch_core::export::options::HdrSampleFormat::Float16,
        parse_dng_f16_shift("off").unwrap(),
    )
    .unwrap();
    assert_eq!(off.dng_f16_baseline_exposure_shift, Some(0));

    let fixed = parse_tiff_opts(
        "zip",
        "auto",
        aurastitch_core::export::options::HdrSampleFormat::Float16,
        parse_dng_f16_shift("3").unwrap(),
    )
    .unwrap();
    assert_eq!(fixed.dng_f16_baseline_exposure_shift, Some(3));
}

#[test]
fn export_command_parses_half_float_and_exr_compression_flags() {
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "export",
        "--project",
        "project.json",
        "--out",
        "out.exr",
        "--format",
        "tiff16f",
        "--compression",
        "zip",
        "--hdr-sample-format",
        "float16",
        "--exr-compression",
        "piz",
    ]);

    match cli.command.unwrap() {
        Command::Export {
            format,
            compression,
            hdr_sample_format,
            exr_compression,
            ..
        } => {
            assert_eq!(format.as_deref(), Some("tiff16f"));
            assert_eq!(compression, "zip");
            assert_eq!(hdr_sample_format, "float16");
            assert_eq!(exr_compression, "piz");
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn dng_f16_shift_flag_parses_on_export_stitch_and_legacy_top_level() {
    // Export subcommand.
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "export",
        "--project",
        "project.json",
        "--out",
        "out.dng",
        "--format",
        "dng",
        "--dng-f16-shift",
        "off",
    ]);
    match cli.command.unwrap() {
        Command::Export { dng_f16_shift, .. } => {
            assert_eq!(dng_f16_shift.as_deref(), Some("off"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // Stitch subcommand.
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "stitch",
        "--input",
        "a.png",
        "--input",
        "b.png",
        "--out",
        "out.dng",
        "--dng-f16-shift",
        "2",
    ]);
    match cli.command.unwrap() {
        Command::Stitch { dng_f16_shift, .. } => {
            assert_eq!(dng_f16_shift.as_deref(), Some("2"));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // Legacy flattened top-level stitch args (no subcommand).
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "--dng-f16-shift",
        "16",
        "--input",
        "a.png",
        "--input",
        "b.png",
        "--output",
        "out.dng",
    ]);
    assert_eq!(cli.stitch.dng_f16_shift.as_deref(), Some("16"));

    // Omitted everywhere == auto (None).
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "export",
        "--project",
        "project.json",
        "--out",
        "out.dng",
        "--format",
        "dng",
    ]);
    match cli.command.unwrap() {
        Command::Export { dng_f16_shift, .. } => assert!(dng_f16_shift.is_none()),
        other => panic!("unexpected command: {other:?}"),
    }
    let defaults = stitch_arg_defaults();
    assert!(defaults.dng_f16_shift.is_none());
}

#[test]
fn exposure_fusion_flags_parse_on_stitch_subcommand() {
    // The three flags land on the subcommand variant with the algorithm
    // value carried through (validation/parse into the enum happens at
    // dispatch, like the flattened flow's run_stitch).
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "stitch",
        "--input",
        "a.png",
        "--input",
        "b.png",
        "--exposure-fusion",
        "--exposure-fusion-algorithm",
        "ptgui12",
        "--out",
        "x.png",
    ]);
    match cli.command.unwrap() {
        Command::Stitch {
            exposure_fusion,
            exposure_fusion_single,
            exposure_fusion_algorithm,
            ..
        } => {
            assert!(exposure_fusion);
            assert!(!exposure_fusion_single);
            assert_eq!(exposure_fusion_algorithm, "ptgui12");
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // --exposure-fusion-single parses too (render-time it only has an
    // effect together with --exposure-fusion, mirroring StitchArgs
    // which carries no clap `requires` wiring for it).
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "stitch",
        "--input",
        "a.png",
        "--input",
        "b.png",
        "--exposure-fusion",
        "--exposure-fusion-single",
        "--out",
        "x.png",
    ]);
    match cli.command.unwrap() {
        Command::Stitch {
            exposure_fusion,
            exposure_fusion_single,
            ..
        } => {
            assert!(exposure_fusion);
            assert!(exposure_fusion_single);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // Omitted everywhere: the same defaults as the flattened flow.
    let cli = try_parse_from_big_stack(&[
        "aurastitch",
        "stitch",
        "--input",
        "a.png",
        "--input",
        "b.png",
        "--out",
        "x.png",
    ]);
    match cli.command.unwrap() {
        Command::Stitch {
            exposure_fusion,
            exposure_fusion_single,
            exposure_fusion_algorithm,
            ..
        } => {
            assert!(!exposure_fusion);
            assert!(!exposure_fusion_single);
            assert_eq!(exposure_fusion_algorithm, "default");
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn external_editor_approval_rejects_unapproved_and_changed_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("editor-bin");
    std::fs::write(&exe, b"v1").unwrap();
    let mut editor = aurastitch_project::external_tools::ExternalEditorV1 {
        id: "editor".to_string(),
        name: "Editor".to_string(),
        executable: exe.clone(),
        args: vec![],
        approved: false,
        approved_at: None,
        last_verified_version: None,
        executable_sha256: None,
    };

    // Unapproved -> rejected.
    assert!(validate_external_editor_approval(&editor).is_err());

    // Approved but no stored fingerprint -> rejected (forces re-approval to capture hash).
    editor.approved = true;
    let err = validate_external_editor_approval(&editor).unwrap_err();
    assert!(
        err.to_string().contains("no stored executable fingerprint"),
        "err={err:#}"
    );

    // Approved with matching fingerprint -> accepted.
    editor.executable_sha256 = Some(sha256_file_hex(&exe).unwrap());
    validate_external_editor_approval(&editor).unwrap();

    // Approved but fingerprint differs -> rejected.
    std::fs::write(&exe, b"v2").unwrap();
    let err = validate_external_editor_approval(&editor).unwrap_err();
    assert!(
        err.to_string().contains("fingerprint changed"),
        "err={err:#}"
    );
}
