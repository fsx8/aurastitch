use crate::shaders;
use wgpu::util::DeviceExt as _;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct WarpParams {
    out_w: u32,
    out_h: u32,
    tile_x0: u32,
    tile_y0: u32,
    tile_w: u32,
    tile_h: u32,
    img_w: u32,
    img_h: u32,
    mask_w: u32,
    mask_h: u32,
    fx: f32,
    fy: f32,
    cx: f32,
    cy: f32,
    k1: f32,
    k2: f32,
    k3: f32,
    p1: f32,
    p2: f32,
    use_feather: u32,
    gain_rgba: [f32; 4],
    white_rgba: [f32; 4],
    // Camera-from-world rotation rows (r_cw).
    r0: [f32; 4],
    r1: [f32; 4],
    r2: [f32; 4],
    v_b1: f32,
    v_b2: f32,
    v_b3: f32,
    v_rmax: f32,
    v_strength: f32,
    v_terms: u32,
    lens_model: u32,
    fov_theta_max: f32,
    fisheye_factor: f32,
    // Uniform buffers are rounded up to 16-byte alignment in WGSL: the
    // shader-side struct (ending at fisheye_factor) requires 208 bytes.
    // Keep the Rust-side layout at least that large.
    _pad0: [u32; 3],
}

unsafe impl bytemuck::Zeroable for WarpParams {}
unsafe impl bytemuck::Pod for WarpParams {}

/// `LensRadtanParamsF32::lens_model`: legacy pinhole + radtan (the default
/// and pre-fisheye kernel behavior).
pub const LENS_MODEL_PINHOLE_RADTAN: u32 = 0;
/// `LensRadtanParamsF32::lens_model`: equidistant fisheye with image-circle
/// semantics (ADR-0022).
pub const LENS_MODEL_FISHEYE_EQUIDISTANT: u32 = 1;

/// Per-image lens parameters for the warp kernel (f32 mirrors of the project
/// lens model). The struct carries BOTH input models: `lens_model` selects
/// the kernel branch, mirroring the PE GLSL `u_lens_model` / `u_fov_theta_max`
/// uniform convention (ADR-0023).
#[derive(Debug, Clone, Copy)]
pub struct LensRadtanParamsF32 {
    pub fx: f32,
    pub fy: f32,
    pub cx: f32,
    pub cy: f32,
    pub k1: f32,
    pub k2: f32,
    pub k3: f32,
    pub p1: f32,
    pub p2: f32,
    /// Input projection model: [`LENS_MODEL_PINHOLE_RADTAN`] (0, legacy) or
    /// [`LENS_MODEL_FISHEYE_EQUIDISTANT`] (1).
    pub lens_model: u32,
    /// Fisheye only: maximum bearing angle from the optical axis that lands
    /// inside the image circle (radians; `FisheyeCircleParams::theta_max_rad`).
    /// Unused by model 0 — the backend persists `fx`/`fy = f_eq`, so the
    /// sample direction needs only the angle cull.
    pub fov_theta_max: f32,
    /// Fisheye only: fisheye-factor morph `t ∈ [-1, 1]`
    /// (`FisheyeCircleParams::fisheye_factor`; 0 = pure equidistant — the
    /// default and the historical kernel behavior — +1 rectilinear,
    /// -1 orthographic). Unused by model 0.
    pub fisheye_factor: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputDecode {
    AssumeSRGB,
    AssumeLinear,
}

pub struct WarpSampler {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
}

/// Uploaded GPU resources for one source image + its (single-channel) mask.
///
/// The mask is expected to be an inclusion weight in 0..=255 (255 = fully included).
pub struct WarpInput {
    pub src_w: u32,
    pub src_h: u32,
    pub mask_w: u32,
    pub mask_h: u32,
    _src_tex: wgpu::Texture,
    src_view: wgpu::TextureView,
    src_sampler: wgpu::Sampler,
    _mask_tex: wgpu::Texture,
    mask_view: wgpu::TextureView,
}

fn pad_rows_for_wgpu(bytes: &[u8], row_bytes: usize, rows: usize) -> (Vec<u8>, u32) {
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let padded_row = row_bytes.div_ceil(align) * align;
    let mut out = vec![0u8; padded_row.saturating_mul(rows)];
    for r in 0..rows {
        let src_off = r.saturating_mul(row_bytes);
        let dst_off = r.saturating_mul(padded_row);
        out[dst_off..dst_off + row_bytes].copy_from_slice(&bytes[src_off..src_off + row_bytes]);
    }
    (out, padded_row as u32)
}

impl WarpSampler {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        let shader_src = shaders::warp_sample_wgsl();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("warp_sample_wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("warp_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("warp_pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("warp_pipeline"),
            layout: Some(&pl),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        Ok(Self {
            device,
            queue,
            pipeline,
            bgl,
        })
    }

    // (render/SDK entry point — parameter-struct collapse tracked in ROADMAP.md)
    #[allow(clippy::too_many_arguments)]
    pub fn sample_tile_spherical_rgba8(
        &self,
        src_w: u32,
        src_h: u32,
        src_rgba8: &[u8],
        src_decode: InputDecode,
        mask_w: u32,
        mask_h: u32,
        mask_u8: &[u8],
        out_w: u32,
        out_h: u32,
        tile_x0: u32,
        tile_y0: u32,
        tile_w: u32,
        tile_h: u32,
        // r_cw (camera-from-world).
        r_cw: [[f32; 3]; 3],
        lens: LensRadtanParamsF32,
        gain_rgb: [f32; 3],
        // What clipped white becomes; all zero applies the plain gain.
        white_rgb: [f32; 3],
        v_b: [f32; 3],
        v_rmax: f32,
        v_strength: f32,
        v_terms: u32,
        use_feather: bool,
    ) -> anyhow::Result<Vec<[f32; 4]>> {
        let input = self
            .upload_rgba8_with_mask(src_w, src_h, src_rgba8, src_decode, mask_w, mask_h, mask_u8)?;
        self.sample_tile_spherical_from_cached(
            &input,
            out_w,
            out_h,
            tile_x0,
            tile_y0,
            tile_w,
            tile_h,
            r_cw,
            lens,
            gain_rgb,
            white_rgb,
            v_b,
            v_rmax,
            v_strength,
            v_terms,
            use_feather,
        )
    }

    // (render/SDK entry point — parameter-struct collapse tracked in ROADMAP.md)
    #[allow(clippy::too_many_arguments)]
    pub fn upload_rgba8_with_mask(
        &self,
        src_w: u32,
        src_h: u32,
        src_rgba8: &[u8],
        src_decode: InputDecode,
        mask_w: u32,
        mask_h: u32,
        mask_u8: &[u8],
    ) -> anyhow::Result<WarpInput> {
        anyhow::ensure!(src_w > 0 && src_h > 0, "invalid source dimensions");
        let max_dim = self.device.limits().max_texture_dimension_2d;
        anyhow::ensure!(
            src_w <= max_dim && src_h <= max_dim && mask_w <= max_dim && mask_h <= max_dim,
            "source or mask texture exceeds GPU dimension limit {max_dim}; use CPU fallback"
        );
        anyhow::ensure!(
            src_rgba8.len() == (src_w as usize) * (src_h as usize) * 4,
            "source rgba8 length mismatch"
        );
        anyhow::ensure!(mask_w > 0 && mask_h > 0, "invalid mask dimensions");
        anyhow::ensure!(
            mask_u8.len() == (mask_w as usize) * (mask_h as usize),
            "mask length mismatch"
        );

        let src_format = match src_decode {
            InputDecode::AssumeSRGB => wgpu::TextureFormat::Rgba8UnormSrgb,
            InputDecode::AssumeLinear => wgpu::TextureFormat::Rgba8Unorm,
        };
        let src_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("warp_src_tex"),
            size: wgpu::Extent3d {
                width: src_w,
                height: src_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: src_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let row_bytes = (src_w as usize) * 4;
        let (src_bytes, src_bpr) = if (src_w * 4).is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        {
            (src_rgba8.to_vec(), src_w * 4)
        } else {
            pad_rows_for_wgpu(src_rgba8, row_bytes, src_h as usize)
        };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &src_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &src_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(src_bpr),
                rows_per_image: Some(src_h),
            },
            wgpu::Extent3d {
                width: src_w,
                height: src_h,
                depth_or_array_layers: 1,
            },
        );

        let src_view = src_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let src_sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("warp_src_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let mask_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("warp_mask_tex"),
            size: wgpu::Extent3d {
                width: mask_w,
                height: mask_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let mask_row_bytes = mask_w as usize;
        let (mask_bytes, mask_bpr) = if mask_w.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) {
            (mask_u8.to_vec(), mask_w)
        } else {
            pad_rows_for_wgpu(mask_u8, mask_row_bytes, mask_h as usize)
        };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &mask_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &mask_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(mask_bpr),
                rows_per_image: Some(mask_h),
            },
            wgpu::Extent3d {
                width: mask_w,
                height: mask_h,
                depth_or_array_layers: 1,
            },
        );
        let mask_view = mask_tex.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(WarpInput {
            src_w,
            src_h,
            mask_w,
            mask_h,
            _src_tex: src_tex,
            src_view,
            src_sampler,
            _mask_tex: mask_tex,
            mask_view,
        })
    }

