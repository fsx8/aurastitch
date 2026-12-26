fn main() {
    // Icon assets are real, committed files (icons/icon.svg is the canonical
    // source; the raster set is generated with `pnpm tauri icon`). If the icon
    // ever changes, regenerate the set from that SVG rather than hand-editing
    // individual PNGs/ico/icns.
    ensure_cli_resource();
    tauri_build::build()
}

fn ensure_cli_resource() {
    let manifest_dir =
        std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let workspace_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(std::path::Path::to_path_buf);
    let Some(workspace_root) = workspace_root else {
        return;
    };

    let target = std::env::var("TARGET").unwrap_or_default();
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    if target.is_empty() {
        return;
    }

    let exe_name = if target.contains("windows") {
        "aurastitch-cli.exe"
    } else {
        "aurastitch-cli"
    };
    let out_dir = manifest_dir.join("gen").join("resources");
    let out = out_dir.join(exe_name);

    // Lint and test runs only need the resource to exist, and building it is a
    // second full compile. CI sets this variable; a release build refuses it,
    // so a bundle can never ship the placeholder.
    println!("cargo:rerun-if-env-changed=AURASTITCH_SIDECAR_STUB");
    if std::env::var_os("AURASTITCH_SIDECAR_STUB").is_some_and(|v| !v.is_empty()) {
        assert!(
            profile != "release",
            "AURASTITCH_SIDECAR_STUB is only for lint and test builds"
        );
        std::fs::create_dir_all(&out_dir).expect("create gen/resources");
        std::fs::write(
            &out,
            "placeholder, see AURASTITCH_SIDECAR_STUB in build.rs\n",
        )
        .expect("write aurastitch-cli placeholder");
        return;
    }

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let cli_target_dir = manifest_dir.join("gen").join("cli-target");
    let _ = std::fs::create_dir_all(&cli_target_dir);
    let mut cmd = std::process::Command::new(cargo);
    cmd.current_dir(&workspace_root)
        .env("CARGO_TARGET_DIR", &cli_target_dir)
        // Under `cargo clippy` this would lint the helper instead of building it.
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CLIPPY_ARGS")
        .arg("build")
        .arg("-p")
        .arg("aurastitch-cli")
        .arg("--target")
        .arg(&target);
    if profile == "release" {
        cmd.arg("--release");
    }
    let status = cmd.status().expect("build aurastitch-cli sidecar");
    if !status.success() {
        panic!("failed to build aurastitch-cli for Tauri resources");
    }

    let built = cli_target_dir.join(&target).join(&profile).join(exe_name);
    std::fs::create_dir_all(&out_dir).expect("create gen/resources");
    std::fs::copy(&built, &out).expect("copy aurastitch-cli resource");
    if let Ok(meta) = std::fs::metadata(&built) {
        let _ = std::fs::set_permissions(&out, meta.permissions());
    }
}
