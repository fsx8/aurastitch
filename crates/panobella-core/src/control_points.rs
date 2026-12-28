use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::types::{BundleResultV1, CameraPose, Observation, ObservationsV1};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ImageRef {
    Index(u32),
    Id(String),
}

impl ImageRef {
    pub fn resolve_index(
        &self,
        image_ids: Option<&std::collections::BTreeMap<String, u32>>,
    ) -> Option<u32> {
        match self {
            ImageRef::Index(i) => Some(*i),
            ImageRef::Id(s) => image_ids.and_then(|m| m.get(s).copied()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ControlPoint {
    /// Optional stable identifier (useful for UI), ignored by the core algorithms.
    #[serde(default)]
    pub id: Option<String>,
    pub image_i: u32,
    pub image_j: u32,
    pub point_i: [f64; 2],
    pub point_j: [f64; 2],
    /// Allow disabling a control point (default true).
    ///
    /// Historical note: introduced during Phase D.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Per-control-point weight (default manual weight).
    ///
    /// Historical note: introduced during Phase D.
    #[serde(default)]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ControlPointsV1 {
    pub version: u32, // = 1
    pub points: Vec<ControlPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ControlPoint2D {
    pub id: String,
    #[serde(rename = "imageId")]
    pub image: ImageRef,
    pub x: f64,
    pub y: f64,
    #[serde(default, rename = "linkedTo")]
    pub linked_to: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ControlPointsV2 {
    pub version: u32, // = 2
    pub points: Vec<ControlPoint2D>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlPoints {
    V1(ControlPointsV1),
    V2(ControlPointsV2),
}

impl Serialize for ControlPoints {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            ControlPoints::V1(v) => v.serialize(serializer),
            ControlPoints::V2(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ControlPoints {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let v = serde_json::Value::deserialize(deserializer)?;
        let version = v
            .get("version")
            .and_then(|x| x.as_u64())
            .ok_or_else(|| serde::de::Error::custom("missing control points version"))?;
        match version {
            1 => {
                let cps: ControlPointsV1 =
                    serde_json::from_value(v).map_err(serde::de::Error::custom)?;
                Ok(ControlPoints::V1(cps))
            }
            2 => {
                let cps: ControlPointsV2 =
                    serde_json::from_value(v).map_err(serde::de::Error::custom)?;
                Ok(ControlPoints::V2(cps))
            }
            _ => Err(serde::de::Error::custom(format!(
                "unsupported control points version {version}"
            ))),
        }
    }
}

impl ControlPointsV1 {
    pub fn validate_basic(&self) -> Result<(), crate::Error> {
        if self.version != 1 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("unsupported control points version {}", self.version),
            });
        }
        for (idx, cp) in self.points.iter().enumerate() {
            if cp.image_i == cp.image_j {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("control point {idx} has same image indices"),
                });
            }
            if !(cp.point_i[0].is_finite()
                && cp.point_i[1].is_finite()
                && cp.point_j[0].is_finite()
                && cp.point_j[1].is_finite())
            {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("control point {idx} has non-finite coordinates"),
                });
            }
            if let Some(w) = cp.weight {
                if !(w.is_finite() && w > 0.0) {
                    return Err(crate::Error::InvalidControlPoints {
                        message: format!("control point {idx} has invalid weight {w}"),
                    });
                }
            }
        }
        Ok(())
    }

    pub fn to_observations_v1(
        &self,
        image_sizes: Vec<(u32, u32)>,
        initial_focal_length_px: f64,
    ) -> Result<ObservationsV1, crate::Error> {
        self.validate_basic()?;
        if image_sizes.len() < 2 {
            return Err(crate::Error::InvalidControlPoints {
                message: "need at least 2 image sizes".to_string(),
            });
        }
        let max_idx = (image_sizes.len() - 1) as u32;
        for (idx, cp) in self.points.iter().enumerate() {
            if cp.image_i > max_idx || cp.image_j > max_idx {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!(
                        "control point {idx} references out-of-range image index ({},{})",
                        cp.image_i, cp.image_j
                    ),
                });
            }
        }
        let initial_cameras = image_sizes
            .iter()
            .map(|_| CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: initial_focal_length_px,
                lens: None,
                ca: None,
                translation: None,
            })
            .collect();

        let observations = self
            .points
            .iter()
            .map(|cp| Observation {
                image_i: cp.image_i,
                image_j: cp.image_j,
                point_i: cp.point_i,
                point_j: cp.point_j,
            })
            .collect();

        Ok(ObservationsV1 {
            version: 1,
            observations,
            image_sizes,
            initial_cameras,
        })
    }
}

