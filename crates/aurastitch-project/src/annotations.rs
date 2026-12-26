use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationConflictStrategy {
    Fail,
    KeepLocal,
    TakeIncoming,
    DuplicateIncoming,
}

#[derive(Debug, Clone)]
pub struct AnnotationMergeOptions {
    pub on_conflict: AnnotationConflictStrategy,
    /// If true, apply deletes from `incoming.deleted_*_ids`.
    ///
    /// Default: false (never delete local annotations during merge).
    pub apply_deletes: bool,
}

impl Default for AnnotationMergeOptions {
    fn default() -> Self {
        Self {
            on_conflict: AnnotationConflictStrategy::Fail,
            apply_deletes: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnnotationDocumentV1 {
    pub version: u32, // = 1

    #[serde(default)]
    pub layers: Vec<AnnotationLayerV1>,

    /// Tombstones for explicit deletion propagation.
    ///
    /// Note: Deletions are never applied unless `AnnotationMergeOptions.apply_deletes=true`.
    #[serde(default)]
    pub deleted_annotation_ids: Vec<String>,
    #[serde(default)]
    pub deleted_layer_ids: Vec<String>,
}

impl Default for AnnotationDocumentV1 {
    fn default() -> Self {
        Self {
            version: 1,
            layers: Vec::new(),
            deleted_annotation_ids: Vec::new(),
            deleted_layer_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnnotationLayerV1 {
    /// Stable layer identifier.
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub annotations: Vec<AnnotationV1>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnnotationV1 {
    /// Stable annotation identifier.
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub geometry: AnnotationGeometryV1,
    #[serde(default)]
    pub style: AnnotationStyleV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnnotationStyleV1 {
    #[serde(default = "default_stroke_px")]
    pub stroke_px: f32,
    #[serde(default = "default_color_rgba")]
    pub color_rgba: [u8; 4],
    #[serde(default)]
    pub fill_rgba: Option<[u8; 4]>,
}

impl Default for AnnotationStyleV1 {
    fn default() -> Self {
        Self {
            stroke_px: default_stroke_px(),
            color_rgba: default_color_rgba(),
            fill_rgba: None,
        }
    }
}

fn default_stroke_px() -> f32 {
    2.0
}

fn default_color_rgba() -> [u8; 4] {
    [255, 184, 0, 255]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnnotationGeometryV1 {
    /// A pinned marker (no text).
    Marker {
        space: AnnotationSpaceV1,
        anchor: [f32; 2],
    },
    /// A text note pinned to a point.
    Note {
        space: AnnotationSpaceV1,
        anchor: [f32; 2],
        text: String,
    },
    /// An axis-aligned rectangle.
    Rect {
        space: AnnotationSpaceV1,
        rect: RectF32V1,
    },
    /// A polyline or polygon.
    Polyline {
        space: AnnotationSpaceV1,
        points: Vec<[f32; 2]>,
        #[serde(default)]
        closed: bool,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum AnnotationSpaceV1 {
    /// Normalized output coordinates: (u,v) in [0,1] where (0,0)=top-left and (1,1)=bottom-right.
    #[default]
    OutputUv,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RectF32V1 {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl AnnotationDocumentV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!(
                "unsupported annotation document version {} (supports v1)",
                self.version
            );
        }

        let mut layer_ids = std::collections::BTreeMap::<&str, usize>::new();
        for (li, layer) in self.layers.iter().enumerate() {
            if layer.id.trim().is_empty() {
                anyhow::bail!("annotation layer id must be non-empty (at index {li})");
            }
            if let Some(prev) = layer_ids.insert(layer.id.as_str(), li) {
                anyhow::bail!(
                    "duplicate annotation layer id '{}' (indices {prev} and {li})",
                    layer.id
                );
            }

            let mut ann_ids = std::collections::BTreeMap::<&str, usize>::new();
            for (ai, ann) in layer.annotations.iter().enumerate() {
                if ann.id.trim().is_empty() {
                    anyhow::bail!(
                        "annotation id must be non-empty (layer '{}' index {ai})",
                        layer.id
                    );
                }
                if let Some(prev) = ann_ids.insert(ann.id.as_str(), ai) {
                    anyhow::bail!(
                        "duplicate annotation id '{}' in layer '{}' (indices {prev} and {ai})",
                        ann.id,
                        layer.id
                    );
                }
                ann.validate_basic().with_context(|| {
                    format!("invalid annotation '{}' in layer '{}'", ann.id, layer.id)
                })?;
            }
        }
        Ok(())
    }

    /// Canonicalize ordering for deterministic exports.
    pub fn normalized_for_export(&self) -> Self {
        let mut out = self.clone();
        out.layers.sort_by(|a, b| a.id.cmp(&b.id));
        for layer in &mut out.layers {
            layer.annotations.sort_by(|a, b| a.id.cmp(&b.id));
        }
        out.deleted_annotation_ids.sort();
        out.deleted_annotation_ids.dedup();
        out.deleted_layer_ids.sort();
        out.deleted_layer_ids.dedup();
        out
    }
}

impl AnnotationV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.id.trim().is_empty() {
            anyhow::bail!("annotation.id must be non-empty");
        }
        self.style.validate_basic()?;
        self.geometry.validate_basic()?;
        Ok(())
    }
}

impl AnnotationStyleV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if !self.stroke_px.is_finite() || self.stroke_px < 0.0 {
            anyhow::bail!("annotation.style.stroke_px must be finite and >= 0");
        }
        Ok(())
    }
}

impl AnnotationGeometryV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        fn finite2(p: [f32; 2]) -> bool {
            p[0].is_finite() && p[1].is_finite()
        }
        match self {
            AnnotationGeometryV1::Marker { anchor, .. } => {
                if !finite2(*anchor) {
                    anyhow::bail!("marker anchor must be finite");
                }
            }
            AnnotationGeometryV1::Note { anchor, text, .. } => {
                if !finite2(*anchor) {
                    anyhow::bail!("note anchor must be finite");
                }
                if text.trim().is_empty() {
                    anyhow::bail!("note text must be non-empty");
                }
            }
            AnnotationGeometryV1::Rect { rect, .. } => {
                if !(rect.x.is_finite()
                    && rect.y.is_finite()
                    && rect.width.is_finite()
                    && rect.height.is_finite())
                {
                    anyhow::bail!("rect fields must be finite");
                }
                if rect.width < 0.0 || rect.height < 0.0 {
                    anyhow::bail!("rect width/height must be >= 0");
                }
            }
            AnnotationGeometryV1::Polyline { points, .. } => {
                if points.is_empty() {
                    anyhow::bail!("polyline must have at least 1 point");
                }
                for p in points {
                    if !finite2(*p) {
                        anyhow::bail!("polyline points must be finite");
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnnotationConflictV1 {
    pub layer_id: String,
    pub annotation_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AnnotationMergeReportV1 {
    pub added_layers: u32,
    pub added_annotations: u32,
    pub updated_annotations: u32,
    pub duplicated_annotations: u32,
    pub deleted_layers: u32,
    pub deleted_annotations: u32,
    pub conflicts: Vec<AnnotationConflictV1>,
}

pub fn merge_annotation_documents(
    local: &mut AnnotationDocumentV1,
    incoming: &AnnotationDocumentV1,
    opts: &AnnotationMergeOptions,
) -> anyhow::Result<AnnotationMergeReportV1> {
    use anyhow::Context as _;

    local
        .validate_basic()
        .context("validate local annotations")?;
    incoming
        .validate_basic()
        .context("validate incoming annotations")?;

    let mut report = AnnotationMergeReportV1::default();

    // Optional deletion propagation.
    if opts.apply_deletes {
        let del_layers: std::collections::BTreeSet<&str> = incoming
            .deleted_layer_ids
            .iter()
            .map(|s| s.as_str())
            .collect();
        if !del_layers.is_empty() {
            let before = local.layers.len();
            local.layers.retain(|l| !del_layers.contains(l.id.as_str()));
            report.deleted_layers = (before - local.layers.len()) as u32;
        }

        let del_anns: std::collections::BTreeSet<&str> = incoming
            .deleted_annotation_ids
            .iter()
            .map(|s| s.as_str())
            .collect();
        if !del_anns.is_empty() {
            let mut deleted = 0u32;
            for layer in &mut local.layers {
                let before = layer.annotations.len();
                layer
                    .annotations
                    .retain(|a| !del_anns.contains(a.id.as_str()));
                deleted += (before - layer.annotations.len()) as u32;
            }
            report.deleted_annotations = deleted;
        }
    }

    for inc_layer in &incoming.layers {
        let local_layer_idx = local.layers.iter().position(|l| l.id == inc_layer.id);
        let local_layer = match local_layer_idx {
            None => {
                local.layers.push(inc_layer.clone());
                report.added_layers += 1;
                report.added_annotations += inc_layer.annotations.len() as u32;
                continue;
            }
            Some(idx) => &mut local.layers[idx],
        };

        // Merge annotations within the layer.
        for inc_ann in &inc_layer.annotations {
            let existing_idx = local_layer
                .annotations
                .iter()
                .position(|a| a.id == inc_ann.id);
            match existing_idx {
                None => {
                    local_layer.annotations.push(inc_ann.clone());
                    report.added_annotations += 1;
                }
                Some(i) => {
                    let cur = &local_layer.annotations[i];
                    if cur == inc_ann {
                        continue;
                    }

                    match opts.on_conflict {
                        AnnotationConflictStrategy::Fail => {
                            report.conflicts.push(AnnotationConflictV1 {
                                layer_id: inc_layer.id.clone(),
                                annotation_id: inc_ann.id.clone(),
                                reason: "local and incoming annotation differ".to_string(),
                            });
                        }
                        AnnotationConflictStrategy::KeepLocal => {
                            report.conflicts.push(AnnotationConflictV1 {
                                layer_id: inc_layer.id.clone(),
                                annotation_id: inc_ann.id.clone(),
                                reason: "conflict (kept local)".to_string(),
                            });
                        }
                        AnnotationConflictStrategy::TakeIncoming => {
                            local_layer.annotations[i] = inc_ann.clone();
                            report.updated_annotations += 1;
                        }
                        AnnotationConflictStrategy::DuplicateIncoming => {
                            let mut dup = inc_ann.clone();
                            dup.id = duplicate_annotation_id(&dup.id, &dup);
                            // Ensure no collision.
                            let mut attempt = 0u32;
                            while local_layer.annotations.iter().any(|a| a.id == dup.id) {
                                attempt = attempt.saturating_add(1);
                                dup.id =
                                    duplicate_annotation_id_with_salt(&inc_ann.id, &dup, attempt);
                            }
                            local_layer.annotations.push(dup);
                            report.duplicated_annotations += 1;
                        }
                    }
                }
            }
        }
    }

    Ok(report)
}

fn duplicate_annotation_id(original_id: &str, ann: &AnnotationV1) -> String {
    duplicate_annotation_id_with_salt(original_id, ann, 0)
}

fn duplicate_annotation_id_with_salt(original_id: &str, ann: &AnnotationV1, salt: u32) -> String {
    let mut h = sha2::Sha256::new();
    h.update(b"m12-e4-annotation-dup-v1\0");
    h.update(original_id.as_bytes());
    h.update(b"\0");
    // Serialize the content to make duplication deterministic.
    if let Ok(bytes) = serde_json::to_vec(ann) {
        h.update(&bytes);
    }
    h.update(b"\0");
    h.update(salt.to_le_bytes());
    let digest = hex::encode(h.finalize());
    format!("dup_{original_id}_{}", &digest[0..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_one_note(id: &str, text: &str) -> AnnotationDocumentV1 {
        AnnotationDocumentV1 {
            version: 1,
            layers: vec![AnnotationLayerV1 {
                id: "layer0".to_string(),
                name: "Layer 0".to_string(),
                visible: true,
                locked: false,
                annotations: vec![AnnotationV1 {
                    id: id.to_string(),
                    label: "".to_string(),
                    geometry: AnnotationGeometryV1::Note {
                        space: AnnotationSpaceV1::OutputUv,
                        anchor: [0.25, 0.5],
                        text: text.to_string(),
                    },
                    style: AnnotationStyleV1::default(),
                }],
            }],
            deleted_annotation_ids: vec![],
            deleted_layer_ids: vec![],
        }
    }

    #[test]
    fn annotation_doc_roundtrip_json() {
        let d = doc_one_note("a1", "hello");
        d.validate_basic().unwrap();
        let s = serde_json::to_string_pretty(&d).unwrap();
        let d2: AnnotationDocumentV1 = serde_json::from_str(&s).unwrap();
        assert_eq!(d, d2);
    }

    #[test]
    fn normalized_for_export_sorts_ids() {
        let mut d = AnnotationDocumentV1::default();
        d.layers.push(AnnotationLayerV1 {
            id: "b".to_string(),
            name: "".to_string(),
            visible: true,
            locked: false,
            annotations: vec![
                AnnotationV1 {
                    id: "z".to_string(),
                    label: "".to_string(),
                    geometry: AnnotationGeometryV1::Marker {
                        space: AnnotationSpaceV1::OutputUv,
                        anchor: [0.0, 0.0],
                    },
                    style: Default::default(),
                },
                AnnotationV1 {
                    id: "a".to_string(),
                    label: "".to_string(),
                    geometry: AnnotationGeometryV1::Marker {
                        space: AnnotationSpaceV1::OutputUv,
                        anchor: [0.0, 0.0],
                    },
                    style: Default::default(),
                },
            ],
        });
        d.layers.push(AnnotationLayerV1 {
            id: "a".to_string(),
            name: "".to_string(),
            visible: true,
            locked: false,
            annotations: vec![],
        });
        d.deleted_annotation_ids = vec!["x".to_string(), "x".to_string(), "a".to_string()];

        let n = d.normalized_for_export();
        assert_eq!(n.layers[0].id, "a");
        assert_eq!(n.layers[1].id, "b");
        assert_eq!(n.layers[1].annotations[0].id, "a");
        assert_eq!(n.layers[1].annotations[1].id, "z");
        assert_eq!(n.deleted_annotation_ids, vec!["a", "x"]);
    }

    #[test]
    fn merge_adds_non_conflicting_annotations() {
        let mut local = AnnotationDocumentV1::default();
        let incoming = doc_one_note("a1", "hello");
        let rep =
            merge_annotation_documents(&mut local, &incoming, &AnnotationMergeOptions::default())
                .unwrap();
        assert_eq!(rep.added_layers, 1);
        assert_eq!(rep.added_annotations, 1);
        assert!(rep.conflicts.is_empty());
        assert_eq!(local.layers.len(), 1);
        assert_eq!(local.layers[0].annotations.len(), 1);
    }

    #[test]
    fn merge_detects_conflict_by_default() {
        let mut local = doc_one_note("a1", "local");
        let incoming = doc_one_note("a1", "incoming");
        let rep =
            merge_annotation_documents(&mut local, &incoming, &AnnotationMergeOptions::default())
                .unwrap();
        assert_eq!(rep.conflicts.len(), 1);
        // local stays.
        let got = match &local.layers[0].annotations[0].geometry {
            AnnotationGeometryV1::Note { text, .. } => text.clone(),
            _ => unreachable!(),
        };
        assert_eq!(got, "local");
    }

    #[test]
    fn merge_can_take_incoming_on_conflict() {
        let mut local = doc_one_note("a1", "local");
        let incoming = doc_one_note("a1", "incoming");
        let opts = AnnotationMergeOptions {
            on_conflict: AnnotationConflictStrategy::TakeIncoming,
            ..Default::default()
        };
        let rep = merge_annotation_documents(&mut local, &incoming, &opts).unwrap();
        assert!(rep.conflicts.is_empty());
        assert_eq!(rep.updated_annotations, 1);
        let got = match &local.layers[0].annotations[0].geometry {
            AnnotationGeometryV1::Note { text, .. } => text.clone(),
            _ => unreachable!(),
        };
        assert_eq!(got, "incoming");
    }

    #[test]
    fn merge_can_duplicate_incoming_on_conflict_deterministically() {
        let mut local = doc_one_note("a1", "local");
        let incoming = doc_one_note("a1", "incoming");
        let opts = AnnotationMergeOptions {
            on_conflict: AnnotationConflictStrategy::DuplicateIncoming,
            ..Default::default()
        };
        let rep = merge_annotation_documents(&mut local, &incoming, &opts).unwrap();
        assert!(rep.conflicts.is_empty());
        assert_eq!(rep.duplicated_annotations, 1);
        assert_eq!(local.layers[0].annotations.len(), 2);
        assert_eq!(local.layers[0].annotations[0].id, "a1");
        assert!(local.layers[0].annotations[1].id.starts_with("dup_a1_"));
    }
}