    // (render/SDK entry point — parameter-struct collapse tracked in ROADMAP.md)
    //
    // Tile output alpha contract (source-alpha coverage): the returned
    // alpha is `mask × feather × source_alpha` where the sampled source alpha
    // is clamped to 0 at or below `panobella_core::sample::ALPHA_MIN_COVERAGE`
    // (shader const ALPHA_MIN_COVERAGE, MUST-STAY-IN-SYNC note on the
    // warp_sample.wgsl copy). A zero tile alpha therefore means "no sample"
    // (fully masked OR transparent source pixel) and the consuming render
    // loop skips the pixel entirely; the tile RGB is zero there too, and
    // otherwise the STRAIGHT source color — the alpha coverage enters the
    // blend only through the weight (weights-only model, see the
    // `blend::mod` docs). Opaque sources sample alpha 1.0 exactly, so the
    // fold is exact and tiles are byte-identical to the previous kernel.
    //
    // Known gap (documented, deliberate): at PARTIAL source alpha the
    // hardware filter mixes neighbors' straight RGB, while the CPU reference
    // samplers return the visible content's color (alpha-weighted
    // un-premultiplied) — a ≤1-texel edge tint on partially-transparent
    // sources. Renders hitting it trip the GPU warp parity gate and fall
    // back to the CPU (recorded, correct output either way). Mirroring the
    // CPU exactly needs a premultiplied-texture upload; revisit only with
    // evidence that the fallback matters in practice.
    //
    // P4 alpha-oracle measurement (2026-11-05, Metal, dense 2048x256 sweep
    // over a smooth alpha ramp with garbage magenta under alpha 0 —
    // `gpu_warp_partial_alpha_ramp_tint_confined_to_support`): the delta is
    // structurally CONFINED to pixels whose bilinear support contains a
    // sub-opaque texel (the <=1-texel skirt; pinned). Worst phase: 0.55
    // linear (the straight mix pulls the full garbage-vs-content distance as
    // the weight shifts onto the transparent texel); the alpha-weighted
    // visible contribution through the weights-only blend stays <= 0.003
    // linear because the garbage is reachable only near alpha 0. Alpha
    // parity holds everywhere (1.5e-4); fully-opaque supports keep the 1e-3
    // RGB bar (4.7e-5 measured). Renderer level: gentle ramps stay within
    // the u8 gate (max byte diff 1 vs CPU); a hostile striped-alpha source
    // trips the parity gate (max_abs 0.89) and the render falls back to the
    // CPU byte-identically (`gpu_alpha_oracle.rs` pins). A premultiplied u8
    // upload would quantize rgb*a in ENCODED space, and un-premultiplying
    // after sRGB decode amplifies the ±0.5/255 quantization by 1/a (±0.2
    // linear at a=0.01) — worse than the tint at the skirt unless the
    // texture moves to 16-bit/linear with an in-shader decode: a
    // cross-cutting change for an edge the fallback already handles.
    #[allow(clippy::too_many_arguments)]
    pub fn sample_tile_spherical_from_cached(
        &self,
        input: &WarpInput,
        out_w: u32,
        out_h: u32,
        tile_x0: u32,
        tile_y0: u32,
        tile_w: u32,
        tile_h: u32,
        // r_cw (camera-from-world).
        r_cw: [[f32; 3]; 3],
        lens: LensRadtanParamsF32,
        gain_rgb: [f32; 3],
        // What clipped white becomes; all zero applies the plain gain.
        white_rgb: [f32; 3],
        v_b: [f32; 3],
        v_rmax: f32,
        v_strength: f32,
        v_terms: u32,
        use_feather: bool,
    ) -> anyhow::Result<Vec<[f32; 4]>> {
        anyhow::ensure!(out_w > 0 && out_h > 0, "invalid output dimensions");
        anyhow::ensure!(tile_w > 0 && tile_h > 0, "invalid tile dimensions");
        anyhow::ensure!(
            tile_x0 < out_w && tile_y0 < out_h,
            "tile origin out of bounds"
        );

        let out_len = (tile_w as usize) * (tile_h as usize);
        let out_bytes = (out_len * std::mem::size_of::<[f32; 4]>()) as u64;
        crate::validate_storage_bytes(&self.device.limits(), out_bytes)?;
        let out_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("warp_out_buf"),
            size: out_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("warp_readback"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let params = WarpParams {
            out_w,
            out_h,
            tile_x0,
            tile_y0,
            tile_w,
            tile_h,
            img_w: input.src_w,
            img_h: input.src_h,
            mask_w: input.mask_w,
            mask_h: input.mask_h,
            fx: lens.fx,
            fy: lens.fy,
            cx: lens.cx,
            cy: lens.cy,
            k1: lens.k1,
            k2: lens.k2,
            k3: lens.k3,
            p1: lens.p1,
            p2: lens.p2,
            use_feather: if use_feather { 1 } else { 0 },
            gain_rgba: [gain_rgb[0], gain_rgb[1], gain_rgb[2], 1.0],
            white_rgba: [white_rgb[0], white_rgb[1], white_rgb[2], 1.0],
            r0: [r_cw[0][0], r_cw[0][1], r_cw[0][2], 0.0],
            r1: [r_cw[1][0], r_cw[1][1], r_cw[1][2], 0.0],
            r2: [r_cw[2][0], r_cw[2][1], r_cw[2][2], 0.0],
            v_b1: v_b[0],
            v_b2: v_b[1],
            v_b3: v_b[2],
            v_rmax,
            v_strength,
            v_terms,
            lens_model: lens.lens_model,
            fov_theta_max: lens.fov_theta_max,
            fisheye_factor: lens.fisheye_factor,
            _pad0: [0; 3],
        };
        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("warp_params_buf"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("warp_bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&input.src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&input.src_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&input.mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("warp_encoder"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("warp_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            let wg = 16u32;
            pass.dispatch_workgroups(tile_w.div_ceil(wg), tile_h.div_ceil(wg), 1);
        }
        enc.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, out_bytes);
        self.queue.submit(Some(enc.finish()));

        // Propagate map/poll failures instead of panicking in
        // `get_mapped_range` on device loss — the caller relies on `Err` to
        // trigger the CPU fallback path.
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| anyhow::anyhow!("wgpu poll failed: {e:?}"))?;
        let map_res = rx
            .recv()
            .map_err(|_| anyhow::anyhow!("wgpu map_async callback dropped"))?;
        map_res.map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
        let data = slice
            .get_mapped_range()
            .map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
        let floats: &[[f32; 4]] = bytemuck::cast_slice(&data);
        let mut out = Vec::with_capacity(out_len);
        out.extend_from_slice(floats);
        drop(data);
        readback.unmap();
        Ok(out)
    }
}

