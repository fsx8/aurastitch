//! Lens groups of a project bound to lens profiles and to lens database matches.

use std::collections::BTreeMap;

use crate::PanobellaProjectV1;

impl PanobellaProjectV1 {
    /// Re-apply any *unlocked* lens profile bindings.
    ///
    /// This is intentionally best-effort: missing lens groups or missing profiles are left as-is.
    pub fn sync_lens_profile_bindings(&mut self) {
        let by_id = crate::lens_profiles::index_profiles_by_id(&self.lens_profiles);
        for (gid, binding) in self.lens_profile_bindings.clone() {
            if binding.locked {
                continue;
            }
            let Some(profile) = by_id.get(binding.profile_id.as_str()).copied() else {
                continue;
            };
            let Ok(h) = profile.payload_hash() else {
                continue;
            };
            if binding.applied_payload_hash.as_deref() == Some(h.as_str()) {
                continue;
            }
            let Some(g) = self.lens_groups.iter_mut().find(|g| g.id == gid) else {
                continue;
            };
            crate::lens_profiles::apply_profile_to_lens_group(
                g,
                profile,
                crate::lens_profiles::ApplyLensProfileOptions::default(),
            );
            if let Some(b) = self.lens_profile_bindings.get_mut(&gid) {
                b.applied_payload_hash = Some(h);
            }
        }
    }

    pub fn lens_profile_by_id(&self, id: &str) -> Option<&crate::lens_profiles::LensProfileV1> {
        self.lens_profiles.iter().find(|p| p.id == id)
    }

    pub fn add_lens_profile(
        &mut self,
        profile: crate::lens_profiles::LensProfileV1,
    ) -> anyhow::Result<()> {
        profile.validate_basic()?;
        if self.lens_profiles.iter().any(|p| p.id == profile.id) {
            anyhow::bail!("lens profile already exists: {}", profile.id);
        }
        self.lens_profiles.push(profile);
        self.normalize_for_save();
        Ok(())
    }

    pub fn update_lens_profile(
        &mut self,
        profile: crate::lens_profiles::LensProfileV1,
    ) -> anyhow::Result<()> {
        profile.validate_basic()?;
        let Some(slot) = self.lens_profiles.iter_mut().find(|p| p.id == profile.id) else {
            anyhow::bail!("lens profile not found: {}", profile.id);
        };
        *slot = profile;
        // Keep unlocked groups in sync.
        self.sync_lens_profile_bindings();
        self.normalize_for_save();
        Ok(())
    }

    pub fn remove_lens_profile(&mut self, profile_id: &str) -> bool {
        let before = self.lens_profiles.len();
        self.lens_profiles.retain(|p| p.id != profile_id);
        before != self.lens_profiles.len()
    }

    pub fn apply_lens_profile_to_group(
        &mut self,
        lens_group_id: &str,
        profile_id: &str,
        locked: bool,
        opts: crate::lens_profiles::ApplyLensProfileOptions,
    ) -> anyhow::Result<()> {
        let Some(p) = self.lens_profile_by_id(profile_id).cloned() else {
            anyhow::bail!("lens profile not found: {profile_id}");
        };
        let Some(g) = self.lens_groups.iter_mut().find(|g| g.id == lens_group_id) else {
            anyhow::bail!("lens group not found: {lens_group_id}");
        };
        crate::lens_profiles::apply_profile_to_lens_group(g, &p, opts);
        let hash = p.payload_hash()?;
        self.lens_profile_bindings.insert(
            lens_group_id.to_string(),
            crate::lens_profiles::LensGroupProfileBindingV1 {
                profile_id: profile_id.to_string(),
                locked,
                applied_payload_hash: Some(hash),
            },
        );
        Ok(())
    }

