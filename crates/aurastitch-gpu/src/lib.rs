/// GPU crate (WGPU compute path).
///
/// MVP: provide device selection + shader validation hooks. The CPU path remains the reference.
#[cfg(feature = "wgpu")]
pub mod wgpu_device {
    use anyhow::Context as _;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct DeviceInfo {
        pub id: String,
        pub name: String,
        pub backend: String,
        pub device_type: String,
        pub vendor: u32,
        pub device: u32,
    }

    fn device_id_from_parts(backend: &str, vendor: u32, device: u32, name: &str) -> String {
        format!(
            "{}:{vendor:04x}:{device:04x}:{}",
            backend.to_ascii_lowercase(),
            name.trim().replace(':', "_")
        )
    }

    fn info_from_adapter(adapter: &wgpu::Adapter) -> DeviceInfo {
        let info = adapter.get_info();
        let backend = format!("{:?}", info.backend);
        DeviceInfo {
            id: device_id_from_parts(&backend, info.vendor, info.device, &info.name),
            name: info.name,
            backend,
            device_type: format!("{:?}", info.device_type),
            vendor: info.vendor,
            device: info.device,
        }
    }

    pub fn normalize_device_id(id: &str) -> String {
        id.trim().to_ascii_lowercase()
    }

    pub async fn list_devices() -> anyhow::Result<Vec<DeviceInfo>> {
        let instance = wgpu::Instance::default();
        let mut out = instance
            .enumerate_adapters(wgpu::Backends::all())
            .into_iter()
            .map(|adapter| info_from_adapter(&adapter))
            .collect::<Vec<_>>();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out.dedup_by(|a, b| a.id == b.id);
        Ok(out)
    }

    pub async fn request_device(
        preferred_device_id: Option<&str>,
    ) -> anyhow::Result<(wgpu::Device, wgpu::Queue, DeviceInfo)> {
        let instance = wgpu::Instance::default();
        let adapter = if let Some(preferred_device_id) = preferred_device_id {
            let preferred_device_id = normalize_device_id(preferred_device_id);
            instance
                .enumerate_adapters(wgpu::Backends::all())
                .into_iter()
                .find(|adapter| {
                    normalize_device_id(&info_from_adapter(adapter).id) == preferred_device_id
                })
                .with_context(|| format!("requested gpu device not found: {preferred_device_id}"))?
        } else {
            instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .context("no wgpu adapter available")?
        };

        let info = info_from_adapter(&adapter);

        let adapter_limits = adapter.limits();
        let required_limits = wgpu::Limits {
            max_storage_buffer_binding_size: adapter_limits.max_storage_buffer_binding_size,
            max_buffer_size: adapter_limits.max_buffer_size,
            ..wgpu::Limits::default().using_resolution(adapter_limits)
        };

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_limits,
                ..Default::default()
            })
            .await
            .context("request_device failed")?;

        Ok((device, queue, info))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn normalize_device_id_is_case_insensitive() {
            assert_eq!(
                normalize_device_id(" Vulkan:10DE:1B80:RTX 1080 "),
                "vulkan:10de:1b80:rtx 1080"
            );
        }

        #[test]
        fn device_ids_are_stable_ascii_tokens() {
            let id = device_id_from_parts("Vulkan", 0x10de, 0x1b80, "RTX:1080");
            assert_eq!(id, "vulkan:10de:1b80:RTX_1080");
        }
    }
}

#[cfg(feature = "wgpu")]
pub(crate) fn validate_storage_bytes(limits: &wgpu::Limits, bytes: u64) -> anyhow::Result<()> {
    anyhow::ensure!(
        bytes > 0
            && bytes <= limits.max_buffer_size
            && bytes <= u64::from(limits.max_storage_buffer_binding_size),
        "GPU storage buffer ({bytes} bytes) exceeds device limits; use CPU fallback"
    );
    Ok(())
}

#[cfg(feature = "wgpu")]
pub mod warp;

#[cfg(feature = "wgpu")]
pub mod blend;

#[cfg(feature = "wgpu")]
pub mod fusion_multires;

pub mod shaders {
    pub fn warp_sample_wgsl() -> &'static str {
        // Warp sampling kernel (spherical + pinhole MVP).
        include_str!("shaders/warp_sample.wgsl")
    }

    pub fn blend_multiband_wgsl() -> &'static str {
        // Multiband (Laplacian pyramid) blend kernels (CPU reference:
        // aurastitch-core::blend::pyramid / blend::multiband).
        include_str!("shaders/blend_multiband.wgsl")
    }

    pub fn blend_fusion_multires_wgsl() -> &'static str {
        // Multi-resolution fusion kernels (CPU
        // reference: aurastitch-core::blend::fusion_multires).
        include_str!("shaders/blend_fusion_multires.wgsl")
    }
}

// Post-warp render-path pixel kernels (fill diffusion, ordered-Bayer dither,
// tonemap) — see render_kernels/mod.rs for the CPU-kernel inventory and the
// per-kernel wiring tickets.
#[cfg(feature = "wgpu")]
pub mod render_kernels;

