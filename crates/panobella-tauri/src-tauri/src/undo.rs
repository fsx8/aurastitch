use panobella_project::PanobellaProjectV1;

#[derive(Debug, Clone)]
pub struct UndoEntry {
    pub project: PanobellaProjectV1,
    pub dirty: bool,
}

#[derive(Debug, Clone)]
pub struct UndoStack {
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    capacity: usize,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            // Each entry holds a full project snapshot; 50 steps bounds the
            // session memory footprint while staying generous for editing.
            capacity: 50,
        }
    }
}

impl UndoStack {
    #[cfg(test)]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Historical clean flags refer to the previous file contents. After a
    /// save, traversing history must prompt to save those earlier snapshots.
    /// The current saved snapshot is pushed with dirty=false by undo/redo.
    pub fn mark_saved(&mut self) {
        for entry in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            entry.dirty = true;
        }
    }

    /// Save As changes the base directory for every historical snapshot too.
    pub fn rebase_asset_paths(&mut self, from_dir: &std::path::Path, to_dir: &std::path::Path) {
        for entry in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            panobella_project::rebase_project_asset_paths(&mut entry.project, from_dir, to_dir);
        }
    }

    pub fn push_undo(&mut self, entry: UndoEntry) {
        self.undo.push(entry);
        if self.undo.len() > self.capacity {
            let drain = self.undo.len() - self.capacity;
            self.undo.drain(0..drain);
        }
    }

    pub fn clear_redo(&mut self) {
        self.redo.clear();
    }

    pub fn undo(&mut self, current: UndoEntry) -> Option<UndoEntry> {
        let prev = self.undo.pop()?;
        self.redo.push(current);
        Some(prev)
    }

    pub fn redo(&mut self, current: UndoEntry) -> Option<UndoEntry> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        if self.undo.len() > self.capacity {
            let drain = self.undo.len() - self.capacity;
            self.undo.drain(0..drain);
        }
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;

    fn proj_with_images(n: u32) -> PanobellaProjectV1 {
        let mut p = blank_project();
        for i in 0..n {
            p.images.push(panobella_project::ProjectImageV1 {
                id: i,
                image: panobella_project::ImageRef {
                    path: std::path::PathBuf::from(format!("/tmp/{i}.png")),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            });
        }
        p
    }

    #[test]
    fn undo_redo_restores_project_and_dirty() {
        let mut stack = UndoStack::with_capacity(10);
        let p0 = proj_with_images(0);
        let p1 = proj_with_images(1);
        let p2 = proj_with_images(2);

        stack.push_undo(UndoEntry {
            project: p0.clone(),
            dirty: false,
        });
        stack.push_undo(UndoEntry {
            project: p1.clone(),
            dirty: true,
        });

        let prev = stack
            .undo(UndoEntry {
                project: p2.clone(),
                dirty: true,
            })
            .unwrap();
        assert_eq!(prev.project.images.len(), 1);
        assert!(prev.dirty);
        assert!(stack.can_redo());

        let next = stack
            .redo(UndoEntry {
                project: prev.project.clone(),
                dirty: prev.dirty,
            })
            .unwrap();
        assert_eq!(next.project.images.len(), 2);
        assert!(next.dirty);
    }

    #[test]
    fn push_clears_redo_in_caller() {
        let mut stack = UndoStack::with_capacity(10);
        let p0 = proj_with_images(0);
        let p1 = proj_with_images(1);
        let p2 = proj_with_images(2);
        stack.push_undo(UndoEntry {
            project: p0,
            dirty: false,
        });
        let _ = stack.undo(UndoEntry {
            project: p1,
            dirty: true,
        });
        assert!(stack.can_redo());

        // New edit should clear redo.
        stack.clear_redo();
        stack.push_undo(UndoEntry {
            project: p2,
            dirty: true,
        });
        assert!(!stack.can_redo());
    }

    #[test]
    fn saving_moves_the_clean_point_out_of_the_undo_history() {
        let mut stack = UndoStack::default();
        stack.push_undo(UndoEntry {
            project: proj_with_images(0),
            dirty: false,
        });
        stack.mark_saved();
        let previous = stack
            .undo(UndoEntry {
                project: proj_with_images(1),
                dirty: false,
            })
            .unwrap();
        assert!(previous.dirty, "undo differs from the newly saved file");
        let saved = stack.redo(previous).unwrap();
        assert!(!saved.dirty, "redo restores the saved snapshot");
    }

    #[test]
    fn capacity_discards_oldest_entries() {
        let mut stack = UndoStack::with_capacity(2);
        stack.push_undo(UndoEntry {
            project: proj_with_images(0),
            dirty: false,
        });
        stack.push_undo(UndoEntry {
            project: proj_with_images(1),
            dirty: true,
        });
        stack.push_undo(UndoEntry {
            project: proj_with_images(2),
            dirty: true,
        });
        assert_eq!(stack.undo_len(), 2);
        // Oldest (0) should be gone.
        assert_eq!(stack.undo[0].project.images.len(), 1);
    }
}
