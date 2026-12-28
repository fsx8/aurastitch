//! Detect weakly connected capture passes in a solved panorama. A pause by
//! itself is common even in a single continuous sweep.

use chrono::{DateTime, NaiveDateTime};
use panobella_core::{observations, types::StitchMode};
use panobella_project::PanobellaProjectV1;
use std::collections::BTreeMap;

const MIN_PAUSE_S: i64 = 8;
const MIN_WITHIN_PASS_MATCHES: usize = 16;
const MAX_BRIDGE_PAIRS: usize = 2;

pub(super) fn for_auto_deghost(project: &PanobellaProjectV1) -> Option<Vec<u16>> {
    if project.photometric.deghost != "auto"
        || project.stitch_mode != StitchMode::Panorama
        || project.stereo.as_ref().is_some_and(|stereo| stereo.enabled)
        || project.rig.is_some()
        || project
            .images
            .iter()
            .any(|image| image.viewpoint_correction || !image.enabled)
    {
        return None;
    }
    let control_points = project.control_points.as_ref()?;
    let times: Vec<_> = project
        .images
        .iter()
        .map(|image| {
            let time = image
                .exif
                .as_ref()
                .and_then(|exif| exif.capture_time.as_deref())
                .or_else(|| image.source_metadata.as_ref()?.capture_time.as_deref())?;
            DateTime::parse_from_rfc3339(time)
                .map(|dt| dt.timestamp())
                .or_else(|_| {
                    NaiveDateTime::parse_from_str(time, "%Y:%m:%d %H:%M:%S")
                        .map(|dt| dt.and_utc().timestamp())
                })
                .ok()
        })
        .collect::<Option<_>>()?;
    let (order, boundaries) = time_blocks(&times)?;
    let tracks = observations::build_manual_tracks_from_control_points(
        control_points,
        observations::BuildTracksOptions {
            image_id_map: Some(super::image_id_map_from_project(project)),
            ..Default::default()
        },
    );
    let positions: BTreeMap<_, _> = order
        .iter()
        .enumerate()
        .map(|(position, &index)| (project.images[index].id, position))
        .collect();
    let mut support = BTreeMap::new();
    for track in tracks.tracks {
        for (index, a) in track.iter().enumerate().filter(|(_, point)| point.enabled) {
            for b in track[index + 1..].iter().filter(|point| point.enabled) {
                if let (Some(&a), Some(&b)) =
                    (positions.get(&a.image_idx), positions.get(&b.image_idx))
                {
                    *support.entry((a.min(b), a.max(b))).or_insert(0) += 1;
                }
            }
        }
    }
    supported_passes(&order, &boundaries, &support)
}

fn time_blocks(times: &[i64]) -> Option<(Vec<usize>, Vec<usize>)> {
    if times.len() < 4 || times.len() >= u16::MAX as usize {
        return None;
    }
    let mut order: Vec<_> = (0..times.len()).collect();
    order.sort_by_key(|&index| (times[index], index));
    let gaps: Vec<_> = order
        .windows(2)
        .map(|w| times[w[1]] - times[w[0]])
        .collect();
    let mut cadence = gaps.clone();
    cadence.sort_unstable();
    let median = cadence[(cadence.len() - 1) / 2];
    let pause = MIN_PAUSE_S.max(3 * median);
    let mut boundaries = vec![0];
    boundaries.extend(
        gaps.iter()
            .enumerate()
            .filter_map(|(index, &gap)| (gap >= pause).then_some(index + 1)),
    );
    if boundaries.len() < 2 {
        return None;
    }
    boundaries.push(times.len());
    Some((order, boundaries))
}

fn supported_passes(
    order: &[usize],
    boundaries: &[usize],
    support: &BTreeMap<(usize, usize), usize>,
) -> Option<Vec<u16>> {
    let strongest_within = |start, end| {
        support
            .iter()
            .filter_map(|(&(a, b), &count)| (a >= start && b < end).then_some(count))
            .max()
            .unwrap_or(0)
    };
    let mut passes = vec![0; order.len()];
    let mut start = 0;
    let mut pass = 0;
    for window in boundaries.windows(3) {
        let [left, cut, right] = [window[0], window[1], window[2]];
        let within = strongest_within(left, cut).min(strongest_within(cut, right));
        if within < MIN_WITHIN_PASS_MATCHES {
            continue;
        }
        let bridges: Vec<_> = support
            .iter()
            .filter_map(|(&(a, b), &count)| (a < cut && b >= cut).then_some(count))
            .collect();
        // Several weak pairs still carry real overlap across a pause. Treat
        // only a sparse bridge as evidence of distinct viewpoints.
        if bridges.is_empty()
            || bridges.len() > MAX_BRIDGE_PAIRS
            || bridges.iter().any(|&count| count >= within.div_ceil(2))
        {
            continue;
        }
        for &index in &order[start..cut] {
            passes[index] = pass;
        }
        pass += 1;
        start = cut;
    }
    for &index in &order[start..] {
        passes[index] = pass;
    }
    (pass > 0).then_some(passes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_requires_strong_internal_support_and_a_weak_bridge() {
        let (order, bounds) = time_blocks(&[18, 2, 15, 0, 4, 16]).unwrap();
        let mut matches = BTreeMap::from([((0, 1), 40), ((1, 2), 30), ((3, 4), 31), ((4, 5), 24)]);
        assert_eq!(supported_passes(&order, &bounds, &matches), None);
        matches.insert((2, 3), 8);
        assert_eq!(
            supported_passes(&order, &bounds, &matches),
            Some(vec![1, 0, 1, 0, 0, 1])
        );
        matches.extend([((1, 3), 8), ((2, 4), 8)]);
        assert_eq!(supported_passes(&order, &bounds, &matches), None);
        matches.remove(&(2, 4));
        matches.insert((2, 3), 20);
        assert_eq!(supported_passes(&order, &bounds, &matches), None);
        assert!(time_blocks(&[0, 3, 7, 11, 17, 22]).is_none());
    }
}
