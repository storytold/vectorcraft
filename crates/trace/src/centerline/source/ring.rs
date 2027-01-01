//! Source-supported corners of closed medial skeleton rings.

use super::{Geometry, Ink, Patch, Sample, corner, index_at};

struct PeriodicRun {
    samples: Vec<Sample>,
    lengths: Vec<f64>,
    padding: usize,
}

fn periodic_run(ink: &mut Ink<'_, impl FnMut() -> bool>, original: &[Sample]) -> Result<Option<PeriodicRun>, crate::TraceError> {
    let n = original.len();
    let mut radius: f64 = 0.0;
    for (i, sample) in original.iter().enumerate() {
        if i.is_multiple_of(256) {
            ink.checkpoint()?;
        }
        radius = radius.max(sample.diameter * 0.5);
    }
    if radius < 3.0 {
        return Ok(None);
    }
    // Pixel-scale skeleton spacing bounds the padding needed by the 2.5-radius probes. A
    // complete extra cycle at either side also suffices when the ring itself is shorter.
    let padding = ((6.0 * radius + 8.0).ceil() as usize).min(n);
    let count = n + 2 * padding;
    let mut samples: Vec<Sample> = Vec::with_capacity(count);
    let mut lengths = Vec::with_capacity(count);
    let mut length = 0.0;
    for i in 0..count {
        if i.is_multiple_of(256) {
            ink.checkpoint()?;
        }
        let sample = original[(i + n - padding) % n];
        if let Some(previous) = samples.last() {
            length += sample.p.distance(previous.p);
        }
        samples.push(sample);
        lengths.push(length);
    }
    Ok(Some(PeriodicRun { samples, lengths, padding }))
}

fn ring_patches(ink: &mut Ink<'_, impl FnMut() -> bool>, run: &PeriodicRun, count: usize) -> Result<Vec<Patch>, crate::TraceError> {
    let (mut i, mut start) = (run.padding, 0);
    let mut patches = vec![];
    while i < run.padding + count {
        ink.checkpoint()?;
        let next = run.lengths[i] + (run.samples[i].diameter * 0.16).max(2.0);
        if let Some(patch) = corner(ink, &run.samples, &run.lengths, i, start..run.samples.len()) {
            start = patch.last + 1;
            patches.push(patch);
        }
        i = index_at(&run.lengths, next).max(start).max(i + 1);
    }
    ink.checkpoint()?;
    Ok(patches)
}

pub(super) fn recover(ink: &mut Ink<'_, impl FnMut() -> bool>, mut geometry: Geometry) -> Result<Geometry, crate::TraceError> {
    let original = &geometry.samples;
    let n = original.len();
    if n < 3 {
        return Ok(geometry);
    }
    let Some(run) = periodic_run(ink, original)? else { return Ok(geometry) };
    let mut patches = ring_patches(ink, &run, n)?;
    if patches.is_empty() {
        return Ok(geometry);
    }
    // A corner straddling the old seam can be recognized at both periodic copies.
    if patches.len() > 1 {
        let (first, last) = (&patches[0], &patches[patches.len() - 1]);
        if last.last >= first.first + n && last.points[1].p.distance(first.points[1].p) <= 1.5 {
            patches.pop();
        }
    }
    let origin = patches[0].first;
    let end = origin + n;
    if patches.last().is_some_and(|patch| patch.last >= end) {
        return Err(crate::TraceError::Decode("closed source corners need longer separated straight runs at this tolerance".into()));
    }
    // Cut before a pinned corner and preserve the original cyclic order. Periodic indexing
    // supplies the rest of one cycle even when that corner is far from the old seam.
    let sample_at = |i: usize| original[(i + n - run.padding) % n];
    let mut corrected = Vec::with_capacity(n);
    let mut straight = vec![];
    let mut at = origin;
    for patch in patches {
        ink.checkpoint()?;
        for i in at..patch.first {
            if i.is_multiple_of(256) {
                ink.checkpoint()?;
            }
            corrected.push(sample_at(i));
        }
        let first = corrected.len();
        straight.resize(first, false);
        straight.resize(first + patch.points.len() - 1, true);
        corrected.extend(patch.points);
        at = patch.last + 1;
    }
    for i in at..end {
        if i.is_multiple_of(256) {
            ink.checkpoint()?;
        }
        corrected.push(sample_at(i));
    }
    geometry.samples = corrected;
    geometry.straight = straight;
    geometry.sharp_corner = true;
    Ok(geometry)
}

/// Reconstructed corners no longer contain the medial bend's inflated disc radii. Weight the
/// corrected diameters by distance, including the closing edge, as for recovered open branches.
pub(super) fn width(ink: &mut Ink<'_, impl FnMut() -> bool>, samples: &[Sample], fallback: f64) -> Result<f64, crate::TraceError> {
    let (mut integral, mut length) = (0.0, 0.0);
    for (i, pair) in samples.windows(2).enumerate() {
        if i.is_multiple_of(256) {
            ink.checkpoint()?;
        }
        let step = pair[0].p.distance(pair[1].p);
        integral += step * (pair[0].diameter + pair[1].diameter) * 0.5;
        length += step;
    }
    Ok(if length > 0.0 { integral / length } else { fallback })
}
