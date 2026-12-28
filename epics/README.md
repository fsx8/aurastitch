# Epics

Briefs for larger pieces of work that are not finished. Each states the
outcome, the scope and how to check it. When one ships, its lasting parts move
to `docs/` or `DECISIONS.md` and the brief is deleted.

- [`MAIN_WINDOW.md`](MAIN_WINDOW.md): one main window built around the panorama,
  in place of the panels and the separate Panorama Editor. It is the default;
  removing the old window and handling folders are left.
- [`CORE_SPLIT.md`](CORE_SPLIT.md): split `panobella-core` into smaller
  crates.
- [`GRADIENT_SEAM.md`](GRADIENT_SEAM.md): finish the gradient-domain seam
  blend (`photometric.blend = "gradient"`).
- [`EMOR_FITTING.md`](EMOR_FITTING.md): finish the camera response fit
  (`photometric.response = "emor"`).