#[cfg(test)]
mod tests {
    #[cfg(feature = "wgpu")]
    #[test]
    fn buffer_validation_rejects_binding_limits_before_wgpu_allocation() {
        let limits = wgpu::Limits {
            max_buffer_size: 1024,
            max_storage_buffer_binding_size: 512,
            ..Default::default()
        };
        assert!(crate::validate_storage_bytes(&limits, 512).is_ok());
        assert!(crate::validate_storage_bytes(&limits, 513).is_err());
        assert!(crate::validate_storage_bytes(&limits, 2048).is_err());
        assert!(crate::validate_storage_bytes(&limits, 0).is_err());
    }
    #[test]
    fn wgsl_parses_and_validates() {
        for (name, wgsl) in [
            ("warp_sample", crate::shaders::warp_sample_wgsl()),
            ("blend_multiband", crate::shaders::blend_multiband_wgsl()),
            (
                "blend_fusion_multires",
                crate::shaders::blend_fusion_multires_wgsl(),
            ),
        ] {
            let module = naga::front::wgsl::parse_str(wgsl)
                .unwrap_or_else(|e| panic!("{name}: wgsl parse: {e:?}"));
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            validator
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: wgsl validate: {e:?}"));
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_blend_kernels_match_f64_reference() {
        let res = crate::blend::tests::gpu_blend_kernels_match_f64_reference();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu blend kernel golden failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_blend_tile_matches_f64_mirror_and_is_deterministic() {
        let res = crate::blend::tests::gpu_blend_tile_matches_f64_mirror_and_is_deterministic();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu blend tile golden failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_blend_prepared_flat_field_is_constant() {
        let res = crate::blend::tests::gpu_blend_prepared_flat_field_is_constant();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu blend flat-field gate failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_blend_anti_vacuous_gate() {
        let res = crate::blend::tests::gpu_blend_anti_vacuous_gate();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu blend anti-vacuous gate failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_fusion_kernels_match_f64_reference() {
        let res = crate::fusion_multires::tests::gpu_fusion_kernels_match_f64_reference();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu fusion kernel golden failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_fusion_tile_matches_f64_mirror_and_is_deterministic() {
        let res =
            crate::fusion_multires::tests::gpu_fusion_tile_matches_f64_mirror_and_is_deterministic(
            );
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu fusion tile golden failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_fusion_anti_vacuous_gate() {
        let res = crate::fusion_multires::tests::gpu_fusion_anti_vacuous_gate();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu fusion anti-vacuous gate failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_fusion_tile_perf_smoke() {
        let res = crate::fusion_multires::tests::gpu_fusion_tile_perf_smoke();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu fusion perf smoke failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_matches_cpu_on_simple_case() {
        let res = crate::warp::tests::gpu_warp_matches_cpu_on_simple_case();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp parity test failed: {msg}");
        }
    }

    /// Source alpha is coverage — the warp kernel
    /// folds the sampled source alpha (thresholded at ALPHA_MIN_COVERAGE)
    /// into the tile weight, so a transparent source square yields exactly
    /// zero tile alpha/RGB (a "no sample" the render loop skips) while
    /// opaque areas keep exact alpha and RGB parity.
    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_transparent_source_zero_coverage() {
        let res = crate::warp::tests::gpu_warp_transparent_source_zero_coverage();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp transparent-source test failed: {msg}");
        }
    }

    /// Alpha oracle: on a
    /// smooth partial-alpha ramp with garbage RGB under sub-opaque texels,
    /// the GPU straight-RGB hardware filter differs from the CPU
    /// un-premultiplied reference ONLY within the 1-texel bilinear support
    /// of a sub-opaque texel (the documented <=1-texel skirt). Alpha parity
    /// holds everywhere; fully-opaque supports keep the exact parity bar.
    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_partial_alpha_ramp_tint_confined_to_support() {
        let res = crate::warp::tests::gpu_warp_partial_alpha_ramp_tint_confined_to_support();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp partial-alpha ramp oracle failed: {msg}");
        }
    }

    /// The radtan fold-over guard must produce zero
    /// coverage for folded far-off-axis samples on real GPU execution,
    /// matching the CPU reference — mirrored ghost content must never enter
    /// a GPU render.
    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_radtan_fold_guard_no_coverage() {
        let res = crate::warp::tests::gpu_warp_radtan_fold_guard_no_coverage();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp radtan fold-guard test failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_center_sampling_convention_golden() {
        let res = crate::warp::tests::gpu_warp_center_sampling_convention_golden();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp center-sampling convention golden failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_fisheye_circular180_matches_cpu() {
        let res = crate::warp::tests::gpu_warp_fisheye_circular180_matches_cpu();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp fisheye parity test failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_fisheye_fullframe210_with_distortion_matches_cpu() {
        let res = crate::warp::tests::gpu_warp_fisheye_fullframe210_with_distortion_matches_cpu();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp fisheye parity test failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_fisheye_morph_rectilinear_side_matches_cpu() {
        let res = crate::warp::tests::gpu_warp_fisheye_morph_rectilinear_side_matches_cpu();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp fisheye-factor morph (rectilinear side) parity failed: {msg}");
        }
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn gpu_warp_fisheye_morph_orthographic_side_matches_cpu() {
        let res = crate::warp::tests::gpu_warp_fisheye_morph_orthographic_side_matches_cpu();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu warp fisheye-factor morph (orthographic side) parity failed: {msg}");
        }
    }
}
