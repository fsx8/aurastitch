//! Recording and reading back the passes of one tile.

use super::*;

impl GpuFusionMultiResBlender {
    /// Blend one work tile on the GPU with device-side weight preparation:
    /// the raw weights are uploaded once and the device computes the
    /// feather-radius softening (reused blend-module kernels); the fusion
    /// score tiles (if any) are CPU-precomputed
    /// ([`aurastitch_core::blend::score`] is the single score
    /// implementation) and uploaded alongside — exactly the CPU ordering:
    /// scores from RAW weights, blending on SOFTENED weights. Returns the
    /// fused tile as interleaved RGB f32 (tile_w*tile_h*3), in code space,
    /// matching the CPU blender's output domain.
    ///
    /// Run-to-run byte-deterministic (pure per-pixel kernels, single-
    /// invocation cross-image reductions in fixed order, fixed dispatch
    /// sizes; pinned by a golden test).
    pub fn blend_tile_prepared(&mut self, inputs: &PreparedTileInputs) -> anyhow::Result<Vec<f32>> {
        let w = inputs.tile_w;
        let h = inputs.tile_h;
        let n = inputs.image_tiles_rgb.len().min(inputs.weight_tiles.len());
        anyhow::ensure!(n >= 1, "gpu fusion needs at least one image");
        anyhow::ensure!(
            w >= 1 && h >= 1,
            "gpu fusion tile dimensions must be non-zero"
        );
        let feather_radius = inputs.feather_radius;
        // Mirror the CPU: score tiles shorter than n are ignored entirely.
        let score_tiles = inputs.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);
        // Validity planes (coverage convention): consumed by the soften clip
        // only when a radius is active (the CPU identity path at radius 0
        // never clips). The CPU clips PER IMAGE (`softened_weights` uses
        // `validity_tiles.and_then(|v| v.get(i))`; a missing image is fully
        // valid), so pad a shorter-than-n set with all-valid planes instead
        // of dropping it wholesale (the old dropped-set behavior skipped the
        // clip for every image).
        let validity_tiles: Option<Vec<Option<&[u8]>>> = inputs
            .validity_tiles
            .filter(|_| feather_radius > 0)
            .map(|v| (0..n).map(|i| v.get(i).map(|t| t.as_slice())).collect());
        let px0 = (w as usize) * (h as usize);

        let dims = fusion_level_dims(w, h);
        let px: [u64; 3] = dims
            .iter()
            .map(|&(lw, lh)| u64::from(lw) * u64::from(lh))
            .collect::<Vec<_>>()
            .try_into()
            .expect("3 levels");
        let stride_rgb: [u64; 3] = px.map(stride_rgb_bytes);
        let stride_scalar: [u64; 3] = px.map(stride_scalar_bytes);

        self.check_tile_fits(w, h, n, &px, &stride_rgb, &stride_scalar)?;
        let bufs = self
            .bufs
            .as_ref()
            .expect("gpu fusion: ensure_capacity first");