impl ControlPointsV2 {
    pub fn validate_basic(&self) -> Result<(), crate::Error> {
        if self.version != 2 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("unsupported control points v2 version {}", self.version),
            });
        }
        for (idx, cp) in self.points.iter().enumerate() {
            if !cp.x.is_finite() || !cp.y.is_finite() {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("control point {idx} has non-finite coordinates"),
                });
            }
            if let Some(w) = cp.weight {
                if !(w.is_finite() && w > 0.0) {
                    return Err(crate::Error::InvalidControlPoints {
                        message: format!("control point {idx} has invalid weight {w}"),
                    });
                }
            }
            if cp.id.trim().is_empty() {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("control point {idx} has empty id"),
                });
            }
        }
        Ok(())
    }

    pub fn image_id_index_map(image_ids: &[String]) -> std::collections::BTreeMap<String, u32> {
        image_ids
            .iter()
            .enumerate()
            .map(|(idx, s)| (s.clone(), idx as u32))
            .collect()
    }
}

impl ControlPoints {
    pub fn validate_basic(&self) -> Result<(), crate::Error> {
        match self {
            ControlPoints::V1(v) => v.validate_basic(),
            ControlPoints::V2(v) => v.validate_basic(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Translation2D {
    pub dx: f64,
    pub dy: f64,
}

/// Estimate per-image translations (relative to image 0) by assuming the scene can be approximated
/// as pure translation in image space, and averaging the offsets implied by control points.
///
/// This is intentionally simple and deterministic; it exists to make manual control points useful
/// even with the mock backend, and to provide fixtures that exercise the JSON boundary for BA.
pub fn estimate_translations_from_control_points(
    num_images: usize,
    points: &[ControlPoint],
) -> Result<Vec<Translation2D>, crate::Error> {
    if num_images < 2 {
        return Err(crate::Error::InvalidControlPoints {
            message: "need at least 2 images".to_string(),
        });
    }
    if points.is_empty() {
        return Err(crate::Error::InvalidControlPoints {
            message: "no control points provided".to_string(),
        });
    }

    // Stable, deterministic aggregation of pairwise translations.
    // Key: (min(i,j), max(i,j)) to keep ordering deterministic.
    let mut pair_sum: BTreeMap<(u32, u32), (f64, f64, u32)> = BTreeMap::new(); // (sum_dx, sum_dy, n)

    for cp in points {
        let (i, j) = (cp.image_i, cp.image_j);
        let max_idx = (num_images - 1) as u32;
        if i > max_idx || j > max_idx {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("control point references out-of-range image index ({i},{j})"),
            });
        }

        // Translation that aligns image_j to image_i in pixel space:
        // p_i ~= p_j + t  =>  t = p_i - p_j
        let dx = cp.point_i[0] - cp.point_j[0];
        let dy = cp.point_i[1] - cp.point_j[1];

        let (a, b, sign) = if i < j { (i, j, 1.0) } else { (j, i, -1.0) };
        let entry = pair_sum.entry((a, b)).or_insert((0.0, 0.0, 0));
        entry.0 += sign * dx;
        entry.1 += sign * dy;
        entry.2 += 1;
    }

    // Build adjacency list: from u -> v, pos[v] = pos[u] + t(u->v)
    let mut adj: Vec<Vec<(u32, Translation2D)>> = vec![Vec::new(); num_images];
    for ((a, b), (sum_dx, sum_dy, n)) in pair_sum {
        let n = n.max(1) as f64;
        let dx = sum_dx / n;
        let dy = sum_dy / n;
        adj[a as usize].push((b, Translation2D { dx, dy }));
        adj[b as usize].push((a, Translation2D { dx: -dx, dy: -dy }));
    }

    let mut pos: Vec<Option<Translation2D>> = vec![None; num_images];
    pos[0] = Some(Translation2D { dx: 0.0, dy: 0.0 });

    let mut q = VecDeque::new();
    q.push_back(0u32);

    while let Some(u) = q.pop_front() {
        let base = pos[u as usize].unwrap();
        for (v, t) in adj[u as usize].iter().copied() {
            if pos[v as usize].is_some() {
                continue;
            }
            pos[v as usize] = Some(Translation2D {
                dx: base.dx + t.dx,
                dy: base.dy + t.dy,
            });
            q.push_back(v);
        }
    }

    if pos.iter().any(|p| p.is_none()) {
        return Err(crate::Error::InvalidControlPoints {
            message: "control points do not connect all images (graph is disconnected)".to_string(),
        });
    }

    Ok(pos.into_iter().map(|p| p.unwrap()).collect())
}

/// Helper to build a "result" container when manual control points are used with a BA backend.
pub fn bundle_result_from_observations_identity(observations: &ObservationsV1) -> BundleResultV1 {
    BundleResultV1 {
        version: 1,
        cameras: observations.initial_cameras.clone(),
        mean_reprojection_error: 0.0,
        iterations: 0,
        converged: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_wrong_version() {
        let cps = ControlPointsV1 {
            version: 2,
            points: vec![],
        };
        let err = cps.validate_basic().unwrap_err();
        assert!(err
            .to_string()
            .contains("unsupported control points version"));
    }

    #[test]
    fn estimate_translations_two_images_single_point() {
        let points = vec![ControlPoint {
            id: None,
            image_i: 0,
            image_j: 1,
            point_i: [10.0, 5.0],
            point_j: [3.0, 2.0],
            enabled: None,
            weight: None,
        }];
        let pos = estimate_translations_from_control_points(2, &points).unwrap();
        assert_eq!(pos.len(), 2);
        assert_eq!(pos[0], Translation2D { dx: 0.0, dy: 0.0 });
        assert_eq!(pos[1], Translation2D { dx: 7.0, dy: 3.0 });
    }

    #[test]
    fn estimate_translations_is_direction_agnostic() {
        // Same correspondence, but swapped (image_i/image_j and point order).
        let points = vec![ControlPoint {
            id: None,
            image_i: 1,
            image_j: 0,
            point_i: [3.0, 2.0],
            point_j: [10.0, 5.0],
            enabled: None,
            weight: None,
        }];
        let pos = estimate_translations_from_control_points(2, &points).unwrap();
        assert_eq!(pos[1], Translation2D { dx: 7.0, dy: 3.0 });
    }

    #[test]
    fn estimate_translations_three_images_chain() {
        let points = vec![
            ControlPoint {
                id: None,
                image_i: 0,
                image_j: 1,
                point_i: [5.0, 0.0],
                point_j: [0.0, 0.0],
                enabled: None,
                weight: None,
            },
            ControlPoint {
                id: None,
                image_i: 1,
                image_j: 2,
                point_i: [10.0, 0.0],
                point_j: [0.0, 0.0],
                enabled: None,
                weight: None,
            },
        ];
        let pos = estimate_translations_from_control_points(3, &points).unwrap();
        assert_eq!(pos[1], Translation2D { dx: 5.0, dy: 0.0 });
        assert_eq!(pos[2], Translation2D { dx: 15.0, dy: 0.0 });
    }

    #[test]
    fn estimate_translations_disconnected_graph_is_error() {
        let points = vec![ControlPoint {
            id: None,
            image_i: 0,
            image_j: 1,
            point_i: [0.0, 0.0],
            point_j: [0.0, 0.0],
            enabled: None,
            weight: None,
        }];
        let err = estimate_translations_from_control_points(3, &points).unwrap_err();
        assert!(err
            .to_string()
            .contains("control points do not connect all images"));
    }

    #[test]
    fn to_observations_populates_initial_cameras() {
        let cps = ControlPointsV1 {
            version: 1,
            points: vec![ControlPoint {
                id: Some("cp1".to_string()),
                image_i: 0,
                image_j: 1,
                point_i: [1.0, 2.0],
                point_j: [3.0, 4.0],
                enabled: None,
                weight: None,
            }],
        };
        let obs = cps
            .to_observations_v1(vec![(640, 480), (640, 480)], 500.0)
            .unwrap();
        assert_eq!(obs.version, 1);
        assert_eq!(obs.observations.len(), 1);
        assert_eq!(obs.initial_cameras.len(), 2);
        assert_eq!(obs.initial_cameras[0].focal_length_px, 500.0);
    }

    #[test]
    fn control_points_enum_deserializes_v1_and_v2() {
        let v1 = r#"{"version":1,"points":[{"image_i":0,"image_j":1,"point_i":[1.0,2.0],"point_j":[3.0,4.0]}]}"#;
        let cps: ControlPoints = serde_json::from_str(v1).unwrap();
        assert!(matches!(cps, ControlPoints::V1(_)));

        let v2 = r#"{"version":2,"points":[{"id":"a","imageId":0,"x":1.0,"y":2.0}]}"#;
        let cps: ControlPoints = serde_json::from_str(v2).unwrap();
        assert!(matches!(cps, ControlPoints::V2(_)));
    }

    #[test]
    fn control_points_enum_rejects_unknown_version() {
        let v3 = r#"{"version":3,"points":[]}"#;
        let err = serde_json::from_str::<ControlPoints>(v3).unwrap_err();
        assert!(err
            .to_string()
            .contains("unsupported control points version"));
    }
}
