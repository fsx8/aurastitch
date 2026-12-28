# Panoramic video stitching

AuraStitch supports stitching a short panoramic video (or pre-extracted frame sequences) by reusing a locked alignment from a reference frame.

This workflow is frame-sequence-first: you stitch frames deterministically and optionally encode the stitched frames back into a video.

## 1) Ingest (frames manifest)

If you already have per-camera frame folders (recommended for determinism):

```bash
aurastitch-cli video ingest \
  --camera-dir /path/to/cam0_frames \
  --camera-dir /path/to/cam1_frames \
  --out-dir /path/to/ingest_out
```

This writes:
- `/path/to/ingest_out/frames_manifest.json`

Frames are matched by filename across cameras (intersection). Missing files are recorded as `dropped` in the manifest.

If you pass `--fps`, the manifest will also include a best-effort `pts_ms` timestamp per frame (derived from the frame index).

If you have camera videos and `ffmpeg` installed:

```bash
aurastitch-cli video ingest \
  --camera-video /path/to/cam0.mp4 \
  --camera-video /path/to/cam1.mp4 \
  --out-dir /path/to/ingest_out \
  --fps 30
```

This extracts frames under `/path/to/ingest_out/extracted_frames/` and builds the same manifest.

## 2) Prepare a reference project

Create/alignment a reference project from a single representative frame (typically frame 1). The reference project should be a normal AuraStitch project that renders correctly.

You can also embed a sequence lock into your reference template/project using:

```bash
aurastitch-cli template lock-alignment-from-project --template template.json --project reference_project.json
```

If the reference project already contains `sequence.enabled=true` and an `alignment_lock`, `video stitch` reuses it directly.

## 3) Stitch frames (locked alignment reuse)

```bash
aurastitch-cli video stitch \
  --manifest /path/to/ingest_out/frames_manifest.json \
  --reference-project /path/to/reference_project.json \
  --out-dir /path/to/stitch_out \
  --workers 4
```

Notes:
- `--workers` parallelizes across frames.
- `--inner-threads` (default: 1) controls Rayon threads *within* each frame render; keeping this low improves determinism.

Outputs:
- Stitched frames in `/path/to/stitch_out/frames/` named `frame_000001.png`, `frame_000002.png`, ...
- Per-frame job folders in `/path/to/stitch_out/jobs/` (checkpoints, engine `report.json`, etc.)
- Aggregate report `/path/to/stitch_out/frame_report.json`

By default, `video stitch` uses `--ba-backend noop` to enforce strict parameter reuse.

## 4) Optional: encode frames back to video

```bash
aurastitch-cli video encode \
  --frames-dir /path/to/stitch_out/frames \
  --out /path/to/stitch_out/out.mp4 \
  --fps 30
```

Encoding is an optional post-step and does not affect stitched frame pixels.