        // ---- uploads: code-space rgb tiles + RAW weights + (CPU-
        // precomputed) scores. write_buffer is ordered before this submit's
        // commands. ----
        for i in 0..n {
            let src = &inputs.image_tiles_rgb[i];
            anyhow::ensure!(
                src.len() >= px0 * 3,
                "gpu fusion image tile {i} too short: {} < {}",
                src.len(),
                px0 * 3
            );
            let bytes: &[u8] = bytemuck::cast_slice(&src[..px0 * 3]);
            self.queue
                .write_buffer(&bufs.g0, (i as u64) * stride_rgb[0], bytes);
            let wt = &inputs.weight_tiles[i];
            anyhow::ensure!(
                wt.len() >= px0,
                "gpu fusion weight tile {i} too short: {} < {px0}",
                wt.len()
            );
            let wbytes: &[u8] = bytemuck::cast_slice(&wt[..px0]);
            self.queue
                .write_buffer(&bufs.w_raw, (i as u64) * stride_scalar[0], wbytes);
            if let Some(s) = score_tiles {
                let st = &s[i];
                if let Some(full) = st.get(..px0) {
                    let sbytes: &[u8] = bytemuck::cast_slice(full);
                    self.queue
                        .write_buffer(&bufs.scores, (i as u64) * stride_scalar[0], sbytes);
                } else {
                    // Short per-image score tile: the CPU `effective_weight`
                    // zero-fills missing score pixels
                    // (`tile.get(pixel).copied().unwrap_or(0.0)`), so pad the
                    // upload with zeros — every device read then sees exactly
                    // `st[p]` for p < st.len() and 0.0 beyond (the old ensure
                    // errored the whole tile instead).
                    let mut padded = vec![0.0f32; px0];
                    padded[..st.len()].copy_from_slice(st);
                    let sbytes: &[u8] = bytemuck::cast_slice(&padded);
                    self.queue
                        .write_buffer(&bufs.scores, (i as u64) * stride_scalar[0], sbytes);
                }
            }
            if let Some(v) = validity_tiles.as_deref() {
                match v[i] {
                    Some(vt) => {
                        anyhow::ensure!(
                            vt.len() >= px0,
                            "gpu fusion validity tile {i} too short: {} < {px0}",
                            vt.len()
                        );
                        // u8 0/1 mask uploaded as the kernel's f32 0/1 plane.
                        let vf: Vec<f32> = vt[..px0].iter().map(|&b| f32::from(b.min(1))).collect();
                        let vbytes: &[u8] = bytemuck::cast_slice(&vf);
                        self.queue.write_buffer(
                            &bufs.validity,
                            (i as u64) * stride_scalar[0],
                            vbytes,
                        );
                    }
                    None => {
                        // Image missing from a shorter-than-n set: fully
                        // valid on the CPU — upload an all-ones plane (the
                        // clip kernel keeps any nonzero validity verbatim).
                        let ones = vec![1.0f32; px0];
                        let vbytes: &[u8] = bytemuck::cast_slice(&ones);
                        self.queue.write_buffer(
                            &bufs.validity,
                            (i as u64) * stride_scalar[0],
                            vbytes,
                        );
                    }
                }
            }
        }

