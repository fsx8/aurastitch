# Lens Profiles

This page is about the old panels. The new window is described in [main_window.md](main_window.md). There, they are under Lens and camera.

App version: 0.1.0

Lens profiles are reusable snapshots of lens intrinsics (and optional vignetting/CA models).

## Apply to lens groups

Projects group images into lens groups. Applying a profile copies its values into a lens group, improving consistency and reducing re-optimization work.

## Import and calibration

In Advanced mode you can:

- import profiles (e.g. OpenCV-style)
- calibrate a profile from a lens group
- lock a lens group to a profile
