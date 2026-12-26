//! Multi-camera rigs and their templates.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::default_true;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigSlotV1 {
    /// Stable slot identifier (e.g. "cam0", "front", "left").
    pub id: String,
    /// Human label for UI display.
    #[serde(default)]
    pub label: String,
    /// Fixed rotation that maps a bearing in the camera frame into the rig frame.
    ///
    /// Semantics: `b_rig = rotation_rig_from_cam * b_cam`.
    pub rotation_rig_from_cam: [[f64; 3]; 3],
    /// Optional fixed translation (position) of the camera origin expressed in the rig frame.
    ///
    /// Note: the renderer/optimizer interpret per-image translation in the world frame.
    /// Rig translations are rotated into world using the solved rig pose.
    #[serde(default)]
    pub translation_rig: Option<[f64; 3]>,
    /// If true (default), keep relative rotations fixed for this slot.
    #[serde(default = "default_true")]
    pub lock_rotation: bool,
    /// If true (default), keep relative translations fixed for this slot.
    #[serde(default = "default_true")]
    pub lock_translation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigInstanceV1 {
    /// Stable identifier for a capture instance (e.g. "shot0001").
    pub id: String,
    /// Slot assignment for this instance: slot_id -> image_id.
    #[serde(default)]
    pub slots: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectRigV1 {
    pub version: u32, // = 1
    pub name: String,
    pub slots: Vec<RigSlotV1>,
    #[serde(default)]
    pub instances: Vec<RigInstanceV1>,
}

impl ProjectRigV1 {
    pub fn validate_basic(&self, n_images: usize) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!("unsupported rig version {} (supports v1)", self.version);
        }
        if self.slots.is_empty() {
            anyhow::bail!("rig.slots must be non-empty");
        }
        let mut slot_ids = std::collections::BTreeSet::new();
        for s in &self.slots {
            if s.id.trim().is_empty() {
                anyhow::bail!("rig slot id must be non-empty");
            }
            if !slot_ids.insert(s.id.clone()) {
                anyhow::bail!("duplicate rig slot id '{}'", s.id);
            }
            for v in s.rotation_rig_from_cam.iter().flatten() {
                if !v.is_finite() {
                    anyhow::bail!("rig slot '{}' has non-finite rotation", s.id);
                }
            }
            if let Some(t) = s.translation_rig {
                for v in t {
                    if !v.is_finite() {
                        anyhow::bail!("rig slot '{}' has non-finite translation", s.id);
                    }
                }
            }
        }
        let mut instance_ids = std::collections::BTreeSet::new();
        let mut used_images = std::collections::BTreeMap::<u32, (String, String)>::new();
        for inst in &self.instances {
            if inst.id.trim().is_empty() {
                anyhow::bail!("rig instance id must be non-empty");
            }
            if !instance_ids.insert(inst.id.clone()) {
                anyhow::bail!("duplicate rig instance id '{}'", inst.id);
            }
            for (slot_id, &img_id) in &inst.slots {
                if !slot_ids.contains(slot_id) {
                    anyhow::bail!(
                        "rig instance '{}' references unknown slot_id '{}'",
                        inst.id,
                        slot_id
                    );
                }
                if (img_id as usize) >= n_images {
                    anyhow::bail!(
                        "rig instance '{}' slot '{}' references unknown image id {}; valid range is 0..{}",
                        inst.id,
                        slot_id,
                        img_id,
                        n_images.saturating_sub(1)
                    );
                }
                if let Some((prev_inst, prev_slot)) = used_images.get(&img_id).cloned() {
                    anyhow::bail!(
                        "rig assigns image id {} more than once ({}:{}, {}:{})",
                        img_id,
                        prev_inst,
                        prev_slot,
                        inst.id,
                        slot_id
                    );
                }
                used_images.insert(img_id, (inst.id.clone(), slot_id.clone()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigTemplateSlotV1 {
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub rotation_rig_from_cam: [[f64; 3]; 3],
    #[serde(default)]
    pub translation_rig: Option<[f64; 3]>,
    /// Optional glob (matched against filename only) used by batch scan / align.
    #[serde(default)]
    pub match_glob: Option<String>,
}

fn default_rig_manifest_filename() -> String {
    "rig_manifest.json".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigTemplateV1 {
    pub version: u32, // = 1
    pub name: String,
    pub slots: Vec<RigTemplateSlotV1>,
    /// Optional manifest filename to look for in an input folder.
    #[serde(default = "default_rig_manifest_filename")]
    pub manifest_filename: String,
    /// If true, allow instances with missing slots (default false).
    #[serde(default)]
    pub allow_partial: bool,
}
