# Camera response fit (EMoR)

`photometric.response = "emor"` (`--photometric-response emor`) fits the camera
response curve together with exposure, white balance, flare and vignetting from
the overlaps. The curve model is the Empirical Model of Response by Grossberg
and Nayar. Its tables are not part of the repository; see
`docs/reference/third_party_notices.md`.

The solver is `aurastitch-core/src/photometric/response_fit.rs`: a
deterministic Levenberg-Marquardt fit with weak priors. The fitted curve
linearizes the inputs, the corrections are baked in, and the result goes back
through the same curve. If the fit is degenerate, the render uses the exposure
correction alone and warns. The default stays `"srgb"`.

## Measured

On eight developed sets, brightness lands within a few levels of the default
or closer to the reference renders. Two things keep the fit opt-in:

- four TIFF sets lose local contrast (0.85 to 0.92 of the reference, against
  about 1.0 with the default);
- absolute brightness error is higher on four sets.

## Open

1. Explain the contrast loss. The round trip is exact for uncorrected pixels,
   so the curve shape for images with a strong gain is the next suspect.
2. Add a real-photo dataset with a clearly non-linear camera response and gate
   on it.
3. Flare, vignetting and response can trade against each other on sets with
   little overlap. Flare stays off by default for that reason.