        // ---- uniform arena ----
        let mut arena_bytes = vec![0u8; (self.arena_slots * UNIFORM_SLOT) as usize];
        let set = |dst: &mut Vec<u8>, slot: u64, p: FusionParams| {
            let off = (slot * UNIFORM_SLOT) as usize;
            dst[off..off + std::mem::size_of::<FusionParams>()]
                .copy_from_slice(bytemuck::bytes_of(&p));
        };
        let has_scores = u32::from(score_tiles.is_some());
        // Soften slots (the kernels dispatch only when feather_radius > 0).
        let prep_dims = FusionParams {
            dst_w: w,
            dst_h: h,
            n_images: n as u32,
            stride_scalar: (stride_scalar[0] / 4) as u32,
            radius: u32::from(feather_radius),
            ..Default::default()
        };
        set(&mut arena_bytes, SLOT_SOFTEN_X, prep_dims);
        set(&mut arena_bytes, SLOT_SOFTEN_Y, prep_dims);
        set(
            &mut arena_bytes,
            slot_validity(n),
            FusionParams {
                dst_w: w,
                dst_h: h,
                n_images: n as u32,
                stride_scalar: (stride_scalar[0] / 4) as u32,
                ..Default::default()
            },
        );
        // fusion_alpha
        set(
            &mut arena_bytes,
            SLOT_ALPHA,
            FusionParams {
                dst_w: w,
                dst_h: h,
                n_images: n as u32,
                has_scores,
                stride_scalar: (stride_scalar[0] / 4) as u32,
                ..Default::default()
            },
        );
        // Per-image chains.
        for i in 0..n {
            let base = image_slot_base(i);
            let (w1, h1) = dims[1];
            let (w2, h2) = dims[2];
            // Pinned reduce chains: identical dims for the rgb, alpha and
            // mask chains (level 0->1 then 1->2).
            for (k, (sw, sh, dw, dh)) in [
                (w, h, w, h),
                (w, h, w1, h1),
                (w1, h1, w1, h1),
                (w1, h1, w2, h2),
            ]
            .into_iter()
            .enumerate()
            {
                let p = FusionParams {
                    src_w: sw,
                    src_h: sh,
                    dst_w: dw,
                    dst_h: dh,
                    ..Default::default()
                };
                set(&mut arena_bytes, base + k as u64, p); // rgb
                set(&mut arena_bytes, base + 4 + k as u64, p); // alpha
                set(&mut arena_bytes, base + 8 + k as u64, p); // mask
            }
            // Laplacian expands: L0 = g0 - expand(g1) (tmp (w1 x h));
            // L1 = g1 - expand(g2) (tmp (w2 x h1)).
            set(
                &mut arena_bytes,
                base + 12,
                FusionParams {
                    src_w: w1,
                    src_h: h1,
                    dst_w: w1,
                    dst_h: h,
                    ..Default::default()
                },
            );
            set(
                &mut arena_bytes,
                base + 13,
                FusionParams {
                    src_w: w1,
                    src_h: h,
                    dst_w: w,
                    dst_h: h,
                    ..Default::default()
                },
            );
            set(
                &mut arena_bytes,
                base + 14,
                FusionParams {
                    src_w: w2,
                    src_h: h2,
                    dst_w: w2,
                    dst_h: h1,
                    ..Default::default()
                },
            );
            set(
                &mut arena_bytes,
                base + 15,
                FusionParams {
                    src_w: w2,
                    src_h: h1,
                    dst_w: w1,
                    dst_h: h1,
                    ..Default::default()
                },
            );
        }
        // up_m2: m2 (w2,h2) -> tmp (w2 x h1) -> up_m2 (w1,h1).
        let (w1, h1) = dims[1];
        let (w2, h2) = dims[2];
        set(
            &mut arena_bytes,
            slot_up_m2_base(n),
            FusionParams {
                src_w: w2,
                src_h: h2,
                dst_w: w2,
                dst_h: h1,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_up_m2_base(n) + 1,
            FusionParams {
                src_w: w2,
                src_h: h1,
                dst_w: w1,
                dst_h: h1,
                ..Default::default()
            },
        );
        // up_b1: b1 (w1,h1) -> tmp (w1 x h) -> up_b1 (w,h).
        set(
            &mut arena_bytes,
            slot_up_b1_base(n),
            FusionParams {
                src_w: w1,
                src_h: h1,
                dst_w: w1,
                dst_h: h,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_up_b1_base(n) + 1,
            FusionParams {
                src_w: w1,
                src_h: h,
                dst_w: w,
                dst_h: h,
                ..Default::default()
            },
        );
        // Cross-image kernels.
        set(
            &mut arena_bytes,
            slot_coarse(n),
            FusionParams {
                dst_w: w2,
                dst_h: h2,
                n_images: n as u32,
                stride_rgb: (stride_rgb[2] / 4) as u32,
                stride_scalar: (stride_scalar[2] / 4) as u32,
                gamma: GAMMA2,
                s: S2,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_band1(n),
            FusionParams {
                dst_w: w1,
                dst_h: h1,
                n_images: n as u32,
                stride_rgb: (stride_rgb[1] / 4) as u32,
                stride_scalar: (stride_scalar[1] / 4) as u32,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_finish(n),
            FusionParams {
                dst_w: w,
                dst_h: h,
                n_images: n as u32,
                stride_rgb: (stride_rgb[0] / 4) as u32,
                stride_scalar: (stride_scalar[0] / 4) as u32,
                ..Default::default()
            },
        );
        let arena = self.arena.as_ref().expect("capacity");
        self.queue.write_buffer(arena, 0, &arena_bytes);

        // ---- encode ----
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fusion_encoder"),
            });

        // Buffers written CONDITIONALLY by a kernel must be cleared so
        // reused capacity cannot leak the previous tile's values: alpha0/mask0
        // (written only where w_eff > 0 / alpha > 0), m2 (left 0 where the
        // membership mass K <= 0) and coverage (written only where total > 0).
        // Everything else is fully overwritten each tile.
        enc.clear_buffer(&bufs.alpha0, 0, Some(n as u64 * stride_scalar[0]));
        enc.clear_buffer(&bufs.mask0, 0, Some(n as u64 * stride_scalar[0]));
        enc.clear_buffer(&bufs.m2, 0, Some(px[2] * 12));
        enc.clear_buffer(&bufs.coverage, 0, Some(px[0] * 4));

        // Feather softening: raw weights -> x-pass scratch -> softened
        // weights. Radius 0 is the CPU's `softened_weights` identity: the
        // raw upload reaches the alpha kernel through an exact device-side
        // copy. The uploaded score tiles are consumed untouched (scores from
        // RAW weights, blending on SOFTENED weights — the CPU order).
        if feather_radius > 0 {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_pass_soften"),
                timestamp_writes: None,
            });
            let src = wgpu::BufferBinding {
                buffer: &bufs.w_raw,
                offset: 0,
                size: None,
            };
            let tmp = wgpu::BufferBinding {
                buffer: &bufs.w_tmp,
                offset: 0,
                size: None,
            };
            let dst = wgpu::BufferBinding {
                buffer: &bufs.w_soft,
                offset: 0,
                size: None,
            };
            self.dispatch_kernel(
                &mut pass,
                Kernel::SoftenX,
                SLOT_SOFTEN_X,
                &[src, tmp.clone()],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                n as u32,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::SoftenY,
                SLOT_SOFTEN_Y,
                &[tmp, dst.clone()],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                n as u32,
            );
            if validity_tiles.is_some() {
                let vbind = wgpu::BufferBinding {
                    buffer: &bufs.validity,
                    offset: 0,
                    size: None,
                };
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ApplyValidity,
                    slot_validity(n),
                    &[vbind, dst],
                    w.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    n as u32,
                );
            }
        } else {
            for i in 0..n {
                enc.copy_buffer_to_buffer(
                    &bufs.w_raw,
                    (i as u64) * stride_scalar[0],
                    &bufs.w_soft,
                    (i as u64) * stride_scalar[0],
                    px0 as u64 * 4,
                );
            }
        }

        // Pass A: alpha/membership/coverage, per-image pinned reduce chains
        // (rgb/alpha/mask) and laplacian construction.
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_pass_pyramid"),
                timestamp_writes: None,
            });
            // fusion_alpha: whole multi-image buffers from offset 0.
            self.dispatch_kernel(
                &mut pass,
                Kernel::Alpha,
                SLOT_ALPHA,
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.w_soft,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.scores,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.mask0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.coverage,
                        offset: 0,
                        size: None,
                    },
                ],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );

            let (w1, h1) = dims[1];
            for i in 0..n {
                let io_rgb: Vec<u64> = (0..3).map(|l| (i as u64) * stride_rgb[l]).collect();
                // RGB chain: g0 -> red_tmp -> g1 -> red_tmp -> g2.
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceVRgb,
                    image_slot_base(i),
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g0,
                            offset: io_rgb[0],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceHRgb,
                    image_slot_base(i) + 1,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceVRgb,
                    image_slot_base(i) + 2,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceHRgb,
                    image_slot_base(i) + 3,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.g2,
                            offset: io_rgb[2],
                            size: None,
                        },
                    ],
                    w2.div_ceil(WORKGROUP),
                    h2.div_ceil(WORKGROUP),
                    1,
                );
                // Alpha chain: alpha0 -> tmp -> alpha1 -> tmp -> alpha2.
                // Slot layout within the group is [v0, h01, v1, h12], so the
                // k-th reduce's v slot is base+4+2k and its h slot is
                // base+4+2k+1.
                for (k, (src_buf, dst_buf, (sw, sh), (dw, dh))) in [
                    (&bufs.alpha0, &bufs.alpha1, (w, h), (w1, h1)),
                    (&bufs.alpha1, &bufs.alpha2, (w1, h1), (w2, h2)),
                ]
                .into_iter()
                .enumerate()
                {
                    let slot_v = image_slot_base(i) + 4 + 2 * k as u64;
                    let slot_h = image_slot_base(i) + 4 + 2 * k as u64 + 1;
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceVScalar,
                        slot_v,
                        &[
                            wgpu::BufferBinding {
                                buffer: src_buf,
                                offset: (i as u64) * stride_scalar[k],
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                        ],
                        sw.div_ceil(WORKGROUP),
                        sh.div_ceil(WORKGROUP),
                        1,
                    );
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceHScalar,
                        slot_h,
                        &[
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: dst_buf,
                                offset: (i as u64) * stride_scalar[k + 1],
                                size: None,
                            },
                        ],
                        dw.div_ceil(WORKGROUP),
                        dh.div_ceil(WORKGROUP),
                        1,
                    );
                }
                // Mask chain: identical shape, from mask0/mask1/mask2
                // (same [v0, h01, v1, h12] slot layout).
                for (k, (src_buf, dst_buf, (sw, sh), (dw, dh))) in [
                    (&bufs.mask0, &bufs.mask1, (w, h), (w1, h1)),
                    (&bufs.mask1, &bufs.mask2, (w1, h1), (w2, h2)),
                ]
                .into_iter()
                .enumerate()
                {
                    let slot_v = image_slot_base(i) + 8 + 2 * k as u64;
                    let slot_h = image_slot_base(i) + 8 + 2 * k as u64 + 1;
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceVScalar,
                        slot_v,
                        &[
                            wgpu::BufferBinding {
                                buffer: src_buf,
                                offset: (i as u64) * stride_scalar[k],
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                        ],
                        sw.div_ceil(WORKGROUP),
                        sh.div_ceil(WORKGROUP),
                        1,
                    );
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceHScalar,
                        slot_h,
                        &[
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: dst_buf,
                                offset: (i as u64) * stride_scalar[k + 1],
                                size: None,
                            },
                        ],
                        dw.div_ceil(WORKGROUP),
                        dh.div_ceil(WORKGROUP),
                        1,
                    );
                }
                // Laplacian bands: L0 = g0 - expand(g1); L1 = g1 - expand(g2).
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandVRgb,
                    image_slot_base(i) + 12,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandSubRgb,
                    image_slot_base(i) + 13,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g0,
                            offset: io_rgb[0],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.l0,
                            offset: io_rgb[0],
                            size: None,
                        },
                    ],
                    w.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandVRgb,
                    image_slot_base(i) + 14,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g2,
                            offset: io_rgb[2],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w2.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandSubRgb,
                    image_slot_base(i) + 15,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.l1,
                            offset: io_rgb[1],
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
            }
        }

        // Pass B: coarse band, upchain, band1, collapse.
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_pass_collapse"),
                timestamp_writes: None,
            });
            let (w1, h1) = dims[1];
            let (w2, h2) = dims[2];
            self.dispatch_kernel(
                &mut pass,
                Kernel::Coarse,
                slot_coarse(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.mask2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.g2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.m2,
                        offset: 0,
                        size: None,
                    },
                ],
                w2.div_ceil(WORKGROUP),
                h2.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandVRgb,
                slot_up_m2_base(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.m2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                ],
                w2.div_ceil(WORKGROUP),
                h1.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandHRgb,
                slot_up_m2_base(n) + 1,
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_m2,
                        offset: 0,
                        size: None,
                    },
                ],
                w1.div_ceil(WORKGROUP),
                h1.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::Band1,
                slot_band1(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.l1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_m2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.b1,
                        offset: 0,
                        size: None,
                    },
                ],
                w1.div_ceil(WORKGROUP),
                h1.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandVRgb,
                slot_up_b1_base(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.b1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                ],
                w1.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandHRgb,
                slot_up_b1_base(n) + 1,
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_b1,
                        offset: 0,
                        size: None,
                    },
                ],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::Finish,
                slot_finish(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.l0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_b1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.coverage,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.out,
                        offset: 0,
                        size: None,
                    },
                ],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );
        }

        // Read back the fused level 0.
        let out_bytes = (px0 as u64) * 12;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fusion_readback"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        enc.copy_buffer_to_buffer(&bufs.out, 0, &readback, 0, out_bytes);
        self.queue.submit(Some(enc.finish()));

        read_back(&self.device, &readback, out_bytes)
    }

    /// One kernel dispatch: whole-buffer or slice bindings, one uniform
    /// arena slot, optional z-extended grid (the whole-buffer soften
    /// dispatches cover the images on z; every other kernel dispatches z=1).
    #[allow(clippy::too_many_arguments)]
    fn dispatch_kernel<'a>(
        &'a self,
        pass: &mut wgpu::ComputePass<'a>,
        kernel: Kernel,
        slot: u64,
        entries: &[wgpu::BufferBinding<'a>],
        gw: u32,
        gh: u32,
        gz: u32,
    ) {
        let bgl = &self.bgls[kernel_bgl(kernel)];
        let mut resources: Vec<wgpu::BindGroupEntry> = Vec::with_capacity(entries.len() + 1);
        resources.push(wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: self.arena.as_ref().expect("capacity"),
                offset: 0,
                size: Some(std::num::NonZeroU64::new(UNIFORM_SLOT).unwrap()),
            }),
        });
        for (idx, e) in entries.iter().enumerate() {
            resources.push(wgpu::BindGroupEntry {
                binding: idx as u32 + 1,
                resource: wgpu::BindingResource::Buffer(e.clone()),
            });
        }
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fusion_bg"),
            layout: bgl,
            entries: &resources,
        });
        let pl = &self
            .pipelines
            .iter()
            .find(|(k, _)| *k == kernel)
            .expect("pipeline registered")
            .1;
        pass.set_pipeline(pl);
        pass.set_bind_group(
            0,
            &bg,
            &[u32::try_from(slot * UNIFORM_SLOT).expect("slot fits u32")],
        );
        pass.dispatch_workgroups(gw, gh, gz);
    }
}
