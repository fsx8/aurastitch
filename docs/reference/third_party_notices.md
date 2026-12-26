# Third-party notices

Third-party data AuraStitch uses and its terms; add new entries on top.

## Test photos from Wikimedia Commons (not included)

- **What**: 14 photos of the McDonald Road library in Edinburgh by Brian
  McNeil and 11 photos from the Klucanina lookout tower by Dezidor.
- **Terms**: [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). The
  repository contains only our stitched, reduced reference panoramas of them
  (`crates/aurastitch-tests/baseline/real_photo/real-library` and
  `real-lookout`), under the same licence.
- **Use**: regression tests. `fetch-photos` downloads the originals; each
  photo's page is listed in the dataset's `photos.json`.

## EMoR response model tables (not included)

- **What**: `emor.txt` and `invemor.txt`, the Empirical Model of Response (mean
  curve and 25 PCA basis vectors, forward and inverse).
- **Authors**: M.D. Grossberg and S.K. Nayar, "Modeling the Space of Camera
  Response Functions", IEEE Transactions on Pattern Analysis and Machine
  Intelligence 26(10):1272-1282, 2004.
- **Terms**: the download page states no licence, so the files are not part of
  this repository.
- **Use**: only `--photometric-response emor` needs them. Download both from
  <https://www.cs.columbia.edu/CAVE/software/softlib/dorf.php> and set
  `AURASTITCH_EMOR_DIR` to their folder. Their SHA-256 is checked.
