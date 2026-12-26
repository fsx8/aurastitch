use crate::observations::schema::ObservationsV2;
use crate::types::BundleResultV2;

pub trait BundleAdjuster: Send + Sync {
    fn optimize(&self, observations: &ObservationsV2) -> Result<BundleResultV2, crate::Error>;
    fn backend_name(&self) -> &'static str;
}

pub struct NoopBundleAdjuster;

impl BundleAdjuster for NoopBundleAdjuster {
    fn optimize(&self, observations: &ObservationsV2) -> Result<BundleResultV2, crate::Error> {
        Ok(BundleResultV2 {
            version: 2,
            cameras: observations.initial_cameras.clone(),
            lens_groups: observations.lens_groups.clone(),
            image_lens_group_ids: observations.image_lens_group_ids.clone(),
            mean_reprojection_error: 0.0,
            median_reprojection_error: 0.0,
            iterations: 0,
            converged: true,
            warnings: Vec::new(),
        })
    }

    fn backend_name(&self) -> &'static str {
        "noop"
    }
}

/// Run bundle adjustment in an external process over the stable JSON boundary.
///
/// Historical note: introduced during Phase C as a way to adopt Ceres incrementally without
/// committing to in-process C++ FFI.
///
/// This keeps the main Rust codebase buildable without C++ toolchains and lets Ceres be adopted
/// incrementally (replace the external binary without changing this interface).
pub struct ExternalProcessBundleAdjuster {
    pub cmd: Vec<String>,
    pub timeout_ms: u64,
}

impl BundleAdjuster for ExternalProcessBundleAdjuster {
    fn optimize(&self, observations: &ObservationsV2) -> Result<BundleResultV2, crate::Error> {
        use std::io::{Read as _, Write as _};

        if self.cmd.is_empty() {
            return Err(crate::Error::InvalidControlPoints {
                message: "BA command is empty".to_string(),
            });
        }

        let input =
            serde_json::to_vec(observations).map_err(|e| crate::Error::InvalidControlPoints {
                message: format!("failed to serialize observations: {e}"),
            })?;

        let mut child = std::process::Command::new(&self.cmd[0])
            .args(&self.cmd[1..])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| crate::Error::InvalidControlPoints {
                message: format!("failed to spawn BA process {:?}: {e}", self.cmd),
            })?;

        // Spawn the reader threads BEFORE writing stdin: if the child emits
        // more than one pipe buffer of stdout/stderr while stdin is still
        // open, a blocking write with no concurrent reader would deadlock
        // both processes (and the timeout below could never fire).
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| crate::Error::InvalidControlPoints {
                message: "BA process stdout not available".to_string(),
            })?;
        let stdout_thread = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            stdout.read_to_end(&mut buf)?;
            Ok(buf)
        });

        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| crate::Error::InvalidControlPoints {
                message: "BA process stderr not available".to_string(),
            })?;
        let stderr_thread = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            stderr.read_to_end(&mut buf)?;
            Ok(buf)
        });

        // Write input to stdin and close it. On failure (e.g. the child
        // exited early → EPIPE) reap the child so it cannot linger as a
        // zombie, then surface the write error.
        if let Some(mut stdin) = child.stdin.take() {
            if let Err(e) = stdin.write_all(&input) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("failed to write BA stdin: {e}"),
                });
            }
            // stdin is dropped here, closing the pipe
        }

        // Wait for process with timeout.
        //
        // Note: Always join stdout/stderr reader threads before returning, including on timeout,
        // so we don't leak detached threads.
        let started = std::time::Instant::now();
        let mut timed_out = false;
        let status = loop {
            if started.elapsed().as_millis() as u64 > self.timeout_ms {
                timed_out = true;
                let _ = child.kill();
                break child
                    .wait()
                    .map_err(|e| crate::Error::InvalidControlPoints {
                        message: format!("failed to wait for BA process after kill: {e}"),
                    })?;
            }

            if let Some(status) =
                child
                    .try_wait()
                    .map_err(|e| crate::Error::InvalidControlPoints {
                        message: format!("failed to wait for BA process: {e}"),
                    })?
            {
                break status;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };

        // Join the reader threads
        let out_stdout = stdout_thread
            .join()
            .map_err(|_| crate::Error::InvalidControlPoints {
                message: "stdout reader thread panicked".to_string(),
            })?
            .map_err(|e| crate::Error::InvalidControlPoints {
                message: format!("failed to read BA stdout: {e}"),
            })?;

        let out_stderr = stderr_thread
            .join()
            .map_err(|_| crate::Error::InvalidControlPoints {
                message: "stderr reader thread panicked".to_string(),
            })?
            .map_err(|e| crate::Error::InvalidControlPoints {
                message: format!("failed to read BA stderr: {e}"),
            })?;

        if timed_out {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "BA process timed out after {}ms; stderr: {}",
                    self.timeout_ms,
                    String::from_utf8_lossy(&out_stderr)
                ),
            });
        }

        if !status.success() {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "BA process failed (status {}); stderr: {}",
                    status,
                    String::from_utf8_lossy(&out_stderr)
                ),
            });
        }

        let res: BundleResultV2 = serde_json::from_slice(&out_stdout).map_err(|e| {
            crate::Error::InvalidControlPoints {
                message: format!(
                    "failed to parse BA output JSON: {e}; stderr: {}",
                    String::from_utf8_lossy(&out_stderr)
                ),
            }
        })?;
        validate_bundle_result(observations, &res)?;
        Ok(res)
    }

    fn backend_name(&self) -> &'static str {
        "external-process"
    }
}