    pub fn reapply_lens_profile_bindings(
        &mut self,
        lens_group_ids: &[String],
    ) -> anyhow::Result<()> {
        for lens_group_id in lens_group_ids {
            let Some(binding) = self.lens_profile_bindings.get(lens_group_id).cloned() else {
                anyhow::bail!("lens profile binding not found: {lens_group_id}");
            };
            let Some(profile) = self.lens_profile_by_id(&binding.profile_id).cloned() else {
                anyhow::bail!("lens profile not found: {}", binding.profile_id);
            };
            let Some(group) = self
                .lens_groups
                .iter_mut()
                .find(|group| group.id == *lens_group_id)
            else {
                anyhow::bail!("lens group not found: {lens_group_id}");
            };
            crate::lens_profiles::apply_profile_to_lens_group(
                group,
                &profile,
                crate::lens_profiles::ApplyLensProfileOptions::default(),
            );
            let hash = profile.payload_hash()?;
            self.lens_profile_bindings.insert(
                lens_group_id.clone(),
                crate::lens_profiles::LensGroupProfileBindingV1 {
                    profile_id: binding.profile_id,
                    locked: binding.locked,
                    applied_payload_hash: Some(hash),
                },
            );
        }
        Ok(())
    }

    pub fn lens_db_query_for_group(
        &self,
        lens_group_id: &str,
    ) -> anyhow::Result<Option<crate::lens_db::LensDbMatchQueryV1>> {
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        Ok(queries.into_iter().next())
    }

    pub fn lens_db_queries_for_group(
        &self,
        lens_group_id: &str,
    ) -> anyhow::Result<Vec<crate::lens_db::LensDbMatchQueryV1>> {
        if !self
            .lens_groups
            .iter()
            .any(|group| group.id == lens_group_id)
        {
            anyhow::bail!("lens group not found: {lens_group_id}");
        }
        let mut query_entries = self
            .images
            .iter()
            .filter(|image| image.lens_group_id.as_deref() == Some(lens_group_id))
            .filter_map(|image| {
                image
                    .exif
                    .as_ref()
                    .or(image.source_metadata.as_ref())
                    .map(crate::lens_db::LensDbMatchQueryV1::from_exif)
            })
            .collect::<Vec<_>>();
        query_entries.sort_by(|a, b| {
            lens_db_query_specificity(a)
                .cmp(&lens_db_query_specificity(b))
                .reverse()
                .then_with(|| {
                    serde_json::to_string(a)
                        .unwrap_or_default()
                        .cmp(&serde_json::to_string(b).unwrap_or_default())
                })
        });
        query_entries.dedup();
        Ok(query_entries)
    }

    pub fn lens_db_group_has_mixed_queries(&self, lens_group_id: &str) -> anyhow::Result<bool> {
        Ok(self.lens_db_queries_for_group(lens_group_id)?.len() > 1)
    }

    pub fn lens_db_query_count_for_group(&self, lens_group_id: &str) -> anyhow::Result<usize> {
        Ok(self.lens_db_queries_for_group(lens_group_id)?.len())
    }

