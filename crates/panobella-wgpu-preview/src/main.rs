#![forbid(unsafe_code)]
fn main() -> anyhow::Result<()> {
    #[cfg(not(feature = "wgpu"))]
    {
        println!("WGPU tools: build with --features wgpu");
        Ok(())
    }

    #[cfg(feature = "wgpu")]
    {
        panobella_wgpu_preview::run()
    }
}

#[cfg(feature = "wgpu")]
mod panobella_wgpu_preview {
    use anyhow::Context as _;
    use clap::{Parser, Subcommand};
    use serde::Deserialize;
    use wgpu::util::DeviceExt;
    use winit::{
        dpi::PhysicalSize,
        event::{ElementState, Event, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        keyboard::{Key, NamedKey},
        window::{Fullscreen, WindowAttributes},
    };

    #[derive(Parser, Debug)]
    #[command(name = "panobella-wgpu-preview")]
    #[command(version)]
    #[command(about = "Standalone WGPU preview and GPU tools")]
    struct Args {
        #[command(subcommand)]
        command: Command,
    }

    #[derive(Subcommand, Debug)]
    enum Command {
        /// Open an interactive perspective viewer for an equirectangular panorama.
        Preview {
            /// Input path:
            /// - mono image (png/jpg/tif...)
            /// - combined stereo image (SBS/OU)
            /// - `stereo_export.json` produced by `panobella-cli export`
            #[arg(long, alias = "image")]
            input: std::path::PathBuf,

            /// Explicit left-eye image path (separate stereo).
            #[arg(long)]
            left: Option<std::path::PathBuf>,

            /// Explicit right-eye image path (separate stereo).
            #[arg(long)]
            right: Option<std::path::PathBuf>,

            /// Stereo layout hint: auto|separate|sbs|ou (default: auto).
            #[arg(long, default_value = "auto")]
            layout: String,
        },

        /// GPU blend `image_a` and `image_b` using `mask` (red channel), writing `output` PNG.
        Blend {
            #[arg(long)]
            image_a: std::path::PathBuf,
            #[arg(long)]
            image_b: std::path::PathBuf,
            #[arg(long)]
            mask: std::path::PathBuf,
            #[arg(long)]
            output: std::path::PathBuf,
        },

        /// Convert an equidistant fisheye image into an equirectangular panorama using a GPU compute shader.
        FisheyeToEquirect {
            #[arg(long)]
            image: std::path::PathBuf,
            #[arg(long, default_value_t = 160.0)]
            fov_diag_deg: f32,
            #[arg(long, default_value_t = 2048)]
            width: u32,
            #[arg(long, default_value_t = 1024)]
            height: u32,
            #[arg(long)]
            output: std::path::PathBuf,
        },
    }

    pub fn run() -> anyhow::Result<()> {
        let args = Args::parse();
        match args.command {
            Command::Preview {
                input,
                left,
                right,
                layout,
            } => pollster::block_on(run_preview(input, left, right, layout)),
            Command::Blend {
                image_a,
                image_b,
                mask,
                output,
            } => pollster::block_on(run_blend(image_a, image_b, mask, output)),
            Command::FisheyeToEquirect {
                image,
                fov_diag_deg,
                width,
                height,
                output,
            } => pollster::block_on(run_fisheye_to_equirect(
                image,
                fov_diag_deg,
                width,
                height,
                output,
            )),
        }
    }

    async fn create_device_and_queue(
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
    ) -> anyhow::Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: surface,
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| anyhow::anyhow!("no compatible GPU adapter found: {e}"))?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
                default_queue: wgpu::QueueDescriptor::default(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
            })
            .await?;

        Ok((adapter, device, queue))
    }

    fn load_rgba(path: &std::path::Path) -> anyhow::Result<image::RgbaImage> {
        let bytes = std::fs::read(path)?;
        Ok(image::load_from_memory(&bytes)?.to_rgba8())
    }

    fn encode_png_rgba(img: &image::RgbaImage) -> anyhow::Result<Vec<u8>> {
        use image::ImageEncoder as _;
        let mut out = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut out);
        encoder.write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )?;
        Ok(out)
    }

    fn upload_rgba_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        img: &image::RgbaImage,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> anyhow::Result<wgpu::Texture> {
        let (w, h) = img.dimensions();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let unpadded_bpr = w
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("width overflow"))?;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;

        let upload_bytes: Vec<u8>;
        let upload_slice: &[u8] = if padded_bpr == unpadded_bpr {
            img.as_raw()
        } else {
            let upload_len = (padded_bpr as usize)
                .checked_mul(h as usize)
                .ok_or_else(|| anyhow::anyhow!("upload buffer size overflow"))?;
            let mut padded = vec![0u8; upload_len];
            let src = img.as_raw();
            for row in 0..h as usize {
                let src_off = row * (unpadded_bpr as usize);
                let dst_off = row * (padded_bpr as usize);
                padded[dst_off..dst_off + (unpadded_bpr as usize)]
                    .copy_from_slice(&src[src_off..src_off + (unpadded_bpr as usize)]);
            }
            upload_bytes = padded;
            &upload_bytes
        };

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            upload_slice,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bpr),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        Ok(texture)
    }

    async fn readback_rgba_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
    ) -> anyhow::Result<Vec<u8>> {
        let unpadded_bpr = width
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("width overflow"))?;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;

        let buf_size = (padded_bpr as u64)
            .checked_mul(height as u64)
            .ok_or_else(|| anyhow::anyhow!("buffer size overflow"))?;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback buffer"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("readback encoder"),
        });

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        queue.submit(Some(encoder.finish()));

        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| anyhow::anyhow!("wgpu poll failed: {e:?}"))?;
        rx.recv()
            .map_err(|_| anyhow::anyhow!("wgpu map_async callback dropped"))?
            .map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
        let data = slice
            .get_mapped_range()
            .map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
        let mut out = vec![0u8; (unpadded_bpr as usize) * (height as usize)];
        for row in 0..height as usize {
            let src_off = row * (padded_bpr as usize);
            let dst_off = row * (unpadded_bpr as usize);
            out[dst_off..dst_off + (unpadded_bpr as usize)]
                .copy_from_slice(&data[src_off..src_off + (unpadded_bpr as usize)]);
        }
        drop(data);
        buffer.unmap();
        Ok(out)
    }

    async fn run_blend(
        image_a: std::path::PathBuf,
        image_b: std::path::PathBuf,
        mask: std::path::PathBuf,
        output: std::path::PathBuf,
    ) -> anyhow::Result<()> {
        let a = load_rgba(&image_a)?;
        let b = load_rgba(&image_b)?;
        let m = load_rgba(&mask)?;
        if a.dimensions() != b.dimensions() || a.dimensions() != m.dimensions() {
            anyhow::bail!(
                "image_a/image_b/mask must have identical dimensions (a={:?}, b={:?}, m={:?})",
                a.dimensions(),
                b.dimensions(),
                m.dimensions()
            );
        }
        let (w, h) = a.dimensions();

        let instance = wgpu::Instance::default();
        let (_adapter, device, queue) = create_device_and_queue(&instance, None).await?;

        let tex_a = upload_rgba_texture(
            &device,
            &queue,
            "image_a",
            &a,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        )?;
        let tex_b = upload_rgba_texture(
            &device,
            &queue,
            "image_b",
            &b,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        )?;
        let tex_m = upload_rgba_texture(
            &device,
            &queue,
            "mask",
            &m,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        )?;

        let out_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("output"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("final_blend.wgsl"),
            source: wgpu::ShaderSource::Wgsl(panobella_wgpu_plugin::final_blend_wgsl().into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blend bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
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
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blend bind group"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &tex_a.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &tex_b.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &tex_m.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &out_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blend pipeline layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("blend pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("blend_images"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("blend encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("blend pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        queue.submit(Some(encoder.finish()));

        let bytes = readback_rgba_texture(&device, &queue, &out_tex, w, h).await?;
        let out_img =
            image::RgbaImage::from_raw(w, h, bytes).ok_or_else(|| anyhow::anyhow!("bad output"))?;
        let png = encode_png_rgba(&out_img)?;
        std::fs::write(&output, png)?;
        Ok(())
    }

    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    struct FisheyeParams {
        fov_diag_deg: f32,
        _pad0: [f32; 3],
    }

    async fn run_fisheye_to_equirect(
        image: std::path::PathBuf,
        fov_diag_deg: f32,
        width: u32,
        height: u32,
        output: std::path::PathBuf,
    ) -> anyhow::Result<()> {
        let src = load_rgba(&image)?;
        let instance = wgpu::Instance::default();
        let (_adapter, device, queue) = create_device_and_queue(&instance, None).await?;

        let src_tex = upload_rgba_texture(
            &device,
            &queue,
            "fisheye source",
            &src,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        )?;
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let dst_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("equirect dst"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let params = FisheyeParams {
            fov_diag_deg,
            _pad0: [0.0; 3],
        };
        let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fisheye params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fisheye_to_equirect.wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                panobella_wgpu_plugin::fisheye_to_equirect_wgsl().into(),
            ),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fisheye bgl"),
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
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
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

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fisheye bind group"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &src_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &dst_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fisheye pipeline layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("fisheye pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("fisheye encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fisheye pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
        }
        queue.submit(Some(encoder.finish()));

        let bytes = readback_rgba_texture(&device, &queue, &dst_tex, width, height).await?;
        let out_img = image::RgbaImage::from_raw(width, height, bytes)
            .ok_or_else(|| anyhow::anyhow!("bad output"))?;
        let png = encode_png_rgba(&out_img)?;
        std::fs::write(&output, png)?;
        Ok(())
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum LayoutHint {
        Auto,
        Separate,
        SideBySide,
        OverUnder,
    }

    fn parse_layout_hint(s: &str) -> anyhow::Result<LayoutHint> {
        let v = s.trim().to_ascii_lowercase();
        Ok(match v.as_str() {
            "" | "auto" => LayoutHint::Auto,
            "separate" | "pair" | "lr" | "left-right" | "left_right" => LayoutHint::Separate,
            "sbs" | "side-by-side" | "side_by_side" | "sidebyside" => LayoutHint::SideBySide,
            "ou" | "over-under" | "over_under" | "overunder" | "tb" | "top-bottom"
            | "top_bottom" => LayoutHint::OverUnder,
            other => {
                anyhow::bail!("unsupported --layout '{other}' (expected auto|separate|sbs|ou)")
            }
        })
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ViewMode {
        MonoLeft,
        MonoRight,
        Stereo,
    }

    #[derive(Debug)]
    enum LoadedPreviewInput {
        Mono {
            img: image::RgbaImage,
        },
        Stereo {
            left: image::RgbaImage,
            right: image::RgbaImage,
        },
    }

    #[derive(Debug, Deserialize)]
    struct StereoExportManifestV1 {
        #[serde(default)]
        layout: Option<String>,
        #[serde(default)]
        left: Option<String>,
        #[serde(default)]
        right: Option<String>,
        #[serde(default)]
        combined: Option<String>,
    }

    fn split_sbs(img: &image::RgbaImage) -> anyhow::Result<(image::RgbaImage, image::RgbaImage)> {
        let (w, h) = img.dimensions();
        anyhow::ensure!(w % 2 == 0, "SBS image width must be even (got {w})");
        let half = w / 2;
        let mut left = image::RgbaImage::new(half, h);
        let mut right = image::RgbaImage::new(half, h);
        for y in 0..h {
            for x in 0..half {
                left.put_pixel(x, y, *img.get_pixel(x, y));
                right.put_pixel(x, y, *img.get_pixel(x + half, y));
            }
        }
        Ok((left, right))
    }

    fn split_ou(img: &image::RgbaImage) -> anyhow::Result<(image::RgbaImage, image::RgbaImage)> {
        let (w, h) = img.dimensions();
        anyhow::ensure!(h % 2 == 0, "OU image height must be even (got {h})");
        let half = h / 2;
        let mut top = image::RgbaImage::new(w, half);
        let mut bottom = image::RgbaImage::new(w, half);
        for y in 0..half {
            for x in 0..w {
                top.put_pixel(x, y, *img.get_pixel(x, y));
                bottom.put_pixel(x, y, *img.get_pixel(x, y + half));
            }
        }
        Ok((top, bottom))
    }

    fn infer_lr_pair_paths(
        input: &std::path::Path,
    ) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        let parent = input.parent().unwrap_or_else(|| std::path::Path::new("."));
        let stem = input.file_stem()?.to_string_lossy();
        let ext = input.extension().and_then(|s| s.to_str()).unwrap_or("");

        let mk = |s: String| {
            if ext.is_empty() {
                parent.join(s)
            } else {
                parent.join(format!("{s}.{ext}"))
            }
        };

        if stem.ends_with("_L") {
            let base = stem.trim_end_matches("_L").to_string();
            let left = input.to_path_buf();
            let right = mk(format!("{base}_R"));
            if right.is_file() {
                return Some((left, right));
            }
        }
        if stem.ends_with("_R") {
            let base = stem.trim_end_matches("_R").to_string();
            let right = input.to_path_buf();
            let left = mk(format!("{base}_L"));
            if left.is_file() {
                return Some((left, right));
            }
        }

        let left = mk(format!("{stem}_L"));
        let right = mk(format!("{stem}_R"));
        if left.is_file() && right.is_file() {
            return Some((left, right));
        }
        None
    }

    fn infer_layout_from_name(input: &std::path::Path) -> Option<LayoutHint> {
        let stem = input.file_stem()?.to_string_lossy().to_ascii_lowercase();
        let normalized = stem.replace(['.', '-'], "_");
        if normalized.ends_with("_sbs") || normalized.contains("side_by_side") {
            return Some(LayoutHint::SideBySide);
        }
        if normalized.ends_with("_ou")
            || normalized.ends_with("_tb")
            || normalized.contains("over_under")
            || normalized.contains("top_bottom")
        {
            return Some(LayoutHint::OverUnder);
        }
        None
    }

    fn infer_layout_from_neighbor_manifest(input: &std::path::Path) -> Option<LayoutHint> {
        let manifest = input.parent()?.join("stereo_export.json");
        let bytes = std::fs::read(&manifest).ok()?;
        let m: StereoExportManifestV1 = serde_json::from_slice(&bytes).ok()?;
        let layout = m.layout?.to_ascii_lowercase();
        let base = manifest
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let matches_input = |rel: Option<String>| {
            rel.as_ref()
                .map(|p| base.join(p))
                .map(|p| p == input)
                .unwrap_or(false)
        };
        match layout.as_str() {
            "separate" if matches_input(m.left.clone()) || matches_input(m.right.clone()) => {
                Some(LayoutHint::Separate)
            }
            "sbs" if matches_input(m.combined.clone().or(m.left.clone())) => {
                Some(LayoutHint::SideBySide)
            }
            "ou" if matches_input(m.combined.clone().or(m.left.clone())) => {
                Some(LayoutHint::OverUnder)
            }
            _ => None,
        }
    }

    fn infer_auto_layout(input: &std::path::Path) -> Option<LayoutHint> {
        infer_layout_from_neighbor_manifest(input).or_else(|| infer_layout_from_name(input))
    }

    fn load_preview_input(
        input: &std::path::Path,
        left: Option<&std::path::Path>,
        right: Option<&std::path::Path>,
        hint: LayoutHint,
    ) -> anyhow::Result<(LoadedPreviewInput, String)> {
        if let (Some(l), Some(r)) = (left, right) {
            let li = load_rgba(l)?;
            let ri = load_rgba(r)?;
            anyhow::ensure!(
                li.dimensions() == ri.dimensions(),
                "left/right size mismatch"
            );
            return Ok((
                LoadedPreviewInput::Stereo {
                    left: li,
                    right: ri,
                },
                format!("stereo (separate): {} + {}", l.display(), r.display()),
            ));
        }

        if input.extension().and_then(|s| s.to_str()).unwrap_or("") == "json" {
            let bytes = std::fs::read(input)
                .with_context(|| format!("read manifest {}", input.display()))?;
            let m: StereoExportManifestV1 = serde_json::from_slice(&bytes)
                .with_context(|| format!("parse manifest {}", input.display()))?;
            let base = input.parent().unwrap_or_else(|| std::path::Path::new("."));
            let layout = m
                .layout
                .unwrap_or_else(|| "separate".to_string())
                .to_ascii_lowercase();
            match layout.as_str() {
                "separate" => {
                    let l = m
                        .left
                        .ok_or_else(|| anyhow::anyhow!("manifest missing 'left'"))?;
                    let r = m
                        .right
                        .ok_or_else(|| anyhow::anyhow!("manifest missing 'right'"))?;
                    let lp = base.join(l);
                    let rp = base.join(r);
                    let li = load_rgba(&lp)?;
                    let ri = load_rgba(&rp)?;
                    anyhow::ensure!(
                        li.dimensions() == ri.dimensions(),
                        "left/right size mismatch"
                    );
                    return Ok((
                        LoadedPreviewInput::Stereo {
                            left: li,
                            right: ri,
                        },
                        format!("stereo manifest: {}", input.display()),
                    ));
                }
                "sbs" | "ou" => {
                    let comb = m
                        .combined
                        .or(m.left)
                        .ok_or_else(|| anyhow::anyhow!("manifest missing 'combined'"))?;
                    let cp = base.join(comb);
                    let img = load_rgba(&cp)?;
                    let (li, ri) = if layout == "sbs" {
                        split_sbs(&img)?
                    } else {
                        split_ou(&img)?
                    };
                    return Ok((
                        LoadedPreviewInput::Stereo {
                            left: li,
                            right: ri,
                        },
                        format!("stereo manifest ({layout}): {}", input.display()),
                    ));
                }
                other => anyhow::bail!("unsupported manifest layout '{other}'"),
            }
        }

        let img = load_rgba(input)?;

        match hint {
            LayoutHint::SideBySide => {
                let (li, ri) = split_sbs(&img)?;
                Ok((
                    LoadedPreviewInput::Stereo {
                        left: li,
                        right: ri,
                    },
                    format!("stereo (sbs): {}", input.display()),
                ))
            }
            LayoutHint::OverUnder => {
                let (li, ri) = split_ou(&img)?;
                Ok((
                    LoadedPreviewInput::Stereo {
                        left: li,
                        right: ri,
                    },
                    format!("stereo (ou): {}", input.display()),
                ))
            }
            LayoutHint::Separate => {
                if let Some((lp, rp)) = infer_lr_pair_paths(input) {
                    let li = load_rgba(&lp)?;
                    let ri = load_rgba(&rp)?;
                    anyhow::ensure!(
                        li.dimensions() == ri.dimensions(),
                        "left/right size mismatch"
                    );
                    Ok((
                        LoadedPreviewInput::Stereo {
                            left: li,
                            right: ri,
                        },
                        format!("stereo (separate): {} + {}", lp.display(), rp.display()),
                    ))
                } else {
                    Ok((
                        LoadedPreviewInput::Mono { img },
                        format!("mono: {}", input.display()),
                    ))
                }
            }
            LayoutHint::Auto => {
                if let Some((lp, rp)) = infer_lr_pair_paths(input) {
                    let li = load_rgba(&lp)?;
                    let ri = load_rgba(&rp)?;
                    if li.dimensions() == ri.dimensions() {
                        return Ok((
                            LoadedPreviewInput::Stereo {
                                left: li,
                                right: ri,
                            },
                            format!("stereo (auto separate): {}", input.display()),
                        ));
                    }
                }
                if let Some(layout) = infer_auto_layout(input) {
                    match layout {
                        LayoutHint::SideBySide => {
                            let (li, ri) = split_sbs(&img)?;
                            return Ok((
                                LoadedPreviewInput::Stereo {
                                    left: li,
                                    right: ri,
                                },
                                format!("stereo (auto sbs): {}", input.display()),
                            ));
                        }
                        LayoutHint::OverUnder => {
                            let (li, ri) = split_ou(&img)?;
                            return Ok((
                                LoadedPreviewInput::Stereo {
                                    left: li,
                                    right: ri,
                                },
                                format!("stereo (auto ou): {}", input.display()),
                            ));
                        }
                        LayoutHint::Separate | LayoutHint::Auto => {}
                    }
                }
                Ok((
                    LoadedPreviewInput::Mono { img },
                    format!("mono: {}", input.display()),
                ))
            }
        }
    }

    async fn run_preview(
        input: std::path::PathBuf,
        left: Option<std::path::PathBuf>,
        right: Option<std::path::PathBuf>,
        layout: String,
    ) -> anyhow::Result<()> {
        let hint = parse_layout_hint(&layout)?;
        let (loaded, desc) = load_preview_input(&input, left.as_deref(), right.as_deref(), hint)?;

        let (img_w, img_h) = match &loaded {
            LoadedPreviewInput::Mono { img } => img.dimensions(),
            LoadedPreviewInput::Stereo { left, .. } => left.dimensions(),
        };

        let event_loop = EventLoop::new()?;
        let window = {
            #[allow(deprecated)]
            {
                event_loop.create_window(
                    WindowAttributes::default()
                        .with_title("Panobella Preview (WGPU)")
                        .with_inner_size(PhysicalSize::new(960, 540)),
                )?
            }
        };
        let window = std::sync::Arc::new(window);

        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone())?;
        let (adapter, device, queue) = create_device_and_queue(&instance, Some(&surface)).await?;

        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.has_srgb_suffix())
            .unwrap_or(caps.formats[0]);

        let mut config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: caps
                .present_modes
                .iter()
                .copied()
                .find(|m| *m == wgpu::PresentMode::Fifo)
                .unwrap_or(caps.present_modes[0]),
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![surface_format],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::default(),
        };
        surface.configure(&device, &config);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        // Simple camera controls (yaw/pitch) update the rotation matrix.
        let mut yaw: f32 = 0.0;
        let mut pitch: f32 = 0.0;
        let mut camera = panobella_wgpu_plugin::CameraUniforms {
            focal_length: 1.0,
            fov: 1.0,
            ..Default::default()
        };
        enum Plugins {
            Mono(panobella_wgpu_plugin::GpuPreviewPlugin),
            Stereo {
                left: panobella_wgpu_plugin::GpuPreviewPlugin,
                right: panobella_wgpu_plugin::GpuPreviewPlugin,
            },
        }

        // Build plugin(s) and keep textures alive for the event loop.
        let (plugins, _keepalive_textures): (Plugins, Vec<wgpu::Texture>) = match loaded {
            LoadedPreviewInput::Mono { img } => {
                let tex = upload_rgba_texture(
                    &device,
                    &queue,
                    "source texture",
                    &img,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                )?;
                let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
                let plugin = panobella_wgpu_plugin::GpuPreviewPlugin::new(
                    &device,
                    surface_format,
                    &view,
                    &sampler,
                );
                queue.write_buffer(&plugin.camera_uniform, 0, bytemuck::bytes_of(&camera));
                println!("{desc} ({}x{})", img_w, img_h);
                (Plugins::Mono(plugin), vec![tex])
            }
            LoadedPreviewInput::Stereo { left, right } => {
                anyhow::ensure!(
                    left.dimensions() == right.dimensions(),
                    "left/right size mismatch"
                );
                let tex_l = upload_rgba_texture(
                    &device,
                    &queue,
                    "left texture",
                    &left,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                )?;
                let tex_r = upload_rgba_texture(
                    &device,
                    &queue,
                    "right texture",
                    &right,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                )?;
                let view_l = tex_l.create_view(&wgpu::TextureViewDescriptor::default());
                let view_r = tex_r.create_view(&wgpu::TextureViewDescriptor::default());
                let plugin_l = panobella_wgpu_plugin::GpuPreviewPlugin::new(
                    &device,
                    surface_format,
                    &view_l,
                    &sampler,
                );
                let plugin_r = panobella_wgpu_plugin::GpuPreviewPlugin::new(
                    &device,
                    surface_format,
                    &view_r,
                    &sampler,
                );
                queue.write_buffer(&plugin_l.camera_uniform, 0, bytemuck::bytes_of(&camera));
                queue.write_buffer(&plugin_r.camera_uniform, 0, bytemuck::bytes_of(&camera));
                println!("{desc} (per-eye {}x{})", img_w, img_h);
                println!("controls: arrows=look  r=reset  1/2=eye  s=stereo  f=fullscreen");
                (
                    Plugins::Stereo {
                        left: plugin_l,
                        right: plugin_r,
                    },
                    vec![tex_l, tex_r],
                )
            }
        };

        let has_stereo = matches!(plugins, Plugins::Stereo { .. });
        let mut view_mode = ViewMode::MonoLeft;
        if !has_stereo {
            println!("controls: arrows=look  r=reset  f=fullscreen");
        }

        #[allow(deprecated)]
        event_loop.run(move |event, elwt| {
            elwt.set_control_flow(ControlFlow::Wait);

            match event {
                Event::WindowEvent { event, .. } => match event {
                    WindowEvent::CloseRequested => elwt.exit(),
                    WindowEvent::Resized(new_size) => {
                        config.width = new_size.width.max(1);
                        config.height = new_size.height.max(1);
                        surface.configure(&device, &config);
                    }
                    WindowEvent::KeyboardInput { event, .. } => {
                        if event.state == ElementState::Pressed {
                            let mut changed = false;
                            match &event.logical_key {
                                Key::Named(NamedKey::ArrowLeft) => {
                                    yaw -= 0.05;
                                    changed = true;
                                }
                                Key::Named(NamedKey::ArrowRight) => {
                                    yaw += 0.05;
                                    changed = true;
                                }
                                Key::Named(NamedKey::ArrowUp) => {
                                    pitch = (pitch + 0.05).clamp(-1.55, 1.55);
                                    changed = true;
                                }
                                Key::Named(NamedKey::ArrowDown) => {
                                    pitch = (pitch - 0.05).clamp(-1.55, 1.55);
                                    changed = true;
                                }
                                Key::Character(ch) => {
                                    let s = ch.to_string();
                                    match s.as_str() {
                                        "r" | "R" => {
                                            yaw = 0.0;
                                            pitch = 0.0;
                                            view_mode = ViewMode::MonoLeft;
                                            changed = true;
                                        }
                                        "1" => {
                                            view_mode = ViewMode::MonoLeft;
                                            changed = true;
                                        }
                                        "2" if has_stereo => {
                                            view_mode = ViewMode::MonoRight;
                                            changed = true;
                                        }
                                        "s" | "S" if has_stereo => {
                                            view_mode = if matches!(view_mode, ViewMode::Stereo) {
                                                ViewMode::MonoLeft
                                            } else {
                                                ViewMode::Stereo
                                            };
                                            changed = true;
                                        }
                                        "f" | "F" => {
                                            if window.fullscreen().is_some() {
                                                window.set_fullscreen(None);
                                            } else {
                                                window.set_fullscreen(Some(
                                                    Fullscreen::Borderless(None),
                                                ));
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                _ => {}
                            }

                            if changed {
                                update_camera(&mut camera, yaw, pitch);
                                match &plugins {
                                    Plugins::Mono(p) => {
                                        queue.write_buffer(
                                            &p.camera_uniform,
                                            0,
                                            bytemuck::bytes_of(&camera),
                                        );
                                    }
                                    Plugins::Stereo { left, right } => {
                                        queue.write_buffer(
                                            &left.camera_uniform,
                                            0,
                                            bytemuck::bytes_of(&camera),
                                        );
                                        queue.write_buffer(
                                            &right.camera_uniform,
                                            0,
                                            bytemuck::bytes_of(&camera),
                                        );
                                    }
                                }
                                window.request_redraw();
                            }
                        }
                    }
                    WindowEvent::RedrawRequested => match surface.get_current_texture() {
                        wgpu::CurrentSurfaceTexture::Success(frame)
                        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                            let frame_view = frame
                                .texture
                                .create_view(&wgpu::TextureViewDescriptor::default());
                            let mut encoder =
                                device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                    label: Some("encoder"),
                                });

                            {
                                let mut pass =
                                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                        label: Some("render pass"),
                                        color_attachments: &[Some(
                                            wgpu::RenderPassColorAttachment {
                                                view: &frame_view,
                                                resolve_target: None,
                                                depth_slice: None,
                                                ops: wgpu::Operations {
                                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                                    store: wgpu::StoreOp::Store,
                                                },
                                            },
                                        )],
                                        depth_stencil_attachment: None,
                                        timestamp_writes: None,
                                        occlusion_query_set: None,
                                        multiview_mask: None,
                                    });

                                match (&plugins, view_mode) {
                                    (Plugins::Mono(p), _) => {
                                        p.render(&mut pass);
                                    }
                                    (Plugins::Stereo { left, right: _ }, ViewMode::MonoLeft) => {
                                        left.render(&mut pass);
                                    }
                                    (Plugins::Stereo { left: _, right }, ViewMode::MonoRight) => {
                                        right.render(&mut pass);
                                    }
                                    (Plugins::Stereo { left, right }, ViewMode::Stereo) => {
                                        let w = config.width.max(1);
                                        let h = config.height.max(1);
                                        let half = w / 2;
                                        let w_r = w - half;
                                        pass.set_viewport(
                                            0.0,
                                            0.0,
                                            half as f32,
                                            h as f32,
                                            0.0,
                                            1.0,
                                        );
                                        pass.set_scissor_rect(0, 0, half.max(1), h);
                                        left.render(&mut pass);
                                        pass.set_viewport(
                                            half as f32,
                                            0.0,
                                            w_r as f32,
                                            h as f32,
                                            0.0,
                                            1.0,
                                        );
                                        pass.set_scissor_rect(half, 0, w_r.max(1), h);
                                        right.render(&mut pass);
                                    }
                                }
                            }

                            queue.submit(Some(encoder.finish()));
                            queue.present(frame);
                        }
                        wgpu::CurrentSurfaceTexture::Outdated
                        | wgpu::CurrentSurfaceTexture::Lost => {
                            surface.configure(&device, &config);
                        }
                        // Skip this frame and try again.
                        wgpu::CurrentSurfaceTexture::Timeout
                        | wgpu::CurrentSurfaceTexture::Occluded
                        | wgpu::CurrentSurfaceTexture::Validation => {}
                    },
                    _ => {}
                },
                Event::AboutToWait => window.request_redraw(),
                _ => {}
            }
        })?;
        Ok(())
    }

    pub(crate) fn update_camera(
        camera: &mut panobella_wgpu_plugin::CameraUniforms,
        yaw: f32,
        pitch: f32,
    ) {
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();

        // R = Ry(yaw) * Rx(pitch)
        let r00 = cy;
        let r01 = sy * sp;
        let r02 = sy * cp;

        let r10 = 0.0;
        let r11 = cp;
        let r12 = -sp;

        let r20 = -sy;
        let r21 = cy * sp;
        let r22 = cy * cp;

        // WGSL matrices are column-major in memory; `mat3x3<f32>` occupies 3 `vec4<f32>` columns
        // under uniform layout rules. Our Rust representation (`[[f32; 4]; 3]`) is therefore
        // interpreted as 3 columns (not rows).
        camera.rotation = [
            [r00, r10, r20, 0.0],
            [r01, r11, r21, 0.0],
            [r02, r12, r22, 0.0],
        ];
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn solid(w: u32, h: u32, rgba: [u8; 4]) -> image::RgbaImage {
            image::RgbaImage::from_pixel(w, h, image::Rgba(rgba))
        }

        #[test]
        fn update_camera_is_identity_at_zero_angles() {
            let mut cam = panobella_wgpu_plugin::CameraUniforms::default();
            update_camera(&mut cam, 0.0, 0.0);
            assert_eq!(
                cam.rotation,
                [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ]
            );
        }

        #[test]
        fn split_sbs_splits_halves() {
            let mut img = image::RgbaImage::new(4, 1);
            img.put_pixel(0, 0, image::Rgba([1, 0, 0, 255]));
            img.put_pixel(1, 0, image::Rgba([2, 0, 0, 255]));
            img.put_pixel(2, 0, image::Rgba([3, 0, 0, 255]));
            img.put_pixel(3, 0, image::Rgba([4, 0, 0, 255]));
            let (l, r) = split_sbs(&img).unwrap();
            assert_eq!(l.dimensions(), (2, 1));
            assert_eq!(r.dimensions(), (2, 1));
            assert_eq!(*l.get_pixel(0, 0), image::Rgba([1, 0, 0, 255]));
            assert_eq!(*l.get_pixel(1, 0), image::Rgba([2, 0, 0, 255]));
            assert_eq!(*r.get_pixel(0, 0), image::Rgba([3, 0, 0, 255]));
            assert_eq!(*r.get_pixel(1, 0), image::Rgba([4, 0, 0, 255]));
        }

        #[test]
        fn split_ou_splits_halves() {
            let mut img = image::RgbaImage::new(1, 4);
            img.put_pixel(0, 0, image::Rgba([1, 0, 0, 255]));
            img.put_pixel(0, 1, image::Rgba([2, 0, 0, 255]));
            img.put_pixel(0, 2, image::Rgba([3, 0, 0, 255]));
            img.put_pixel(0, 3, image::Rgba([4, 0, 0, 255]));
            let (t, b) = split_ou(&img).unwrap();
            assert_eq!(t.dimensions(), (1, 2));
            assert_eq!(b.dimensions(), (1, 2));
            assert_eq!(*t.get_pixel(0, 0), image::Rgba([1, 0, 0, 255]));
            assert_eq!(*t.get_pixel(0, 1), image::Rgba([2, 0, 0, 255]));
            assert_eq!(*b.get_pixel(0, 0), image::Rgba([3, 0, 0, 255]));
            assert_eq!(*b.get_pixel(0, 1), image::Rgba([4, 0, 0, 255]));
        }

        #[test]
        fn infer_lr_pair_paths_finds_companion_files() {
            let tmp = tempfile::tempdir().unwrap();
            let l = tmp.path().join("pano_L.png");
            let r = tmp.path().join("pano_R.png");
            solid(2, 1, [1, 2, 3, 255]).save(&l).unwrap();
            solid(2, 1, [4, 5, 6, 255]).save(&r).unwrap();
            let (lp, rp) = infer_lr_pair_paths(&l).unwrap();
            assert_eq!(lp, l);
            assert_eq!(rp, r);
        }

        #[test]
        fn load_preview_input_can_open_stereo_export_manifest_relative_paths() {
            let tmp = tempfile::tempdir().unwrap();
            let out_dir = tmp.path();
            let l = out_dir.join("pano_L.png");
            let r = out_dir.join("pano_R.png");
            solid(2, 1, [1, 2, 3, 255]).save(&l).unwrap();
            solid(2, 1, [4, 5, 6, 255]).save(&r).unwrap();
            let manifest = out_dir.join("stereo_export.json");
            let doc = serde_json::json!({
                "version": 1,
                "layout": "separate",
                "left": "pano_L.png",
                "right": "pano_R.png"
            });
            std::fs::write(&manifest, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

            let (loaded, _desc) =
                load_preview_input(&manifest, None, None, LayoutHint::Auto).unwrap();
            match loaded {
                LoadedPreviewInput::Stereo { left, right } => {
                    assert_eq!(left.dimensions(), (2, 1));
                    assert_eq!(right.dimensions(), (2, 1));
                }
                _ => panic!("expected stereo"),
            }
        }

        #[test]
        fn load_preview_input_auto_detects_combined_layout_from_neighbor_manifest() {
            let tmp = tempfile::tempdir().unwrap();
            let out_dir = tmp.path();
            let combined = out_dir.join("pano.png");
            let mut img = image::RgbaImage::new(4, 1);
            img.put_pixel(0, 0, image::Rgba([1, 0, 0, 255]));
            img.put_pixel(1, 0, image::Rgba([2, 0, 0, 255]));
            img.put_pixel(2, 0, image::Rgba([3, 0, 0, 255]));
            img.put_pixel(3, 0, image::Rgba([4, 0, 0, 255]));
            img.save(&combined).unwrap();
            let manifest = out_dir.join("stereo_export.json");
            let doc = serde_json::json!({
                "version": 1,
                "layout": "sbs",
                "combined": "pano.png"
            });
            std::fs::write(&manifest, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

            let (loaded, _desc) =
                load_preview_input(&combined, None, None, LayoutHint::Auto).unwrap();
            match loaded {
                LoadedPreviewInput::Stereo { left, right } => {
                    assert_eq!(left.dimensions(), (2, 1));
                    assert_eq!(right.dimensions(), (2, 1));
                }
                _ => panic!("expected stereo"),
            }
        }

        #[test]
        fn load_preview_input_auto_detects_combined_layout_from_filename_hint() {
            let tmp = tempfile::tempdir().unwrap();
            let input = tmp.path().join("pano_sbs.png");
            let mut img = image::RgbaImage::new(4, 1);
            img.put_pixel(0, 0, image::Rgba([1, 0, 0, 255]));
            img.put_pixel(1, 0, image::Rgba([2, 0, 0, 255]));
            img.put_pixel(2, 0, image::Rgba([3, 0, 0, 255]));
            img.put_pixel(3, 0, image::Rgba([4, 0, 0, 255]));
            img.save(&input).unwrap();

            let (loaded, _desc) = load_preview_input(&input, None, None, LayoutHint::Auto).unwrap();
            match loaded {
                LoadedPreviewInput::Stereo { left, right } => {
                    assert_eq!(left.dimensions(), (2, 1));
                    assert_eq!(right.dimensions(), (2, 1));
                }
                _ => panic!("expected stereo"),
            }
        }
    }
}
