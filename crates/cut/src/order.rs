//! The order paths are cut in: inner paths first, then the nearest path next.

use std::collections::BTreeSet;

use craft_plotter::Path;
use craft_plotter::hpgl::write::nest;

/// The most work finding which paths lie inside others may take: one for each box or point
/// compared ([`nest::outer`]).
const NEST_WORK: u64 = if cfg!(test) { 2_000_000 } else { 200_000_000 };
/// The most work picking the nearest next path may take: one for each path weighed.
const PICK_WORK: u64 = if cfg!(test) { 20_000 } else { 200_000_000 };
/// Units per millimeter that paths are compared in, for finding which lie inside others.
const UNITS_PER_MM: f64 = 1000.0;

/// The warning when finding which paths lie inside others ran out of work.
pub(crate) const UNNESTED: &str = "the job has too many paths to find which lie inside others: they are cut in the order they come";
/// The warning when picking the nearest next path ran out of work.
pub(crate) const UNSORTED: &str =
    "the job has too many paths to cut the nearest one next throughout: the rest are cut in the order they come, each after the paths inside it";

/// `paths` (media mm) in the order a blade cuts them, and a warning when the order was found only
/// in part. A path is cut only after every path that lies inside it ([`nest::outer`]: a letter's
/// counter before the letter, a hole before the part). Of the paths free to cut, the next is the
/// one that starts nearest where the blade stopped, beginning at `start` in media mm; an open path
/// may be cut from its other end, and a closed path starts at its own first point. Ties go to the
/// path that came first. Past the work limit the paths keep the order they came in, each still
/// after the paths inside it when that was found.
pub fn order(paths: Vec<Path>, start: (f64, f64)) -> (Vec<Path>, Option<&'static str>) {
    order_directions(paths, start, &[])
}

/// As `order`, but keeps a fitting direction when only one direction of an open path fits.
/// If neither fits, the final job validation still rejects the cut.
pub(crate) fn order_fitting(paths: Vec<Path>, start: (f64, f64), fits: impl Fn(&Path) -> bool) -> (Vec<Path>, Option<&'static str>) {
    // Evaluate geometry once per direction, rather than during every nearest-path comparison.
    let direction: Vec<Option<bool>> = paths
        .iter()
        .map(|p| {
            if p.first() == p.last() {
                return None;
            }
            let forward = fits(p);
            let reversed = p.iter().rev().copied().collect();
            let backward = fits(&reversed);
            if forward == backward { None } else { Some(backward) }
        })
        .collect();
    order_directions(paths, start, &direction)
}

struct FeedDirection {
    path: usize,
    reversed: bool,
    top: f64,
    bottom: f64,
}

/// Directions that fit when device rounding depends on the bottom of the whole job. `span`
/// returns the top and bottom when a direction passes the other limits. At a fixed bottom, moving
/// the top down cannot make `fits` fail.
pub(crate) fn fitting_feed_directions(
    paths: &[Path],
    span: impl Fn(&Path) -> Option<(f64, f64)>,
    fits: impl Fn(f64, f64) -> bool,
) -> Option<Vec<Option<bool>>> {
    let mut choices = Vec::new();
    let mut path_count = 0;
    for (index, path) in paths.iter().enumerate().filter(|(_, path)| path.len() >= 2) {
        let before = choices.len();
        let mut add = |candidate: &Path, reversed| {
            if let Some((top, bottom)) = span(candidate) {
                choices.push(FeedDirection { path: index, reversed, top, bottom });
            }
        };
        add(path, false);
        if path.first() != path.last() {
            add(&path.iter().rev().copied().collect(), true);
        }
        if choices.len() == before {
            return None;
        }
        path_count += 1;
    }

    // Sweep possible job bottoms. Among the directions available so far for each path, keep the
    // one with the lowest top. The highest of those tops is the best the whole job can do.
    choices.sort_unstable_by(|a, b| a.top.total_cmp(&b.top));
    let mut by_bottom: Vec<_> = (0..choices.len()).collect();
    by_bottom.sort_unstable_by(|&a, &b| choices[a].bottom.total_cmp(&choices[b].bottom));
    let mut best = vec![None; paths.len()];
    let mut tops = BTreeSet::new();
    for group in by_bottom.chunk_by(|&a, &b| choices[a].bottom == choices[b].bottom) {
        let bottom = choices[*group.first()?].bottom;
        for &index in group {
            let slot = &mut best[choices[index].path];
            if slot.is_none_or(|current| current < index) {
                if let Some(previous) = slot.replace(index) {
                    tops.remove(&previous);
                }
                tops.insert(index);
            }
        }
        if tops.len() != path_count || !fits(choices[*tops.first()?].top, bottom) {
            continue;
        }
        // At least one permitted direction must reach this bottom, so the writer uses it too.
        let Some(anchor) = group.iter().map(|&index| &choices[index]).find(|choice| fits(choice.top, bottom)) else { continue };
        let mut allowed = vec![[false; 2]; paths.len()];
        for choice in choices.iter().filter(|choice| choice.bottom <= bottom && fits(choice.top, bottom)) {
            allowed[choice.path][usize::from(choice.reversed)] = true;
        }
        let mut directions: Vec<_> = allowed.into_iter().map(|[forward, backward]| (forward != backward).then_some(backward)).collect();
        directions[anchor.path] = Some(anchor.reversed);
        return Some(directions);
    }
    None
}