    pub fn auto_match_lens_group_from_db(
        &self,
        lens_group_id: &str,
        db: &crate::lens_db::LensDatabaseV1,
    ) -> anyhow::Result<crate::lens_db::LensDbAutoMatchOutcomeV1> {
        // Consult the merged user+factory view (see
        // [`crate::factory_db`]): bundled factory lens profiles fill the
        // gaps, while user entries override factory entries on identity-key
        // conflict so lookups for user DBs behave exactly as before. The
        // match candidates carry payload hashes of this merged view, and
        // [`Self::apply_lens_db_match_to_group`] re-validates against the
        // same view, so matches and applies stay consistent.
        let db = &crate::factory_db::merged_lens_db(db);
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        if queries.is_empty() {
            return db.auto_match(&crate::lens_db::LensDbMatchQueryV1::default());
        }

        #[derive(Clone)]
        struct AggregateCandidate {
            candidate: crate::lens_db::LensDbMatchCandidateV1,
            aggregate_score: i32,
            compatible_queries: usize,
        }

        let mut aggregate = BTreeMap::<(String, String), AggregateCandidate>::new();
        for query in &queries {
            for entry in &db.entries {
                for variant in &entry.variants {
                    let Some(candidate) = db.match_candidate_for_query(
                        entry.stable_id.as_str(),
                        variant.stable_id.as_str(),
                        query,
                    )?
                    else {
                        continue;
                    };
                    let key = (
                        candidate.entry_stable_id.clone(),
                        candidate.variant_stable_id.clone(),
                    );
                    aggregate
                        .entry(key)
                        .and_modify(|value| {
                            value.aggregate_score += candidate.score.total_score;
                            value.compatible_queries += 1;
                            if candidate.score.total_score > value.candidate.score.total_score {
                                value.candidate = candidate.clone();
                            }
                        })
                        .or_insert(AggregateCandidate {
                            aggregate_score: candidate.score.total_score,
                            candidate,
                            compatible_queries: 1,
                        });
                }
            }
        }

        let mut compatible = aggregate
            .into_values()
            .filter(|value| value.compatible_queries == queries.len())
            .collect::<Vec<_>>();
        compatible.sort_by(|a, b| {
            b.aggregate_score
                .cmp(&a.aggregate_score)
                .then_with(|| {
                    a.candidate
                        .entry_stable_id
                        .cmp(&b.candidate.entry_stable_id)
                })
                .then_with(|| {
                    a.candidate
                        .variant_stable_id
                        .cmp(&b.candidate.variant_stable_id)
                })
        });

        if compatible.is_empty() {
            if queries.len() == 1 {
                return db.auto_match(&queries[0]);
            }
            return Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(
                crate::lens_db::LensDbNoMatchV1 {
                    query: queries[0].clone(),
                    reason: crate::lens_db::LensDbNoMatchReasonV1::NoCompatibleEntries,
                    guidance: vec![
                        format!(
                            "Lens group '{lens_group_id}' contains mixed focal/orientation metadata across {} images.",
                            queries.len()
                        ),
                        "Split the lens group or choose a lens DB variant manually; Panobella will not auto-apply an incompatible shared profile.".to_string(),
                    ],
                },
            ));
        }

