//! Post-warp render-path pixel kernels, ported as a tested library
//! (ADR-0026/0027).
//!
//! Each submodule mirrors exactly one CPU pixel kernel of the quality-render
//! path (`crates/aurastitch-core/src/final_render_quality/`), carries its
//! parity bound, and its integration point in a module-level doc comment.
//!
//! CPU-kernel inventory of the quality-render tiled path (post-warp stage),
//! and which of them are ported:
//!
//! | CPU kernel (file)                                   | Classification            |
//! |-----------------------------------------------------|---------------------------|
//! | Exposure/WB gain multiply (`photometric::exposure`)  | Already inside the warp   |
//! |                                                      | kernel (`gain_rgba` in    |
//! |                                                      | `warp_sample.wgsl`); WB   |
//! |                                                      | folds into per-image      |
//! |                                                      | gains pre-render          |
//! |                                                      | (`apply_white_balance_to_ |
//! |                                                      | gains`). No separate pass.|
//! | `fill::diffuse_fill_rgba` (`fill/mod.rs:29`)         | PORTED: [`fill_diffuse`]  |
//! | Ordered-Bayer dither (`dither.rs:108`)               | PORTED: [`dither_bayer`]  |
//! | Floyd–Steinberg dither (`dither.rs:159`)             | CPU-stays: sequential     |
//! |                                                      | serpentine error          |
//! |                                                      | diffusion; each output    |
//! |                                                      | byte depends on the       |
//! |                                                      | accumulated error of up   |
//! |                                                      | to 4 predecessors, so no  |
//! |                                                      | parallel re-ordering can  |
//! |                                                      | reproduce the pinned      |
//! |                                                      | byte goldens.             |
//! | Tonemap (`hdr.rs:1087`, `apply_tonemap_to_pixel_`    | PORTED: [`tonemap`]       |
//! | `with_mode`)                                         |                           |
//! | Vignetting / feather / mask weights                  | Already inside the warp   |
//! |                                                      | kernel (`vignetting_`     |
//! |                                                      | `correction`, `feather_`  |
//! |                                                      | `weight`, `sample_mask_`  |
//! |                                                      | `nearest` in              |
//! |                                                      | `warp_sample.wgsl`).      |
//! | Blend weights / soften / fusion score                | Blend stage scope — owned |
//! | (`blend/mod.rs`, `blend/score.rs`)                   | by the sibling blend GPU  |
//! |                                                      | port this wave; not       |
//! |                                                      | touched here.             |
//! | Patch overlay re-projection (`patch.rs`)             | CPU-stays (this wave):    |
//! |                                                      | full per-pixel re-        |
//! |                                                      | projection warp of patch  |
//! |                                                      | sources, not a simple     |
//! |                                                      | per-pixel pass; reuses    |
//! |                                                      | the whole warp surface.   |
//! | View transform + color-policy encode                 | PORTED inside the FUSED   |
//! | (`color/view.rs:43`, `color/policy.rs:120/138/160`)  | kernel ([`fused_pixel`],  |
//! |                                                      | v2 fast-follow            |
//! |                                                      | 2026-10-14). The "stand-  |
//! |                                                      | alone port non-goal" note |
//! |                                                      | was about GPU powf noise  |
//! |                                                      | at round boundaries:      |
//! |                                                      | measured (exhaustive f32  |
//! |                                                      | [0,1] sweep — 6 byte      |
//! |                                                      | flips in 1,065,353,216    |
//! |                                                      | inputs, all traceable to  |
//! |                                                      | CPU libm powf being       |
//! |                                                      | ~0.5 ulp off correctly-   |
//! |                                                      | rounded), then overtaken  |
//! |                                                      | by the inverse-threshold- |
//! |                                                      | table encode              |
//! |                                                      | ([`encode_srgb`]): the    |
//! |                                                      | CPU byte map is a         |
//! |                                                      | monotone step function,   |
//! |                                                      | so the GPU bisects        |
//! |                                                      | thresholds built from the |
//! |                                                      | CPU encoder instead of    |
//! |                                                      | computing a powf — byte-  |
//! |                                                      | exact by construction.    |
//! |                                                      | Ships fused with tonemap  |
//! |                                                      | + Bayer dither only,      |
//! |                                                      | ViewTransform::None +     |
//! |                                                      | BT.709 primaries; the     |
//! |                                                      | separable kernels stay as |
//! |                                                      | the parity references.    |
//! | `Rgb16RowQuantizer` (`dither.rs:213`)                | CPU-stays: row-streaming  |
//! |                                                      | export-time API with      |
//! |                                                      | sequential FS state; the  |
//! |                                                      | ordered mode there is     |
//! |                                                      | trivially cheap.          |
//!
//! Determinism contract for every kernel here: pure per-pixel (or fixed-
//! stencil Jacobi) math over read-only inputs, one writer per output element,
//! no atomics — outputs are bitwise stable run-to-run on a given adapter and
//! order-independent across invocations.
//!
//! Set verification (2026-10-13, kernel-library wave): the quality render has
//! three tiled output-encoding paths sharing one stage order — fill → (patches)
//! → tonemap → encode → (dither, u8 only), in
//! `final_render_quality/tile.rs` and `output.rs`. The
//! exposure/WB gain multiply was re-checked rather than assumed: on CPU it is
//! fused with per-source sampling (the warp loop of
//! `final_render_quality/warp.rs`) and the warp kernel already multiplies
//! `gain_rgba` (`warp_sample.wgsl:229`), with white balance folded into per-image gains
//! pre-render (`photometric/white_balance.rs:215`) — so there is no standalone
//! gain pass to port, and no kernel was added to the set. The u8 path is also
//! the only dithered output (16-bit/f32 are never dithered, `dither.rs` module
//! docs). WGSL parse/validate coverage for these three shaders lives in each
//! submodule's `wgsl_parses_and_validates` test (kept out of the `lib.rs`
//! shared test while the blend wave is in flight); the naga dev-dependency
//! backs it.

pub mod deghost_bias;
pub mod dither_bayer;
pub mod encode_srgb;
pub mod fill_diffuse;
pub mod fused_pixel;
pub mod tonemap;

/// True when an `anyhow::Error` from `wgpu_device::request_device` means "no
/// usable adapter on this host" — the shared self-skip contract used by the
/// execution tests. A machine that is there to test the GPU sets
/// `AURASTITCH_REQUIRE_GPU=1`, and then they fail instead.
#[cfg(test)]
pub(crate) fn is_adapter_absent(err: &anyhow::Error) -> bool {
    let msg = format!("{err:#}");
    let absent = msg.contains("no wgpu adapter available") || msg.contains("request_device failed");
    assert!(
        !absent || std::env::var_os("AURASTITCH_REQUIRE_GPU").is_none(),
        "AURASTITCH_REQUIRE_GPU is set: {msg}"
    );
    absent
}

/// Parse + naga-validate one of this module's WGSL sources (works on every
/// host, no adapter needed).
#[cfg(test)]
pub(crate) fn validate_wgsl(src: &str) {
    let module = naga::front::wgsl::parse_str(src).expect("wgsl parse");
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator.validate(&module).expect("wgsl validate");
}