pub(crate) fn order_directions(paths: Vec<Path>, start: (f64, f64), direction: &[Option<bool>]) -> (Vec<Path>, Option<&'static str>) {
    let n = paths.len();
    let units: Vec<Vec<(i64, i64)>> = paths.iter().map(|p| p.iter().map(|&(x, y)| (unit(x), unit(y))).collect()).collect();
    let boxes: Vec<[i64; 4]> = units.iter().map(|p| nest::bounds(p)).collect();
    let mut work = NEST_WORK;
    let (outer, mut warning) = match nest::outer(&units, &boxes, &mut work) {
        Some(outer) => (outer, None),
        None => (vec![vec![]; n], Some(UNNESTED)),
    };
    let mut work = PICK_WORK;
    // How many paths inside each are still to cut.
    let mut waiting = vec![0usize; n];
    for &r in outer.iter().flatten() {
        if let Some(w) = waiting.get_mut(r) {
            *w += 1;
        }
    }
    let mut ready: BTreeSet<usize> = (0..n).filter(|&i| waiting.get(i) == Some(&0)).collect();
    let mut paths: Vec<Option<Path>> = paths.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(n);
    let mut at = start;
    while !ready.is_empty() {
        let nearest = if warning.is_some() || work < ready.len() as u64 {
            if warning.is_none() {
                warning = Some(UNSORTED);
            }
            ready.first().map(|&i| (i, direction.get(i).copied().flatten().unwrap_or(false)))
        } else {
            work -= ready.len() as u64;
            ready
                .iter()
                .filter_map(|&i| paths.get(i)?.as_ref().map(|p| (i, p)))
                .filter_map(|(i, p)| {
                    let (first, last) = (*p.first()?, *p.last()?);
                    let from_end = direction.get(i).copied().flatten().unwrap_or_else(|| first != last && dist2(at, last) < dist2(at, first));
                    Some((dist2(at, if from_end { last } else { first }), i, from_end))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                .map(|(_, i, from_end)| (i, from_end))
        };
        let Some((i, from_end)) = nearest else { break };
        ready.remove(&i);
        let Some(mut path) = paths.get_mut(i).and_then(Option::take) else { continue };
        if from_end {
            path.reverse();
        }
        at = path.last().copied().unwrap_or(at);
        out.push(path);
        for &r in outer.get(i).into_iter().flatten() {
            if let Some(w) = waiting.get_mut(r) {
                *w = w.saturating_sub(1);
                if *w == 0 {
                    ready.insert(r);
                }
            }
        }
    }
    // Every path is cut, also one the rules above never freed.
    out.extend(paths.into_iter().flatten());
    (out, warning)
}

fn unit(mm: f64) -> i64 {
    (mm * UNITS_PER_MM).round() as i64
}

fn dist2(a: (f64, f64), b: (f64, f64)) -> f64 {
    (b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)
}
