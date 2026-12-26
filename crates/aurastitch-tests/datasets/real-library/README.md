# real-library

Hard-capture gate: 14 handheld portrait frames of the McDonald Road library in
Edinburgh, in several rows, with traffic between the shots, exposure
differences and blown-out sky.

- Photos by Brian McNeil, "McDonald Road library, Edinburgh" 007 to 016 and
  019 to 022, Wikimedia Commons, licensed under
  [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).
- Not in the repository. `photos.json` lists the source page, address and
  SHA-256 of each photo; this downloads them (1280 px versions, 7.3 MB):

  ```bash
  cargo run -p aurastitch-tests --release --bin fetch-photos -- real-library
  ```

- Frames 017 and 018 are left out because a number plate is readable in them.
- `baseline/real_photo/real-library/panorama.png` is our stitch of these
  photos, reduced to 1200 px, and is under the same licence.

Gates: alignment success, at least 50 verified pairs (catches a regression of
the overlap-guided pair expansion, ADR-0049), reprojection <= 3.5 px, SSIM
against the reviewed baseline. It renders with the settings of `stitch`.