        if compatible.len() > 1 && compatible[0].aggregate_score == compatible[1].aggregate_score {
            return Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(
                crate::lens_db::LensDbAmbiguousMatchV1 {
                    query: queries[0].clone(),
                    candidates: compatible.into_iter().map(|value| value.candidate).collect(),
                    guidance: vec![
                        "Multiple lens DB variants matched the full lens-group metadata equally well.".to_string(),
                        "Choose one explicitly to keep the applied group profile deterministic.".to_string(),
                    ],
                },
            ));
        }

        let best = compatible.remove(0);
        Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(
            crate::lens_db::LensDbResolvedMatchV1 {
                candidate: best.candidate,
                alternatives: compatible
                    .into_iter()
                    .map(|value| value.candidate)
                    .collect(),
            },
        ))
    }

    pub fn lens_db_compatibility_corpus(
        &self,
        project_id: &str,
    ) -> Vec<crate::lens_db::LensDbCorpusItemV1> {
        let mut items = Vec::new();
        for image in &self.images {
            let Some(lens_group_id) = image.lens_group_id.as_ref() else {
                continue;
            };
            let Some(exif) = image.exif.as_ref().or(image.source_metadata.as_ref()) else {
                continue;
            };
            items.push(crate::lens_db::LensDbCorpusItemV1 {
                project_id: project_id.to_string(),
                lens_group_id: lens_group_id.clone(),
                image_ids: vec![image.id],
                query: crate::lens_db::LensDbMatchQueryV1::from_exif(exif),
            });
        }
        items
    }

    pub fn apply_lens_db_match_to_group(
        &mut self,
        lens_group_id: &str,
        db: &crate::lens_db::LensDatabaseV1,
        resolved: &crate::lens_db::LensDbResolvedMatchV1,
        target_image_size: Option<(u32, u32)>,
    ) -> anyhow::Result<()> {
        // Same merged view as `auto_match_lens_group_from_db` (see
        // [`crate::factory_db`]): factory matches resolve and re-validate
        // against the merged DB, user entries still override factory entries.
        let db = &crate::factory_db::merged_lens_db(db);
        // Check the resolved match against EVERY image in the group: for a
        // mixed-EXIF group the first query alone can be stale-compatible while
        // other group members match a different lens.
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        let matches_resolved = |outcome: &crate::lens_db::LensDbAutoMatchOutcomeV1| match outcome {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(o) => {
                o.candidate.entry_stable_id == resolved.candidate.entry_stable_id
                    && o.candidate.variant_stable_id == resolved.candidate.variant_stable_id
                    || o.alternatives.iter().any(|candidate| {
                        candidate.entry_stable_id == resolved.candidate.entry_stable_id
                            && candidate.variant_stable_id == resolved.candidate.variant_stable_id
                    })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(o) => {
                o.candidates.iter().any(|candidate| {
                    candidate.entry_stable_id == resolved.candidate.entry_stable_id
                        && candidate.variant_stable_id == resolved.candidate.variant_stable_id
                })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(_) => false,
        };
        // No EXIF at all (empty query list) leaves the payload-hash checks
        // below as the only staleness guard.
        for query in &queries {
            if !matches_resolved(&db.auto_match(query)?) {
                anyhow::bail!(
                    "lens DB match is no longer compatible with the current project metadata; rebuild the match preview before applying"
                );
            }
        }

        let (entry, variant) = db
            .find_variant(
                resolved.candidate.entry_stable_id.as_str(),
                resolved.candidate.variant_stable_id.as_str(),
            )
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "lens DB variant not found: {}/{}",
                    resolved.candidate.entry_stable_id,
                    resolved.candidate.variant_stable_id
                )
            })?;
        if entry.payload_hash()? != resolved.candidate.entry_payload_hash {
            anyhow::bail!(
                "lens DB entry payload changed; rebuild the match preview before applying"
            );
        }
        if variant.payload_hash()? != resolved.candidate.variant_payload_hash {
            anyhow::bail!(
                "lens DB variant payload changed; rebuild the match preview before applying"
            );
        }

        let Some(group) = self
            .lens_groups
            .iter_mut()
            .find(|group| group.id == lens_group_id)
        else {
            anyhow::bail!("lens group not found: {lens_group_id}");
        };
        crate::lens_db::apply_variant_to_lens_group(group, variant, target_image_size);
        self.lens_db_decisions.insert(
            lens_group_id.to_string(),
            crate::lens_db::LensDbProjectDecisionV1::Matched(resolved.clone()),
        );
        Ok(())
    }

    pub fn record_lens_db_no_match_for_group(
        &mut self,
        lens_group_id: &str,
        outcome: &crate::lens_db::LensDbAutoMatchOutcomeV1,
    ) -> anyhow::Result<()> {
        if !self
            .lens_groups
            .iter()
            .any(|group| group.id == lens_group_id)
        {
            anyhow::bail!("lens group not found: {lens_group_id}");
        }
        let decision = match outcome {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(_) => {
                anyhow::bail!(
                    "use apply_lens_db_match_to_group() to persist an accepted lens DB match"
                )
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(ambiguous) => {
                crate::lens_db::LensDbProjectDecisionV1::NoMatch(crate::lens_db::LensDbNoMatchV1 {
                    query: ambiguous.query.clone(),
                    reason: crate::lens_db::LensDbNoMatchReasonV1::Ambiguous,
                    guidance: ambiguous.guidance.clone(),
                })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(no_match) => {
                crate::lens_db::LensDbProjectDecisionV1::NoMatch(no_match.clone())
            }
        };
        self.lens_db_decisions
            .insert(lens_group_id.to_string(), decision);
        Ok(())
    }

    pub fn clear_lens_db_decision(&mut self, lens_group_id: &str) -> bool {
        self.lens_db_decisions.remove(lens_group_id).is_some()
    }
}

fn lens_db_query_specificity(query: &crate::lens_db::LensDbMatchQueryV1) -> (u8, u8, u8, u8, u8) {
    (
        query.lens_model.is_some() as u8,
        query.camera_model.is_some() as u8,
        query.camera_make.is_some() as u8,
        query.focal_length_mm.is_some() as u8,
        query.orientation.is_some() as u8,
    )
}
