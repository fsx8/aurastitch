# real-lookout

Wide-sweep gate: 11 frames from the Klucanina lookout tower, turning through
about 265 degrees, not in shooting order, with large exposure differences and
partly blown-out sky.

- Photos by Dezidor, "Rozhledna Klucanina, výhled" 8, 9 and 11 to 19,
  Wikimedia Commons, licensed under
  [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).
- Not in the repository. `photos.json` lists the source page, address and
  SHA-256 of each photo; this downloads them (1280 px versions, 3.4 MB):

  ```bash
  cargo run -p aurastitch-tests --release --bin fetch-photos -- real-lookout
  ```

- `baseline/real_photo/real-lookout/panorama.png` is our stitch of these
  photos, reduced to 1600 px, and is under the same licence.

Gates: alignment success, at least 10 verified pairs, at least 250 degrees
kept by the automatic framing (it once cut off everything more than 180
degrees from the left edge), reprojection <= 3.6 px, SSIM against the reviewed
baseline. It renders with the settings of `stitch`.
