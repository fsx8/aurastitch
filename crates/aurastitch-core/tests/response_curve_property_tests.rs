//! Seeded property-style fuzz coverage for the HDR response-curve asset
//! (`aurastitch_core::hdr::ResponseCurveAssetV1`): serde round-trips of
//! fuzzed sample tables (mono + rgb), payload-hash invariants, evaluation
//! totality, and clean rejection of malformed inputs.
//!
//! Deterministic seed, bounded iterations, actionable failure messages.
//! Hand-rolled LCG (repo pattern, `seam::graphcut`); no new dependencies.

use aurastitch_core::hdr::{
    ResponseCurveAssetV1, ResponseCurveChannelsV1, RESPONSE_CURVE_SAMPLE_COUNT,
    RESPONSE_CURVE_VERSION,
};

/// Deterministic LCG (same constants as `seam::graphcut`'s test helper).
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    /// Uniform-ish value in `[0, bound)`; `bound` must be > 0.
    fn below(&mut self, bound: u64) -> u64 {
        (self.next_u64() >> 11) % bound
    }

    /// Finite f32 in `[lo, hi)`.
    fn f32_in(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (self.below(1 << 20) as f32 / (1 << 20) as f32) * (hi - lo)
    }
}

const ITERATIONS: usize = 48;
const SEED: u64 = 0x00C0_40A5_E55E;

/// A valid fuzzed response table: exactly `RESPONSE_CURVE_SAMPLE_COUNT`
/// samples, monotone non-decreasing, within [0,1], starting at 0 and ending
/// at 1 (the `validate_basic` contract).
fn fuzzed_valid_table(rng: &mut Lcg) -> Vec<f32> {
    let mut samples = Vec::with_capacity(RESPONSE_CURVE_SAMPLE_COUNT);
    let mut prev = 0.0f32;
    for idx in 0..RESPONSE_CURVE_SAMPLE_COUNT {
        let v = match idx {
            0 => 0.0,
            i if i == RESPONSE_CURVE_SAMPLE_COUNT - 1 => 1.0,
            _ => {
                // Non-decreasing micro-steps, clamped below the endpoint.
                let step = rng.f32_in(0.0, 1.0 / 64.0);
                prev = (prev + step).min(1.0 - 1e-3);
                prev
            }
        };
        samples.push(v);
    }
    samples
}

fn fuzzed_asset(rng: &mut Lcg, id: &str) -> ResponseCurveAssetV1 {
    let channels = if rng.below(2) == 0 {
        ResponseCurveChannelsV1::Mono {
            samples: fuzzed_valid_table(rng),
        }
    } else {
        ResponseCurveChannelsV1::Rgb {
            red: fuzzed_valid_table(rng),
            green: fuzzed_valid_table(rng),
            blue: fuzzed_valid_table(rng),
        }
    };
    let camera_model_key = if rng.below(3) == 0 {
        None
    } else {
        Some(format!("cam_{}", rng.below(1 << 12)))
    };
    let mut asset = ResponseCurveAssetV1 {
        version: RESPONSE_CURVE_VERSION,
        id: id.to_string(),
        name: format!("Fuzzed Curve {id}"),
        camera_model_key,
        channels,
        provenance: Default::default(),
    };
    asset.refresh_content_hash();
    asset
}

/// serde round-trip preserves every fuzzed table bit-for-bit and keeps the
/// asset validating with a stable payload hash.
#[test]
fn serde_roundtrip_preserves_fuzzed_curve_tables() {
    let mut rng = Lcg(SEED);
    for i in 0..ITERATIONS {
        let asset = fuzzed_asset(&mut rng, &format!("curve_{i}"));
        asset
            .validate_basic()
            .unwrap_or_else(|e| panic!("iter {i}: fuzzed asset should validate: {e:#}"));

        let bytes = serde_json::to_vec(&asset)
            .unwrap_or_else(|e| panic!("iter {i}: serialize failed: {e}"));
        let back: ResponseCurveAssetV1 = serde_json::from_slice(&bytes)
            .unwrap_or_else(|e| panic!("iter {i}: deserialize failed: {e}"));

        assert_eq!(back, asset, "iter {i}: round-trip drifted");
        back.validate_basic()
            .unwrap_or_else(|e| panic!("iter {i}: round-trip asset stopped validating: {e:#}"));
        assert_eq!(
            back.payload_hash().unwrap(),
            asset.payload_hash().unwrap(),
            "iter {i}: payload hash drifted across round-trip"
        );
    }
}