fn validate_bundle_result(
    observations: &ObservationsV2,
    res: &BundleResultV2,
) -> Result<(), crate::Error> {
    if res.version != 2 {
        return Err(crate::Error::InvalidControlPoints {
            message: format!("BA output has unsupported version {}", res.version),
        });
    }
    if res.cameras.len() != observations.initial_cameras.len() {
        return Err(crate::Error::InvalidControlPoints {
            message: format!(
                "BA output cameras len {} does not match initial_cameras len {}",
                res.cameras.len(),
                observations.initial_cameras.len()
            ),
        });
    }
    if !res.mean_reprojection_error.is_finite() {
        return Err(crate::Error::InvalidControlPoints {
            message: "BA output mean_reprojection_error is non-finite".to_string(),
        });
    }
    if !res.converged && res.iterations == 0 {
        return Err(crate::Error::InvalidControlPoints {
            message: "BA output indicates failure (converged=false, iterations=0)".to_string(),
        });
    }
    if res.mean_reprojection_error > 1e3 {
        return Err(crate::Error::InvalidControlPoints {
            message: format!(
                "BA output mean reprojection error seems invalid: {}px",
                res.mean_reprojection_error
            ),
        });
    }
    for (idx, cam) in res.cameras.iter().enumerate() {
        if !cam.focal_length_px.is_finite() || cam.focal_length_px <= 0.0 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("BA output camera {idx} has invalid focal length"),
            });
        }
        for r in cam.rotation.iter().flatten() {
            if !r.is_finite() {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("BA output camera {idx} has non-finite rotation"),
                });
            }
        }
    }

    if res.lens_groups.is_empty() {
        return Err(crate::Error::InvalidControlPoints {
            message: "BA output missing lens groups".to_string(),
        });
    }
    if res.image_lens_group_ids.len() != observations.image_lens_group_ids.len() {
        return Err(crate::Error::InvalidControlPoints {
            message: "BA output lens mapping length mismatch".to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CameraPose;

    #[test]
    fn noop_bundle_adjuster_is_identity() {
        let initial_cameras = vec![CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 500.0,
            lens: None,
            ca: None,
            translation: None,
        }];
        let observations = ObservationsV2 {
            version: 2,
            observations: vec![],
            image_sizes: vec![(640, 480)],
            initial_cameras: initial_cameras.clone(),
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: crate::lens::LensParams::from_image_size_default(640, 480),
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string()],
            optimize: crate::observations::schema::OptimizeV1::default(),
            viewpoint_images: vec![],
            rig: None,
        };

        let ba = NoopBundleAdjuster;
        let out = ba.optimize(&observations).unwrap();
        assert_eq!(out.version, 2);
        assert!(out.converged);
        assert_eq!(out.iterations, 0);
        assert_eq!(out.cameras.len(), 1);
        assert_eq!(
            out.cameras[0].focal_length_px,
            initial_cameras[0].focal_length_px
        );
    }

    #[test]
    fn external_validation_rejects_bad_lengths_and_nan() {
        let obs = ObservationsV2 {
            version: 2,
            observations: vec![],
            image_sizes: vec![(10, 10), (10, 10)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: crate::lens::LensParams::from_image_size_default(10, 10),
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: crate::observations::schema::OptimizeV1::default(),
            viewpoint_images: vec![],
            rig: None,
        };

        let bad_len = BundleResultV2 {
            version: 2,
            cameras: vec![CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 100.0,
                lens: None,
                ca: None,
                translation: None,
            }],
            lens_groups: obs.lens_groups.clone(),
            image_lens_group_ids: obs.image_lens_group_ids.clone(),
            mean_reprojection_error: 0.0,
            median_reprojection_error: 0.0,
            iterations: 1,
            converged: true,
            warnings: Vec::new(),
        };
        assert!(validate_bundle_result(&obs, &bad_len).is_err());

        let nan_err = BundleResultV2 {
            version: 2,
            cameras: obs.initial_cameras.clone(),
            lens_groups: obs.lens_groups.clone(),
            image_lens_group_ids: obs.image_lens_group_ids.clone(),
            mean_reprojection_error: f64::NAN,
            median_reprojection_error: f64::NAN,
            iterations: 1,
            converged: true,
            warnings: Vec::new(),
        };
        assert!(validate_bundle_result(&obs, &nan_err).is_err());
    }

    #[test]
    fn external_validation_rejects_failed_convergence_and_absurd_error() {
        let obs = ObservationsV2 {
            version: 2,
            observations: vec![],
            image_sizes: vec![(10, 10), (10, 10)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: crate::lens::LensParams::from_image_size_default(10, 10),
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: crate::observations::schema::OptimizeV1::default(),
            viewpoint_images: vec![],
            rig: None,
        };

        let failed = BundleResultV2 {
            version: 2,
            cameras: obs.initial_cameras.clone(),
            lens_groups: obs.lens_groups.clone(),
            image_lens_group_ids: obs.image_lens_group_ids.clone(),
            mean_reprojection_error: 0.0,
            median_reprojection_error: 0.0,
            iterations: 0,
            converged: false,
            warnings: Vec::new(),
        };
        assert!(validate_bundle_result(&obs, &failed).is_err());

        let absurd = BundleResultV2 {
            version: 2,
            cameras: obs.initial_cameras.clone(),
            lens_groups: obs.lens_groups.clone(),
            image_lens_group_ids: obs.image_lens_group_ids.clone(),
            mean_reprojection_error: 1e9,
            median_reprojection_error: 1e9,
            iterations: 10,
            converged: true,
            warnings: Vec::new(),
        };
        assert!(validate_bundle_result(&obs, &absurd).is_err());
    }

    #[test]
    fn external_validation_rejects_non_finite_rotation() {
        let obs = ObservationsV2 {
            version: 2,
            observations: vec![],
            image_sizes: vec![(10, 10)],
            initial_cameras: vec![CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 100.0,
                lens: None,
                ca: None,
                translation: None,
            }],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: crate::lens::LensParams::from_image_size_default(10, 10),
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string()],
            optimize: crate::observations::schema::OptimizeV1::default(),
            viewpoint_images: vec![],
            rig: None,
        };
        let bad = BundleResultV2 {
            version: 2,
            cameras: vec![CameraPose {
                rotation: [[f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 100.0,
                lens: None,
                ca: None,
                translation: None,
            }],
            lens_groups: obs.lens_groups.clone(),
            image_lens_group_ids: obs.image_lens_group_ids.clone(),
            mean_reprojection_error: 0.0,
            median_reprojection_error: 0.0,
            iterations: 1,
            converged: true,
            warnings: Vec::new(),
        };
        assert!(validate_bundle_result(&obs, &bad).is_err());
    }
}

// NOTE: the in-process Rust solver (`ba.rs` / `ba_lm.rs`) is the production
// bundle-adjustment path. The `BundleAdjuster`
// trait is used for the external process boundary (Phase C Ceres integration).
//
// If you need to use the JSON boundary with an external solver for testing
// purposes, use the `ExternalProcessBundleAdjuster` with a wrapper script.
