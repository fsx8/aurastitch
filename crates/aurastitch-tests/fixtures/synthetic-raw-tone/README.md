# Synthetic RAW tone chart

`chart.dng` is a generated 48 × 48, uncompressed 16-bit RGB LinearRaw DNG
with three neutral bands. The top 12 rows have sensor value 0.034, the
next 22 rows have value 0.30, and the final 14 rows have value 0.80. The
bands are quantized to 16 bits and use neutral white balance. The chart
contains no source photographs.

`tests/raw_tone_regression.rs` loads the chart through the regular RAW
decoder and renders two aligned copies through the final export pipeline.
The shadow band anchors the display curve and the middle band checks
that the new curve increases contrast.

`chart-low-exposure.dng` uses the same generated metadata and layout. Its
bands have values 0.008 (12 rows), 0.025 (24 rows), and 0.104 (12 rows).
The regression verifies that automatic exposure preserves coverage and
increases separation between the darkest and brightest bands.