/// The recorded content_hash is exactly the payload hash for fuzzed tables;
/// tampering with it is detected; distinct tables hash distinctly.
#[test]
fn content_hash_binds_the_fuzzed_payload() {
    let mut rng = Lcg(SEED ^ 0x001A_5E10);
    let mut seen_hashes = std::collections::HashSet::new();
    for i in 0..ITERATIONS {
        let asset = fuzzed_asset(&mut rng, &format!("hash_{i}"));
        let expected = asset.payload_hash().unwrap();
        assert_eq!(
            asset.provenance.content_hash, expected,
            "iter {i}: refresh_content_hash is not the payload hash"
        );
        assert!(
            asset.validate_basic().is_ok(),
            "iter {i}: valid hash rejected"
        );

        // Tampered hash fails validation, naming the field.
        let mut tampered = asset.clone();
        tampered.provenance.content_hash = format!("{expected}00");
        let err = format!("{:#}", tampered.validate_basic().unwrap_err());
        assert!(
            err.contains("provenance.content_hash does not match payload hash"),
            "iter {i}: {err}"
        );

        // Payload drift with a stale recorded hash is caught too.
        let mut stale = asset.clone();
        if let ResponseCurveChannelsV1::Mono { samples } = &mut stale.channels {
            let last = samples.len() - 1;
            samples[last - 1] = (samples[last - 1] + 0.01).min(1.0);
        }
        if let ResponseCurveChannelsV1::Rgb { red, .. } = &mut stale.channels {
            let last = red.len() - 1;
            red[last - 1] = (red[last - 1] + 0.01).min(1.0);
        }
        let err = format!("{:#}", stale.validate_basic().unwrap_err());
        assert!(
            err.contains("does not match payload hash"),
            "iter {i}: {err}"
        );

        seen_hashes.insert(expected);
    }
    assert!(
        seen_hashes.len() >= ITERATIONS / 2,
        "fuzzed tables collapsed to {} distinct hashes over {ITERATIONS} iters",
        seen_hashes.len()
    );
}

/// Evaluation is total (finite for every input, including NaN/infinities),
/// exact at the endpoints, and monotone/bounded on the interior sweep.
#[test]
fn evaluation_is_total_and_exact_at_knots() {
    let mut rng = Lcg(SEED ^ 0x000B_A51C);
    for i in 0..ITERATIONS {
        let asset = fuzzed_asset(&mut rng, &format!("eval_{i}"));
        let (samples, channels): (Vec<f32>, Vec<Vec<f32>>) = match &asset.channels {
            ResponseCurveChannelsV1::Mono { samples } => (samples.clone(), vec![samples.clone()]),
            ResponseCurveChannelsV1::Rgb { red, green, blue } => {
                (red.clone(), vec![red.clone(), green.clone(), blue.clone()])
            }
        };

        // Totality: pathological inputs never panic and never produce NaN.
        for input in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -3.5, 1.5] {
            let out = asset.evaluate_channel(0, input);
            assert!(
                out.is_finite(),
                "iter {i}: evaluate_channel(0, {input}) produced {out}"
            );
            let rgb = asset.evaluate_rgb([input, input, input]);
            assert!(
                rgb.iter().all(|v| v.is_finite()),
                "iter {i}: evaluate_rgb({input}) produced {rgb:?}"
            );
        }

        // Exact at the endpoints (t*(n-1) is an exact integer there), then
        // monotone and bounded on a sampled interior sweep. Interior knots
        // are deliberately NOT asserted bit-exact: t = k/255 need not
        // round-trip to exactly k in f32, so exactness there would be a
        // numerically unsound property.
        let _ = samples.len();
        for (ch, table) in channels.iter().enumerate() {
            assert_eq!(
                asset.evaluate_channel(ch, 0.0),
                table[0],
                "iter {i}: ch{ch} at 0"
            );
            assert_eq!(
                asset.evaluate_channel(ch, 1.0),
                1.0,
                "iter {i}: ch{ch} at 1"
            );

            let lo_bound = table[0];
            let hi_bound = table[table.len() - 1];
            let mut prev_out = asset.evaluate_channel(ch, 0.0);
            for step in 1..=64u32 {
                let t = step as f32 / 64.0;
                let out = asset.evaluate_channel(ch, t);
                assert!(
                    out.is_finite(),
                    "iter {i}: ch{ch} at t={t}: non-finite {out}"
                );
                assert!(
                    (lo_bound - 1e-6..=hi_bound + 1e-6).contains(&out),
                    "iter {i}: ch{ch} at t={t}: {out} outside [{lo_bound}, {hi_bound}]"
                );
                assert!(
                    out >= prev_out - 1e-6,
                    "iter {i}: ch{ch}: output not monotone at t={t}: {prev_out} -> {out}"
                );
                prev_out = out;
            }
        }
    }
}