// (render/SDK entry point — parameter-struct collapse tracked in ROADMAP.md)
#[allow(clippy::too_many_arguments)]
pub fn warp_sample_tile_spherical_pinhole_rgba8_srgb(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    src_w: u32,
    src_h: u32,
    src_rgba8: &[u8],
    out_w: u32,
    out_h: u32,
    tile_x0: u32,
    tile_y0: u32,
    tile_w: u32,
    tile_h: u32,
    // r_cw (camera-from-world).
    r_cw: [[f32; 3]; 3],
    focal_px: f32,
) -> anyhow::Result<Vec<[f32; 4]>> {
    let sampler = WarpSampler::new(device.clone(), queue.clone())?;
    let mask = [255u8];
    sampler.sample_tile_spherical_rgba8(
        src_w,
        src_h,
        src_rgba8,
        InputDecode::AssumeSRGB,
        1,
        1,
        &mask,
        out_w,
        out_h,
        tile_x0,
        tile_y0,
        tile_w,
        tile_h,
        r_cw,
        LensRadtanParamsF32 {
            fx: focal_px,
            fy: focal_px,
            cx: (src_w.max(2) as f32 - 1.0) * 0.5,
            cy: (src_h.max(2) as f32 - 1.0) * 0.5,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            lens_model: LENS_MODEL_PINHOLE_RADTAN,
            fov_theta_max: 0.0,
            fisheye_factor: 0.0,
        },
        [1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 0.0, 0.0],
        1.0,
        1.0,
        0,
        false,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn world_dir_spherical(out_w: u32, out_h: u32, x: u32, y: u32) -> [f64; 3] {
        let w = (out_w.max(2) - 1) as f64;
        let h = (out_h.max(2) - 1) as f64;
        let u = (x as f64) / w;
        let v = (y as f64) / h;
        let lon = (u - 0.5) * std::f64::consts::TAU;
        let lat = (0.5 - v) * std::f64::consts::PI;
        let (slon, clon) = lon.sin_cos();
        let (slat, clat) = lat.sin_cos();
        let wx = clat * slon;
        let wy = slat;
        let wz = clat * clon;
        let inv = 1.0 / (wx * wx + wy * wy + wz * wz).sqrt().max(1e-12);
        [wx * inv, wy * inv, wz * inv]
    }

    fn project_pinhole(
        img_w: u32,
        img_h: u32,
        focal_px: f64,
        wdir: [f64; 3],
    ) -> Option<(f64, f64)> {
        if wdir[2] <= 1e-9 {
            return None;
        }
        let cx = (img_w as f64 - 1.0) * 0.5;
        let cy = (img_h as f64 - 1.0) * 0.5;
        // y-up camera bearings (ADR-0011); image pixels are y down.
        let sx = cx + focal_px * (wdir[0] / wdir[2]);
        let sy = cy - focal_px * (wdir[1] / wdir[2]);
        if sx < 0.0 || sy < 0.0 || sx > (img_w - 1) as f64 || sy > (img_h - 1) as f64 {
            return None;
        }
        Some((sx, sy))
    }

    fn srgb_u8_to_linear_f32(v: u8) -> f32 {
        let x = (v as f32) / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }

    fn sample_bilinear_linear_rgb_srgb(img: &image::RgbaImage, x: f64, y: f64) -> [f32; 3] {
        let w = img.width() as f64;
        let h = img.height() as f64;
        if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
            return [0.0, 0.0, 0.0];
        }
        let x0 = x.floor();
        let y0 = y.floor();
        let x1 = (x0 + 1.0).min(w - 1.0);
        let y1 = (y0 + 1.0).min(h - 1.0);
        let tx = x - x0;
        let ty = y - y0;

        let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
        let p10 = img.get_pixel(x1 as u32, y0 as u32).0;
        let p01 = img.get_pixel(x0 as u32, y1 as u32).0;
        let p11 = img.get_pixel(x1 as u32, y1 as u32).0;

        let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
        let mut out = [0.0f32; 3];
        for c in 0..3 {
            let a0 = lerp(
                srgb_u8_to_linear_f32(p00[c]) as f64,
                srgb_u8_to_linear_f32(p10[c]) as f64,
                tx,
            );
            let a1 = lerp(
                srgb_u8_to_linear_f32(p01[c]) as f64,
                srgb_u8_to_linear_f32(p11[c]) as f64,
                tx,
            );
            out[c] = lerp(a0, a1, ty) as f32;
        }
        out
    }

    fn project_fisheye(
        r_cw: [[f64; 3]; 3],
        img_w: u32,
        img_h: u32,
        lens: &LensRadtanParamsF32,
        wdir: [f64; 3],
    ) -> Option<(f64, f64)> {
        // r_cw * wdir, then the wrapper behind-camera cull (warp.rs culls
        // v.z <= 1e-9 BEFORE the lens dispatch for every model).
        let v = [
            r_cw[0][0] * wdir[0] + r_cw[0][1] * wdir[1] + r_cw[0][2] * wdir[2],
            r_cw[1][0] * wdir[0] + r_cw[1][1] * wdir[1] + r_cw[1][2] * wdir[2],
            r_cw[2][0] * wdir[0] + r_cw[2][1] * wdir[1] + r_cw[2][2] * wdir[2],
        ];
        if v[2] <= 1e-9 {
            return None;
        }
        // ADR-0011 boundary: camera frame is y-up, lens model is y-down.
        let b = [v[0], -v[1], v[2]];
        // project_bearing_to_pixel_fisheye (lens/model.rs): normalize,
        // θ = acos(dz), image-circle cull at θ > θ_max + 1e-9, angle-domain
        // radius, the SAME radtan polynomial, then scale/offset.
        let norm = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
        if !(norm.is_finite() && norm > 0.0) {
            return None;
        }
        let d = [b[0] / norm, b[1] / norm, b[2] / norm];
        let theta = d[2].clamp(-1.0, 1.0).acos();
        let theta_max = lens.fov_theta_max as f64;
        if !theta.is_finite() || theta > theta_max + 1e-9 {
            return None;
        }
        // Normalized pixel radius under the fisheye-factor morph (== θ for
        // the equidistant default; injective-domain cull matches the
        // WGSL `fisheye_theta_to_radius` and the CPU
        // `FisheyeCircleParams::angle_to_normalized_radius`).
        let t = lens.fisheye_factor as f64;
        let r = if t.abs() <= 1e-10 {
            theta
        } else {
            let x = theta * t;
            if !x.is_finite() || x.abs() >= std::f64::consts::FRAC_PI_2 {
                return None;
            }
            if t > 0.0 {
                x.tan() / t
            } else {
                x.sin() / t
            }
        };
        let s = (d[0] * d[0] + d[1] * d[1]).sqrt();
        let (xu, yu) = if s <= 1e-12 {
            (0.0, 0.0)
        } else {
            (r * d[0] / s, r * d[1] / s)
        };
        let r2 = xu * xu + yu * yu;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let radial = 1.0 + (lens.k1 as f64) * r2 + (lens.k2 as f64) * r4 + (lens.k3 as f64) * r6;
        let x_tan = 2.0 * (lens.p1 as f64) * xu * yu + (lens.p2 as f64) * (r2 + 2.0 * xu * xu);
        let y_tan = (lens.p1 as f64) * (r2 + 2.0 * yu * yu) + 2.0 * (lens.p2 as f64) * xu * yu;
        let xd = xu * radial + x_tan;
        let yd = yu * radial + y_tan;
        // Radtan valid-domain guard (`radtan_sample_in_domain` in the
        // kernel): the fisheye branch applies the fold/Jacobian checks with
        // NO practical frame disk (+∞ limit — the image circle is this
        // model's coverage contract).
        if !radtan_domain_guard_f64(lens, xu, yu, xd, yd, f64::INFINITY) {
            return None;
        }
        let sx = (lens.cx as f64) + (lens.fx as f64) * xd;
        let sy = (lens.cy as f64) + (lens.fy as f64) * yd;
        if sx < 0.0 || sy < 0.0 || sx > (img_w - 1) as f64 || sy > (img_h - 1) as f64 {
            return None;
        }
        Some((sx, sy))
    }

    /// f64 mirror of the kernel's `radtan_sample_in_domain`: radial
    /// Jacobian factors (D > eps, d(r·D)/dr > eps), full radial+tangential
    /// Jacobian positive definite, and the practical-frame disk on the
    /// distorted landing. Kept in exact structural sync with the WGSL —
    /// see the shader comment for the math convention.
    fn radtan_domain_guard_f64(
        lens: &LensRadtanParamsF32,
        x: f64,
        y: f64,
        xd: f64,
        yd: f64,
        frame_limit_r2: f64,
    ) -> bool {
        let k1 = lens.k1 as f64;
        let k2 = lens.k2 as f64;
        let k3 = lens.k3 as f64;
        let p1 = lens.p1 as f64;
        let p2 = lens.p2 as f64;
        let r2 = x * x + y * y;
        let r4 = r2 * r2;
        let d = 1.0 + k1 * r2 + k2 * r4 + k3 * r4 * r2;
        let dmono = 1.0 + 3.0 * k1 * r2 + 5.0 * k2 * r4 + 7.0 * k3 * r4 * r2;
        if !(d > 1e-12 && dmono > 1e-12) {
            return false;
        }
        let dprime = k1 + 2.0 * k2 * r2 + 3.0 * k3 * r4;
        let j11 = d + 2.0 * x * x * dprime + 2.0 * p1 * y + 6.0 * p2 * x;
        let j12 = 2.0 * x * y * dprime + 2.0 * p1 * x + 2.0 * p2 * y;
        let j22 = d + 2.0 * y * y * dprime + 6.0 * p1 * y + 2.0 * p2 * x;
        let det = j11 * j22 - j12 * j12;
        if !(det > 1e-12 && j11 > 0.0 && j22 > 0.0) {
            return false;
        }
        (xd * xd + yd * yd) <= frame_limit_r2
    }

    /// f64 reference for the pinhole+radtan kernel branch INCLUDING the
    /// valid-domain guard (the practical frame disk matches the kernel's
    /// inline computation).
    fn project_radtan(
        r_cw: [[f64; 3]; 3],
        img_w: u32,
        img_h: u32,
        lens: &LensRadtanParamsF32,
        wdir: [f64; 3],
    ) -> Option<(f64, f64)> {
        let v = [
            r_cw[0][0] * wdir[0] + r_cw[0][1] * wdir[1] + r_cw[0][2] * wdir[2],
            r_cw[1][0] * wdir[0] + r_cw[1][1] * wdir[1] + r_cw[1][2] * wdir[2],
            r_cw[2][0] * wdir[0] + r_cw[2][1] * wdir[1] + r_cw[2][2] * wdir[2],
        ];
        if v[2] <= 1e-9 {
            return None;
        }
        // ADR-0011 boundary: camera y-up → lens y-down.
        let x = v[0] / v[2];
        let y = -v[1] / v[2];
        let (k1, k2, k3) = (lens.k1 as f64, lens.k2 as f64, lens.k3 as f64);
        let (p1, p2) = (lens.p1 as f64, lens.p2 as f64);
        let r2 = x * x + y * y;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let radial = 1.0 + k1 * r2 + k2 * r4 + k3 * r6;
        let x_tan = 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x);
        let y_tan = p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y;
        let xd = x * radial + x_tan;
        let yd = y * radial + y_tan;
        let fx = lens.fx as f64;
        let fy = lens.fy as f64;
        let cx = lens.cx as f64;
        let cy = lens.cy as f64;
        let frame_limit_r2 = ((cx / fx) * (cx / fx) + (cy / fy) * (cy / fy)) * 1.02 * 1.02;
        if !radtan_domain_guard_f64(lens, x, y, xd, yd, frame_limit_r2) {
            return None;
        }
        let sx = cx + fx * xd;
        let sy = cy + fy * yd;
        if sx < 0.0 || sy < 0.0 || sx > (img_w - 1) as f64 || sy > (img_h - 1) as f64 {
            return None;
        }
        Some((sx, sy))
    }

    #[allow(clippy::too_many_arguments)]
    fn fisheye_lens(
        src_w: u32,
        src_h: u32,
        fov_deg: f64,
        fullframe: bool,
        factor: f64,
        k1: f32,
        k2: f32,
        p1: f32,
        p2: f32,
    ) -> LensRadtanParamsF32 {
        // Mirrors LensParams::from_fisheye_circle: f = r_circle / r(θ_max)
        // under the factor (== r_circle / θ_max for the equidistant
        // default), principal point at the frame center.
        let theta_max = (fov_deg * 0.5).to_radians() as f32;
        let r_circle = if fullframe {
            ((src_w.max(1) as f32 * 0.5).powi(2) + (src_h.max(1) as f32 * 0.5).powi(2)).sqrt()
        } else {
            (src_w.min(src_h).max(1) as f32) * 0.5
        };
        let r_norm = if factor.abs() <= 1e-10 {
            theta_max as f64
        } else {
            let x = theta_max as f64 * factor;
            assert!(
                x.abs() < std::f64::consts::FRAC_PI_2,
                "test FOV/factor out of domain"
            );
            if factor > 0.0 {
                x.tan() / factor
            } else {
                x.sin() / factor
            }
        };
        LensRadtanParamsF32 {
            fx: r_circle / r_norm as f32,
            fy: r_circle / r_norm as f32,
            cx: (src_w.max(2) as f32 - 1.0) * 0.5,
            cy: (src_h.max(2) as f32 - 1.0) * 0.5,
            k1,
            k2,
            k3: 0.0,
            p1,
            p2,
            lens_model: LENS_MODEL_FISHEYE_EQUIDISTANT,
            fov_theta_max: theta_max,
            fisheye_factor: factor as f32,
        }
    }

    /// GPU-equivalent bilinear sample under the kernel's center-sampling
    /// convention: the kernel feeds the hardware sampler
    /// `uv = (sx + 0.5)/dim` (`warp_sample.wgsl`), and WebGPU linear filtering
    /// samples texel-space position `uv·dim − 0.5 = sx` — exactly the CPU
    /// reference convention (`render::warp::sample_bilinear_rgba8`, texel i
    /// centered at i). The bounds cull already restricts sx to [0, dim−1], so
    /// clamp-to-edge is never engaged and the f64 mirror below is a plain CPU
    /// bilinear sample.
    fn sample_gpu_equiv_linear_rgb_srgb(img: &image::RgbaImage, sx: f64, sy: f64) -> [f32; 3] {
        sample_bilinear_linear_rgb_srgb(img, sx, sy)
    }

    /// The PREVIOUS kernel convention (`uv = sx/(dim−1)`, ADR-0026 residual):
    /// hardware texel-space position `sx·dim/(dim−1) − 0.5` with
    /// clamp-to-edge. Kept only by the convention golden test, which asserts
    /// the kernel does NOT sample this way anymore.
    fn sample_old_endpoint_convention_linear_rgb_srgb(
        img: &image::RgbaImage,
        sx: f64,
        sy: f64,
    ) -> [f32; 3] {
        let w = img.width() as f64;
        let h = img.height() as f64;
        let qx = (sx * w / (w - 1.0) - 0.5).clamp(0.0, w - 1.0);
        let qy = (sy * h / (h - 1.0) - 0.5).clamp(0.0, h - 1.0);
        sample_bilinear_linear_rgb_srgb(img, qx, qy)
    }

    fn gpu_warp_fisheye_matches_cpu(
        fov_deg: f64,
        fullframe: bool,
        factor: f64,
        k1: f32,
        k2: f32,
        p1: f32,
        p2: f32,
    ) -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let device = _device;
        let queue = _queue;

        let src_w = 64u32;
        let src_h = 48u32;
        let mut rgba = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * (src_w as usize) + x) * 4;
                rgba[i] = (x as u8).wrapping_mul(4);
                // y*4 stays below 256 for all 48 rows (max 188): a mod-256
                // wrap here would amplify hardware bilinear weight
                // quantization (~2e-4) across the 0.95→0.0 linear
                // discontinuity into ~2e-3 noise and mask the model-math
                // residual this gate pins.
                rgba[i + 1] = (y as u8).wrapping_mul(4);
                rgba[i + 2] = 10;
                rgba[i + 3] = 255;
            }
        }

        let out_w = 64u32;
        let out_h = 32u32;
        // Yaw + pitch so output bearings sweep the full camera z range
        // (including θ > 90° when fov_deg > 180 — legal past z = 0).
        let (sy, cy) = 18.0f64.to_radians().sin_cos();
        let (sp, cp) = 10.0f64.to_radians().sin_cos();
        let r_cw_f = [
            [cy, -sy * sp, sy * cp],
            [0.0, cp, sp],
            [-sy, -cy * sp, cy * cp],
        ];
        let mut r_cw = [[0.0f32; 3]; 3];
        for (r, rf) in r_cw.iter_mut().zip(r_cw_f.iter()) {
            *r = [rf[0] as f32, rf[1] as f32, rf[2] as f32];
        }

        let lens = fisheye_lens(src_w, src_h, fov_deg, fullframe, factor, k1, k2, p1, p2);
        let mask = [255u8];
        let sampler = WarpSampler::new(device.clone(), queue.clone())?;
        let gpu = sampler.sample_tile_spherical_rgba8(
            src_w,
            src_h,
            &rgba,
            InputDecode::AssumeSRGB,
            1,
            1,
            &mask,
            out_w,
            out_h,
            0,
            0,
            out_w,
            out_h,
            r_cw,
            lens,
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0],
            1.0,
            1.0,
            0,
            false,
        )?;

        let img = image::RgbaImage::from_raw(src_w, src_h, rgba).unwrap();
        let mut max_err = 0.0f32;
        let mut covered = 0usize;
        for y in 0..out_h {
            for x in 0..out_w {
                let wdir = world_dir_spherical(out_w, out_h, x, y);
                let Some((sx, sy)) = project_fisheye(r_cw_f, src_w, src_h, &lens, wdir) else {
                    continue;
                };
                let rgb = sample_gpu_equiv_linear_rgb_srgb(&img, sx, sy);
                let p = (y as usize) * (out_w as usize) + (x as usize);
                let g = gpu[p];
                anyhow::ensure!(g[3] > 0.0, "covered pixel ({x},{y}) came back transparent");
                covered += 1;
                max_err = max_err.max((g[0] - rgb[0]).abs());
                max_err = max_err.max((g[1] - rgb[1]).abs());
                max_err = max_err.max((g[2] - rgb[2]).abs());
            }
        }
        // Coverage sanity: a broken cull (blanking everything or admitting
        // nothing) must fail loudly, not just "agree with itself".
        anyhow::ensure!(
            covered > (out_w as usize) * (out_h as usize) / 20,
            "fisheye coverage suspiciously small: {covered}"
        );
        // With conventions matched the residual is hardware bilinear weight
        // quantization + f32 trig noise (measured 2.1e-4..2.6e-4 across the
        // pinhole/fisheye kernels on Metal) — 1e-3 keeps ~4x backend
        // headroom and is 20x tighter than the pre-convention-fix 2e-2.
        anyhow::ensure!(max_err <= 1e-3, "max_err={max_err}");
        Ok(())
    }

    pub fn gpu_warp_fisheye_circular180_matches_cpu() -> anyhow::Result<()> {
        // Canonical 180° circular fisheye, zero distortion (pure equidistant).
        gpu_warp_fisheye_matches_cpu(180.0, false, 0.0, 0.0, 0.0, 0.0, 0.0)
    }

    /// Fisheye-factor morph parity: t = +0.6
    /// (equidistant→rectilinear side) with zero distortion.
    pub fn gpu_warp_fisheye_morph_rectilinear_side_matches_cpu() -> anyhow::Result<()> {
        gpu_warp_fisheye_matches_cpu(120.0, false, 0.6, 0.0, 0.0, 0.0, 0.0)
    }

    /// Fisheye-factor morph parity: t = −0.75 (equidistant→orthographic
    /// side) with zero distortion.
    pub fn gpu_warp_fisheye_morph_orthographic_side_matches_cpu() -> anyhow::Result<()> {
        gpu_warp_fisheye_matches_cpu(150.0, false, -0.75, 0.0, 0.0, 0.0, 0.0)
    }

    /// Deliberate-output-change golden (ADR-0026 residual removal,
    /// 2026-10-13): pins the kernel's center-sampling convention
    /// (`uv = (sx + 0.5)/dim`, texel i centered at i — the CPU reference
    /// convention, `render::warp::sample_bilinear_rgba8`). This changes GPU
    /// render bytes for every lens model (pinhole included); the previous
    /// endpoint-normalized `uv = sx/(dim−1)` was the documented ≤½-texel
    /// offset behind the old ≤2-byte end-to-end gates.
    ///
    /// Two fixtures:
    /// - 5x5/5x5 identity, focal 1: output pixel (2,1) projects to source
    ///   (2.0, 1.0) EXACTLY (lon=0, lat=45° ⇒ slat/clat=1.0 in f32), so the
    ///   hardware sample must return the exact texel value — the definition
    ///   of center sampling.
    /// - 64x32/64x32 identity, focal 60: the covered footprint sweeps the
    ///   full source grid, so the old-convention expectation deviates by a
    ///   large margin (anti-vacuous: reverting the kernel uv fails here
    ///   loudly, not silently within tolerance).
    ///
    /// Byte-level exactness is proven end-to-end by the quality-render gates
    /// in `crates/panobella-core/tests/gpu_parity.rs`; this kernel-level
    /// golden pins the convention itself against the f64 reference.
    pub fn gpu_warp_center_sampling_convention_golden() -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let device = _device;
        let queue = _queue;

        // Fixture B: full-range sweep, old-vs-new discrimination.
        let src_w = 64u32;
        let src_h = 32u32;
        let mut rgba = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * (src_w as usize) + x) * 4;
                rgba[i] = (x as u8).wrapping_mul(4);
                rgba[i + 1] = (y as u8).wrapping_mul(8);
                rgba[i + 2] = 10;
                rgba[i + 3] = 255;
            }
        }
        let out_w = 64u32;
        let out_h = 32u32;
        let r_cw_f = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let focal = 60.0f32;
        let gpu = warp_sample_tile_spherical_pinhole_rgba8_srgb(
            &device, &queue, src_w, src_h, &rgba, out_w, out_h, 0, 0, out_w, out_h, r_cw_f, focal,
        )?;

        let img = image::RgbaImage::from_raw(src_w, src_h, rgba).unwrap();
        let mut max_new_err = 0.0f64;
        let mut max_conv_gap = 0.0f64;
        let mut covered = 0usize;
        for y in 0..out_h {
            for x in 0..out_w {
                let wdir = world_dir_spherical(out_w, out_h, x, y);
                let Some((sx, sy)) = project_pinhole(src_w, src_h, focal as f64, wdir) else {
                    continue;
                };
                covered += 1;
                let expected_new = sample_bilinear_linear_rgb_srgb(&img, sx, sy);
                let expected_old = sample_old_endpoint_convention_linear_rgb_srgb(&img, sx, sy);
                let p = (y as usize) * (out_w as usize) + (x as usize);
                let g = gpu[p];
                for c in 0..3 {
                    max_new_err = max_new_err.max((g[c] - expected_new[c]).abs() as f64);
                    max_conv_gap =
                        max_conv_gap.max((expected_new[c] - expected_old[c]).abs() as f64);
                }
            }
        }
        // With conventions matched the residual is hardware bilinear weight
        // quantization + f32 trig noise (measured 2.1e-4 on this fixture;
        // see the fisheye gates for the 1e-3 bar rationale).
        anyhow::ensure!(
            covered >= 24,
            "convention golden coverage suspiciously small: {covered} (the \
             identity f=60 footprint is narrow by design but sweeps the full \
             source grid)"
        );
        // Anti-vacuous: the fixture must actually distinguish the two
        // conventions (the removed endpoint normalization sat up to ½ texel
        // off; over this footprint that is many linear units — measured
        // 1.76e-2, ~85x the parity residual).
        anyhow::ensure!(
            max_conv_gap > 1e-3,
            "convention golden is vacuous: max_conv_gap={max_conv_gap}"
        );
        anyhow::ensure!(
            max_new_err <= 1e-3,
            "convention golden: gpu deviates from center-sampling reference: {max_new_err}"
        );

        // Fixture A: exact texel-center assertion. 5x5 source, y-ramp in
        // blue; output pixel (2,1) projects to source (2.0, 1.0) exactly.
        // Uploaded as Rgba8Unorm (AssumeLinear): plain unorm decode is exact
        // in hardware, so the returned f32 must equal texel/255 to f32
        // precision — a true exactness pin. (With Rgba8UnormSrgb the
        // hardware sRGB decode itself is an approximation on some adapters —
        // measured ~2.5e-3 relative at 32/255, ~8e-5 at 200/255 on this
        // machine — far below half a byte after re-encode, but it would mask
        // an exactness claim at f32 level.)
        // Under center sampling this returns texel (2,1) exactly; the removed
        // endpoint convention sampled qy = 1·5/4 − 0.5 = 0.75 instead
        // (byte-visible: encoded 27 vs 32).
        let sw = 5u32;
        let sh = 5u32;
        let mut rgba5 = vec![0u8; (sw as usize) * (sh as usize) * 4];
        for y in 0..sh as usize {
            for x in 0..sw as usize {
                let i = (y * (sw as usize) + x) * 4;
                rgba5[i] = 200;
                rgba5[i + 1] = 100;
                rgba5[i + 2] = (y as u8).wrapping_mul(32);
                rgba5[i + 3] = 255;
            }
        }
        let sampler5 = WarpSampler::new(device.clone(), queue.clone())?;
        let gpu5 = sampler5.sample_tile_spherical_rgba8(
            sw,
            sh,
            &rgba5,
            InputDecode::AssumeLinear,
            1,
            1,
            &[255u8],
            5,
            5,
            0,
            0,
            5,
            5,
            r_cw_f,
            LensRadtanParamsF32 {
                fx: 1.0,
                fy: 1.0,
                cx: 2.0,
                cy: 2.0,
                k1: 0.0,
                k2: 0.0,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                lens_model: LENS_MODEL_PINHOLE_RADTAN,
                fov_theta_max: 0.0,
                fisheye_factor: 0.0,
            },
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0],
            1.0,
            1.0,
            0,
            false,
        )?;
        // (2,1): u=v=1/4 ⇒ lat=45°, lon=0 ⇒ (sx,sy)=(2.0,1.0) exact in f32.
        let wdir = world_dir_spherical(5, 5, 2, 1);
        let (sx, sy) = project_pinhole(sw, sh, 1.0, wdir).expect("(2,1) must be covered");
        anyhow::ensure!(
            (sx - 2.0).abs() < 1e-9 && (sy - 1.0).abs() < 1e-9,
            "fixture drift: projected ({sx},{sy}), expected (2.0, 1.0)"
        );
        // Pixel (x=2, y=1) of the 5-wide tile: index y*out_w + x.
        let g = gpu5[5 + 2];
        let exact = [
            200.0 / 255.0,
            100.0 / 255.0,
            32.0 / 255.0, // texel (2,1) blue = y*32
        ];
        for c in 0..3 {
            anyhow::ensure!(
                (g[c] - exact[c]).abs() <= 1e-6,
                "texel-center sample off: ch{c} gpu={} exact={}",
                g[c],
                exact[c]
            );
        }
        Ok(())
    }

    pub fn gpu_warp_fisheye_fullframe210_with_distortion_matches_cpu() -> anyhow::Result<()> {
        // 210° full-frame (past-90° bearings legal; Laowa parity) with
        // non-zero k/p composed on the ANGLE-domain radius.
        gpu_warp_fisheye_matches_cpu(210.0, true, 0.0, -0.12, 0.03, 0.001, -0.002)
    }

    pub fn gpu_warp_matches_cpu_on_simple_case() -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let device = _device;
        let queue = _queue;

        let src_w = 64u32;
        let src_h = 32u32;
        let mut rgba = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * (src_w as usize) + x) * 4;
                rgba[i] = (x as u8).wrapping_mul(4);
                rgba[i + 1] = (y as u8).wrapping_mul(8);
                rgba[i + 2] = 10;
                rgba[i + 3] = 255;
            }
        }

        let out_w = 64u32;
        let out_h = 32u32;
        let tile_x0 = 0u32;
        let tile_y0 = 0u32;
        let tile_w = 64u32;
        let tile_h = 32u32;
        let r_cw_f = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let focal = 60.0f32;

        let gpu = warp_sample_tile_spherical_pinhole_rgba8_srgb(
            &device, &queue, src_w, src_h, &rgba, out_w, out_h, tile_x0, tile_y0, tile_w, tile_h,
            r_cw_f, focal,
        )?;

        let img = image::RgbaImage::from_raw(src_w, src_h, rgba).unwrap();
        let mut max_err = 0.0f32;
        for y in 0..tile_h {
            for x in 0..tile_w {
                let wdir = world_dir_spherical(out_w, out_h, x, y);
                let Some((sx, sy)) = project_pinhole(src_w, src_h, focal as f64, wdir) else {
                    continue;
                };
                let rgb = sample_bilinear_linear_rgb_srgb(&img, sx, sy);
                let p = (y as usize) * (tile_w as usize) + (x as usize);
                let g = gpu[p];
                max_err = max_err.max((g[0] - rgb[0]).abs());
                max_err = max_err.max((g[1] - rgb[1]).abs());
                max_err = max_err.max((g[2] - rgb[2]).abs());
            }
        }
        // See the fisheye gates: measured 2.1e-4 (pinhole), bar 1e-3.
        anyhow::ensure!(max_err <= 1e-3, "max_err={max_err}");
        Ok(())
    }

    /// Source-alpha coverage, real GPU execution: a source with an
    /// alpha-0 square (garbage RGB underneath) must produce ZERO tile alpha
    /// — and zero RGB — where the projection lands strictly inside the
    /// square, because the kernel folds the sampled source alpha (thresholded
    /// at ALPHA_MIN_COVERAGE) into the tile weight; the consuming render loop
    /// treats tile alpha 0 as "no sample". Opaque areas keep their exact
    /// alpha (1.0 here: mask 255, feather off) and normal RGB parity — the
    /// fold is exact for fully-opaque sources.
    pub fn gpu_warp_transparent_source_zero_coverage() -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let device = _device;
        let queue = _queue;

        let src_w = 64u32;
        let src_h = 32u32;
        let mut rgba = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * (src_w as usize) + x) * 4;
                let in_square = (16..48).contains(&x) && (8..24).contains(&y);
                if in_square {
                    // Garbage magenta under alpha 0.
                    rgba[i] = 255;
                    rgba[i + 1] = 0;
                    rgba[i + 2] = 255;
                    rgba[i + 3] = 0;
                } else {
                    rgba[i] = (x as u8).wrapping_mul(4);
                    rgba[i + 1] = (y as u8).wrapping_mul(8);
                    rgba[i + 2] = 10;
                    rgba[i + 3] = 255;
                }
            }
        }

        let out_w = 64u32;
        let out_h = 32u32;
        let r_cw_f = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let focal = 60.0f32;

        let gpu = warp_sample_tile_spherical_pinhole_rgba8_srgb(
            &device, &queue, src_w, src_h, &rgba, out_w, out_h, 0, 0, out_w, out_h, r_cw_f, focal,
        )?;

        let img = image::RgbaImage::from_raw(src_w, src_h, rgba).unwrap();
        let mut checked_square = 0usize;
        let mut checked_opaque = 0usize;
        let mut max_err = 0.0f32;
        for y in 0..out_h {
            for x in 0..out_w {
                let wdir = world_dir_spherical(out_w, out_h, x, y);
                let Some((sx, sy)) = project_pinhole(src_w, src_h, focal as f64, wdir) else {
                    continue;
                };
                let p = (y as usize) * (out_w as usize) + (x as usize);
                let g = gpu[p];
                // Strictly inside the square: the bilinear support sits fully
                // on alpha-0 texels, so the tile must carry zero alpha/RGB.
                if (17.0..=46.0).contains(&sx) && (9.0..=22.0).contains(&sy) {
                    checked_square += 1;
                    anyhow::ensure!(
                        g[3] == 0.0,
                        "square pixel ({x},{y}) must have zero coverage, got alpha {}",
                        g[3]
                    );
                    anyhow::ensure!(
                        g[0] == 0.0 && g[1] == 0.0 && g[2] == 0.0,
                        "square pixel ({x},{y}) must carry zero RGB, got {:?}",
                        &g[..3]
                    );
                } else if (2.0..=((src_w - 3) as f64)).contains(&sx)
                    && (2.0..=((src_h - 3) as f64)).contains(&sy)
                    && !((14.0..=49.0).contains(&sx) && (6.0..=25.0).contains(&sy))
                {
                    // Well inside the opaque region (bilinear support clear
                    // of the square): exact alpha 1.0 and normal RGB parity
                    // (the opaque shortcut keeps the plain bilinear).
                    checked_opaque += 1;
                    anyhow::ensure!(
                        g[3] == 1.0,
                        "opaque pixel ({x},{y}) must keep exact alpha 1.0, got {}",
                        g[3]
                    );
                    let rgb = sample_bilinear_linear_rgb_srgb(&img, sx, sy);
                    for c in 0..3 {
                        max_err = max_err.max((g[c] - rgb[c]).abs());
                    }
                }
            }
        }
        anyhow::ensure!(checked_square > 0, "probe must hit the square");
        anyhow::ensure!(checked_opaque > 0, "probe must hit the opaque region");
        anyhow::ensure!(max_err <= 1e-3, "opaque RGB parity max_err={max_err}");
        Ok(())
    }

    /// CPU reference for the PARTIAL-alpha RGB half, mirroring
    /// `panobella_core::sample::bilinear_linear_rgba` (the crate does not
    /// depend on core): bilinear over sRGB-decoded straight texels; at
    /// partial sampled coverage the RGB is the alpha-weighted bilinear
    /// UN-premultiplied (garbage under transparent texels cannot tint), at
    /// alpha >= 1 the plain bilinear is kept (byte-identity shortcut). The
    /// alpha half is the plain linear alpha lerp. f64 weights, f32 values —
    /// the same precision contract as the core reference.
    fn sample_bilinear_linear_rgba_unpremul_srgb(
        img: &image::RgbaImage,
        x: f64,
        y: f64,
    ) -> ([f32; 3], f32) {
        let w = img.width() as f64;
        let h = img.height() as f64;
        if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
            return ([0.0, 0.0, 0.0], 0.0);
        }
        let x0 = x.floor();
        let y0 = y.floor();
        let x1 = (x0 + 1.0).min(w - 1.0);
        let y1 = (y0 + 1.0).min(h - 1.0);
        let tx = (x - x0) as f32;
        let ty = (y - y0) as f32;
        let get = |px: u32, py: u32| -> ([f32; 3], f32) {
            let p = img.get_pixel(px, py).0;
            (
                [
                    srgb_u8_to_linear_f32(p[0]),
                    srgb_u8_to_linear_f32(p[1]),
                    srgb_u8_to_linear_f32(p[2]),
                ],
                (p[3] as f32) / 255.0,
            )
        };
        let (p00, a00) = get(x0 as u32, y0 as u32);
        let (p10, a10) = get(x1 as u32, y0 as u32);
        let (p01, a01) = get(x0 as u32, y1 as u32);
        let (p11, a11) = get(x1 as u32, y1 as u32);
        let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
        let rgb = [
            lerp(lerp(p00[0], p10[0], tx), lerp(p01[0], p11[0], tx), ty),
            lerp(lerp(p00[1], p10[1], tx), lerp(p01[1], p11[1], tx), ty),
            lerp(lerp(p00[2], p10[2], tx), lerp(p01[2], p11[2], tx), ty),
        ];
        let alpha = lerp(lerp(a00, a10, tx), lerp(a01, a11, tx), ty);
        if alpha >= 1.0 {
            return (rgb, alpha);
        }
        let (w00, w10, w01, w11) = (
            (1.0 - tx) * (1.0 - ty),
            tx * (1.0 - ty),
            (1.0 - tx) * ty,
            tx * ty,
        );
        let den = w00 * a00 + w10 * a10 + w01 * a01 + w11 * a11;
        if den <= 0.0 {
            return ([0.0, 0.0, 0.0], alpha);
        }
        let premul = [
            (w00 * a00 * p00[0] + w10 * a10 * p10[0] + w01 * a01 * p01[0] + w11 * a11 * p11[0])
                / den,
            (w00 * a00 * p00[1] + w10 * a10 * p10[1] + w01 * a01 * p01[1] + w11 * a11 * p11[1])
                / den,
            (w00 * a00 * p00[2] + w10 * a10 * p10[2] + w01 * a01 * p01[2] + w11 * a11 * p11[2])
                / den,
        ];
        (premul, alpha)
    }

    /// Alpha-oracle for the documented PARTIAL-source-alpha GPU gap (deep
    /// dive, follow-up on): a colored content field with a SMOOTH alpha
    /// ramp (garbage magenta stored under the alpha-0 region, the realistic
    /// straight-PNG edge case) sampled through the real kernel, compared
    /// per-pixel against the CPU un-premultiplied reference sampler.
    ///
    /// Pins the documented claim structurally and quantifies it:
    ///   1. alpha parity holds everywhere (the alpha channel filters
    ///      identically, threshold fold included);
    ///   2. every pixel whose bilinear support is FULLY opaque keeps RGB
    ///      parity <= 1e-3 (the opaque shortcut);
    ///   3. every pixel whose RGB differs beyond f32 noise has at least one
    ///      SUB-OPAQUE texel in its 2x2 support — the tint cannot reach
    ///      farther than 1 source texel from a partial-alpha texel (the
    ///      "<=1-texel skirt" claim);
    ///   4. the measured worst-case tint magnitude is printed (test output)
    ///      together with the alpha-weighted visible tint. The raw
    ///      straight-mix delta at a skirt pixel approaches the full
    ///      garbage-vs-content distance as the bilinear weight shifts onto
    ///      the transparent texel (alpha -> 0 there, so the weights-only
    ///      blend attenuates it — but sole-contributor composite pixels show
    ///      plate RGB directly). The hard bars only catch unbounded
    ///      regressions; the tight numbers live in the evidence record.
    pub fn gpu_warp_partial_alpha_ramp_tint_confined_to_support() -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let device = _device;
        let queue = _queue;

        let src_w = 128u32;
        let src_h = 64u32;
        let mut rgba = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * (src_w as usize) + x) * 4;
                // Visible content: warm constant. Alpha: opaque plateau, then
                // a 64-texel linear ramp down to 0, then transparent.
                let alpha: u8 = if x < 32 {
                    255
                } else if x < 96 {
                    (255u32 * (96 - x) as u32 / 64) as u8
                } else {
                    0
                };
                // Ramp texels keep the CONTENT color (a straight-alpha PNG
                // edge); garbage magenta only under the alpha-0 region.
                rgba[i] = if alpha == 0 { 255 } else { 200 };
                rgba[i + 1] = if alpha == 0 { 0 } else { 120 };
                rgba[i + 2] = if alpha == 0 { 255 } else { 40 };
                rgba[i + 3] = alpha;
            }
        }

        // Dense sweep: ~0.3 source texels per output column so the 1-texel
        // skirt at the transparent edge is crossed repeatedly across the
        // full bilinear-phase range instead of at one lucky grid phase.
        let out_w = 2048u32;
        let out_h = 256u32;
        let r_cw_f = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let focal = 90.0f32;

        let gpu = warp_sample_tile_spherical_pinhole_rgba8_srgb(
            &device, &queue, src_w, src_h, &rgba, out_w, out_h, 0, 0, out_w, out_h, r_cw_f, focal,
        )?;

        let img = image::RgbaImage::from_raw(src_w, src_h, rgba).unwrap();
        let mut covered = 0usize;
        let mut clean_checked = 0usize;
        let mut tinted = 0usize;
        let mut max_clean_err = 0.0f32;
        let mut max_tint = 0.0f32;
        let mut max_visible_tint = 0.0f32; // tint x CPU alpha (what the weights-only blend lets through)
        let mut max_alpha_err = 0.0f32;
        for y in 0..out_h {
            for x in 0..out_w {
                let wdir = world_dir_spherical(out_w, out_h, x, y);
                let Some((sx, sy)) = project_pinhole(src_w, src_h, focal as f64, wdir) else {
                    continue;
                };
                let p = (y as usize) * (out_w as usize) + (x as usize);
                let g = gpu[p];
                let (rgb_ref, a_ref) = sample_bilinear_linear_rgba_unpremul_srgb(&img, sx, sy);
                let a_ref_t = if a_ref > 1.0 / 255.0 { a_ref } else { 0.0 };
                max_alpha_err = max_alpha_err.max((g[3] - a_ref_t).abs());
                anyhow::ensure!(
                    (g[3] - a_ref_t).abs() <= 2e-3,
                    "alpha parity at ({x},{y}): gpu={} ref={a_ref_t}",
                    g[3]
                );
                if g[3] == 0.0 {
                    continue;
                }
                covered += 1;
                // Support footprint (texel centers at integers, bounds
                // [0, dim-1] — the shared CPU/GPU sampling convention).
                let x0 = sx.floor() as i32;
                let y0 = sy.floor() as i32;
                let support_subopaque = [x0, x0 + 1].iter().any(|&xx| {
                    [y0, y0 + 1].iter().any(|&yy| {
                        let (ux, uy) =
                            (xx.clamp(0, src_w as i32 - 1), yy.clamp(0, src_h as i32 - 1));
                        img.get_pixel(ux as u32, uy as u32).0[3] < 255
                    })
                });
                let d = (0..3)
                    .map(|c| (g[c] - rgb_ref[c]).abs())
                    .fold(0.0f32, f32::max);
                if !support_subopaque {
                    clean_checked += 1;
                    max_clean_err = max_clean_err.max(d);
                    anyhow::ensure!(
                        d <= 1e-3,
                        "fully-opaque support must keep RGB parity: ({x},{y}) d={d}"
                    );
                } else {
                    tinted += 1;
                    max_tint = max_tint.max(d);
                    max_visible_tint = max_visible_tint.max(d * a_ref_t);
                }
            }
        }
        // Anti-vacuous: the ramp must actually be exercised on both sides.
        anyhow::ensure!(covered > 2000, "covered={covered}");
        anyhow::ensure!(clean_checked > 500, "clean={clean_checked}");
        anyhow::ensure!(tinted > 200, "tinted={tinted}");
        // The pinned numbers (this host, Metal): printed for the evidence
        // record; the hard bars only catch unbounded regressions.
        eprintln!(
            "alpha-ramp oracle: covered={covered} clean={clean_checked} tinted={tinted} \
             max_clean_err={max_clean_err:.3e} max_tint={max_tint:.4} \
             max_visible_tint(alpha-weighted)={max_visible_tint:.4} max_alpha_err={max_alpha_err:.2e}"
        );
        anyhow::ensure!(max_clean_err <= 1e-3);
        anyhow::ensure!(max_tint <= 1.0, "unbounded RGB divergence: {max_tint}");
        Ok(())
    }

    /// Fold-over guard, real GPU execution: with a barrel lens
    /// (k1 = −0.3) the radtan forward polynomial folds bearings between
    /// ≈46.6° and ≈61.3° off-axis back INTO the frame. Those output pixels
    /// must yield ZERO coverage on the GPU (alpha 0) and the f64 reference
    /// must reject them identically, while the unguarded polynomial would
    /// have landed them in-bounds (anti-vacuous: without the guard this
    /// test's ghost pixels carry content). Covered pixels keep normal
    /// CPU/GPU parity.
    pub fn gpu_warp_radtan_fold_guard_no_coverage() -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let device = _device;
        let queue = _queue;

        let src_w = 64u32;
        let src_h = 48u32;
        let mut rgba = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * (src_w as usize) + x) * 4;
                rgba[i] = (x as u8).wrapping_mul(4);
                rgba[i + 1] = (y as u8).wrapping_mul(4);
                rgba[i + 2] = 10;
                rgba[i + 3] = 255;
            }
        }

        let out_w = 64u32;
        let out_h = 32u32;
        // Identity rotation: the spherical sweep crosses the fold band
        // (|lon|/|lat| = 46.6°..61.3° off-axis) with v.z > 0.
        let r_cw_f = [[1.0f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let mut r_cw = [[0.0f32; 3]; 3];
        for (r, rf) in r_cw.iter_mut().zip(r_cw_f.iter()) {
            *r = [rf[0] as f32, rf[1] as f32, rf[2] as f32];
        }
        // Mirrors LensParams::from_image_size_default(64, 48) plus the
        // audit's barrel coefficient.
        let lens = LensRadtanParamsF32 {
            fx: 51.2,
            fy: 51.2,
            cx: 31.5,
            cy: 23.5,
            k1: -0.3,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            lens_model: LENS_MODEL_PINHOLE_RADTAN,
            fov_theta_max: 0.0,
            fisheye_factor: 0.0,
        };
        let mask = [255u8];
        let sampler = WarpSampler::new(device.clone(), queue.clone())?;
        let gpu = sampler.sample_tile_spherical_rgba8(
            src_w,
            src_h,
            &rgba,
            InputDecode::AssumeSRGB,
            1,
            1,
            &mask,
            out_w,
            out_h,
            0,
            0,
            out_w,
            out_h,
            r_cw,
            lens,
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0],
            1.0,
            1.0,
            0,
            false,
        )?;

        let img = image::RgbaImage::from_raw(src_w, src_h, rgba).unwrap();
        let mut max_err = 0.0f32;
        let mut covered = 0usize;
        let mut ghost_pixels = 0usize;
        let mut guard_rejected = 0usize;
        for y in 0..out_h {
            for x in 0..out_w {
                let wdir = world_dir_spherical(out_w, out_h, x, y);
                let v = [
                    r_cw_f[0][0] * wdir[0] + r_cw_f[0][1] * wdir[1] + r_cw_f[0][2] * wdir[2],
                    r_cw_f[1][0] * wdir[0] + r_cw_f[1][1] * wdir[1] + r_cw_f[1][2] * wdir[2],
                    r_cw_f[2][0] * wdir[0] + r_cw_f[2][1] * wdir[1] + r_cw_f[2][2] * wdir[2],
                ];
                if v[2] <= 1e-9 {
                    continue;
                }
                let gx = v[0] / v[2];
                let gy = -v[1] / v[2];
                let r2 = gx * gx + gy * gy;
                let radial = 1.0 - 0.3 * r2;
                let xd = gx * radial;
                let yd = gy * radial;
                let sxu = 31.5 + 51.2 * xd;
                let syu = 23.5 + 51.2 * yd;
                let unguarded_in_bounds = sxu >= 0.0
                    && syu >= 0.0
                    && sxu <= (src_w - 1) as f64
                    && syu <= (src_h - 1) as f64;

                let p = (y as usize) * (out_w as usize) + (x as usize);
                let g = gpu[p];
                match project_radtan(r_cw_f, src_w, src_h, &lens, wdir) {
                    Some((sx, sy)) => {
                        anyhow::ensure!(
                            g[3] > 0.0,
                            "covered pixel ({x},{y}) came back transparent"
                        );
                        covered += 1;
                        let rgb = sample_gpu_equiv_linear_rgb_srgb(&img, sx, sy);
                        for c in 0..3 {
                            max_err = max_err.max((g[c] - rgb[c]).abs());
                        }
                    }
                    None => {
                        guard_rejected += 1;
                        anyhow::ensure!(
                            g[3] == 0.0,
                            "rejected pixel ({x},{y}) must have zero coverage, got alpha {}",
                            g[3]
                        );
                        if unguarded_in_bounds {
                            // The unguarded polynomial lands in-frame: this
                            // is exactly the mirrored-ghost band the guard
                            // exists to kill.
                            ghost_pixels += 1;
                        }
                    }
                }
            }
        }
        // Anti-vacuous: the fold band must actually produce in-frame ghost
        // landings on this fixture (otherwise the test proves nothing).
        anyhow::ensure!(
            ghost_pixels >= 1,
            "fixture has no in-frame folded samples (ghost_pixels={ghost_pixels}) — \
             the sweep must cross the 46.6°..61.3° band"
        );
        // Coverage sanity both ways: enough legitimately covered pixels and
        // enough rejected ones that neither branch is vacuous.
        anyhow::ensure!(covered >= 16, "coverage suspiciously small: {covered}");
        anyhow::ensure!(
            guard_rejected >= ghost_pixels,
            "guard rejected {guard_rejected}, ghost {ghost_pixels}"
        );
        anyhow::ensure!(max_err <= 1e-3, "max_err={max_err}");
        Ok(())
    }
}