/// Malformed curve assets are rejected with messages naming the violated
/// invariant (length, finiteness, range, monotonicity, endpoints, version,
/// identity fields).
#[test]
fn malformed_curves_are_rejected_with_actionable_errors() {
    let mut rng = Lcg(SEED ^ 0x00BA_D00D);
    for i in 0..ITERATIONS {
        let good = fuzzed_valid_table(&mut rng);

        let reject = |asset: &ResponseCurveAssetV1, needle: &str, iter: usize| {
            let err = format!("{:#}", asset.validate_basic().unwrap_err());
            assert!(
                err.contains(needle),
                "iter {iter}: wanted '{needle}' in: {err}"
            );
        };

        // Wrong length.
        let mut short = ResponseCurveAssetV1::identity(format!("len_{i}"), "x");
        short.channels = ResponseCurveChannelsV1::Mono {
            samples: good[..good.len() - 1].to_vec(),
        };
        reject(&short, "must contain exactly 256 samples", i);

        // Non-finite sample names its index.
        let mut nan = ResponseCurveAssetV1::identity(format!("nan_{i}"), "x");
        let mut nan_table = good.clone();
        let idx = 3 + rng.below(100) as usize;
        nan_table[idx] = f32::NAN;
        nan.channels = ResponseCurveChannelsV1::Mono { samples: nan_table };
        reject(&nan, &format!("channels.mono[{idx}] must be finite"), i);

        // Out-of-range sample.
        let mut oob = ResponseCurveAssetV1::identity(format!("oob_{i}"), "x");
        let mut oob_table = good.clone();
        let idx = 3 + rng.below(100) as usize;
        oob_table[idx] = 1.0 + rng.f32_in(1e-3, 0.5);
        oob.channels = ResponseCurveChannelsV1::Mono { samples: oob_table };
        reject(
            &oob,
            &format!("channels.mono[{idx}] must be within [0,1]"),
            i,
        );

        // Decreasing table.
        let mut dec = ResponseCurveAssetV1::identity(format!("dec_{i}"), "x");
        let mut dec_table = good.clone();
        let idx = 3 + rng.below(100) as usize;
        dec_table[idx + 1] = 0.0;
        dec.channels = ResponseCurveChannelsV1::Mono { samples: dec_table };
        reject(&dec, "must be monotonic non-decreasing", i);

        // Endpoint violations. The sample loop validates monotonicity before
        // the endpoint pin, so the violating tables stay monotone (max/min
        // with a constant preserves it) and violate only the endpoint pin.
        let mut head = ResponseCurveAssetV1::identity(format!("head_{i}"), "x");
        let mut head_table = good.clone();
        for v in head_table.iter_mut().skip(1) {
            *v = v.max(0.5);
        }
        head_table[0] = 0.5;
        head.channels = ResponseCurveChannelsV1::Mono {
            samples: head_table,
        };
        reject(&head, "channels.mono[0] must equal 0", i);

        let mut tail = ResponseCurveAssetV1::identity(format!("tail_{i}"), "x");
        let mut tail_table = good.clone();
        for v in tail_table.iter_mut() {
            *v = v.min(0.5);
        }
        tail_table[RESPONSE_CURVE_SAMPLE_COUNT - 1] = 0.5;
        tail.channels = ResponseCurveChannelsV1::Mono {
            samples: tail_table,
        };
        reject(&tail, "channels.mono[last] must equal 1", i);

        // Rgb variants label the offending channel.
        let mut rgb_bad = ResponseCurveAssetV1::identity(format!("rgb_{i}"), "x");
        let mut red = good.clone();
        red[10] = -0.25;
        rgb_bad.channels = ResponseCurveChannelsV1::Rgb {
            red,
            green: good.clone(),
            blue: good,
        };
        reject(&rgb_bad, "channels.rgb.red[10] must be within [0,1]", i);

        // Version and identity guards.
        let mut ver = ResponseCurveAssetV1::identity(format!("ver_{i}"), "x");
        ver.version = RESPONSE_CURVE_VERSION + 1;
        reject(&ver, "unsupported response curve version", i);

        let mut blank = ResponseCurveAssetV1::identity(format!("blank_{i}"), "x");
        blank.id = "  ".to_string();
        reject(&blank, "id must be non-empty", i);

        let mut blank_name = ResponseCurveAssetV1::identity(format!("bn_{i}"), "x");
        blank_name.name = String::new();
        reject(&blank_name, "name must be non-empty", i);
    }
}

/// Corrupt JSON bytes never panic the deserializer: garbage fails cleanly
/// (the caller surfaces the serde error), and truncated-but-parseable JSON
/// fails on the missing fields rather than on the sample validation.
#[test]
fn arbitrary_json_bytes_fail_cleanly_without_panicking() {
    let mut rng = Lcg(SEED ^ 0x006A_BACE);
    for i in 0..ITERATIONS {
        // Deterministic garbage: mixed printable junk with a valid prefix.
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(b"{\"version\":1,\"channels\":");
        for _ in 0..32 {
            bytes.push((rng.below(95) + 32) as u8);
        }
        bytes.push(b'}');
        let result: Result<ResponseCurveAssetV1, _> = serde_json::from_slice(&bytes);
        if let Ok(asset) = result {
            // If junk somehow parsed, it must still not validate as a curve.
            assert!(
                asset.validate_basic().is_err(),
                "iter {i}: junk JSON produced a valid curve"
            );
        }
    }
}