#[cfg(test)]
mod p3_allocation_fallback_tests {
    use super::*;

    /// Controlled allocation-failure proof: on a REAL adapter with
    /// deliberately constrained required limits, the guard layer must return
    /// clean `Err`s (never panic, never hit wgpu validation) for workloads
    /// over the device's dimension/buffer limits — the contract the
    /// render-path CPU fallback depends on.
    #[test]
    fn constrained_device_rejects_over_limit_workloads_cleanly() {
        let result: anyhow::Result<(wgpu::Device, wgpu::Queue)> = pollster::block_on(async {
            let instance = wgpu::Instance::default();
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .map_err(|e| anyhow::anyhow!("no wgpu adapter available: {e}"))?;
            // Constraints well below any real adapter: 256-px textures, 1 MiB
            // buffers/bindings.
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    required_limits: wgpu::Limits {
                        max_texture_dimension_2d: 256,
                        max_buffer_size: 1 << 20,
                        max_storage_buffer_binding_size: 1 << 20,
                        ..wgpu::Limits::default()
                    },
                    ..Default::default()
                })
                .await
                .map_err(|e| anyhow::anyhow!("request_device failed: {e}"))?;
            Ok((device, queue))
        });
        let (device, queue) = match result {
            Ok(gpu) => gpu,
            Err(e) if crate::render_kernels::is_adapter_absent(&e) => {
                eprintln!("P3 allocation test: no wgpu adapter; skipping");
                return;
            }
            Err(e) => panic!("P3 allocation test: {e:#}"),
        };
        let sampler = WarpSampler::new(device.clone(), queue).expect("pipeline under tiny limits");

        // Dimension limit: 512-px source against a 256-px device.
        let src_w = 512u32;
        let src_h = 512u32;
        let rgba = vec![128u8; (src_w as usize) * (src_h as usize) * 4];
        let Err(err) = sampler.upload_rgba8_with_mask(
            src_w,
            src_h,
            &rgba,
            InputDecode::AssumeSRGB,
            src_w,
            src_h,
            &vec![255u8; (src_w as usize) * (src_h as usize)],
        ) else {
            panic!("over-dimension upload must fail cleanly");
        };
        let msg = format!("{err:#}");
        assert!(
            msg.contains("exceeds GPU dimension limit"),
            "unexpected error: {msg}"
        );

        // Buffer limit: upload fits (dims within 4096-class texture limits is
        // not needed here — use a small source), then a tile whose output
        // storage (tile_w*tile_h*16 B) exceeds the 1 MiB buffer limit.
        let small_w = 64u32;
        let small_h = 64u32;
        let input = sampler
            .upload_rgba8_with_mask(
                small_w,
                small_h,
                &vec![128u8; (small_w as usize) * (small_h as usize) * 4],
                InputDecode::AssumeSRGB,
                small_w,
                small_h,
                &vec![255u8; (small_w as usize) * (small_h as usize)],
            )
            .expect("64x64 upload fits all constrained limits");
        // 512x512 tile = 4 MiB output > 1 MiB max_buffer_size.
        let Err(err) = sampler.sample_tile_spherical_from_cached(
            &input,
            512,
            512,
            0,
            0,
            512,
            512,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            LensRadtanParamsF32 {
                fx: 300.0,
                fy: 300.0,
                cx: 256.0,
                cy: 256.0,
                k1: 0.0,
                k2: 0.0,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                lens_model: LENS_MODEL_PINHOLE_RADTAN,
                fisheye_factor: 0.0,
                fov_theta_max: 0.0,
            },
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0],
            1.0,
            0.0,
            0,
            false,
        ) else {
            panic!("over-buffer tile dispatch must fail cleanly");
        };
        let msg = format!("{err:#}");
        assert!(
            msg.contains("storage buffer")
                || msg.contains("buffer") && (msg.contains("limit") || msg.contains("exceeds")),
            "unexpected error: {msg}"
        );
    }
}
