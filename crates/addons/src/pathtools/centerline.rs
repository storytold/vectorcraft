//! The width profile of a traced centerline.

pub mod mask;
#[cfg(test)]
mod outline_tests;

use craft_geom::{Affine, PathData, Point};
use serde_json::Value;
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, LineCap, LineJoin, Node, WidthProfile};
use vectorcraft_engine_base::params::{bad, number_or, switch_or};
use vectorcraft_engine_base::{EngineError, Result};

/// The command.
pub const COMMAND: &str = "addon.pathtools.centerline";

/// The parameters that decide what is traced.
#[derive(Clone, Copy, PartialEq)]
pub struct Settings {
    /// How far the centerline may stray, in points.
    pub tolerance: f64,
    /// The shortest branch that is kept, in points.
    pub minimum: f64,
    /// Whether the strokes follow the outline's width.
    pub variable: bool,
}

impl Settings {
    /// The settings in the command's params `p`, whose `keepOriginal` is checked as well.
    pub fn of(p: &Value) -> Result<Self> {
        switch_or(p, "keepOriginal", false, COMMAND)?;
        let tolerance = number_or(p, "tolerance", 0.5, COMMAND)?;
        let minimum = number_or(p, "minimumBranchLength", 1.0, COMMAND)?;
        if !tolerance.is_finite() || !(0.01..=10.0).contains(&tolerance) || !minimum.is_finite() || !(0.0..=1e6).contains(&minimum) {
            return Err(bad(COMMAND, "invalid tolerance or minimum branch length"));
        }
        Ok(Self { tolerance, minimum, variable: switch_or(p, "variableWidth", false, COMMAND)? })
    }
}

/// The error of a trace that ended early.
pub fn trace_error(error: vectorcraft_trace::TraceError) -> EngineError {
    match error {
        vectorcraft_trace::TraceError::Cancelled => EngineError::Cancelled,
        error => bad(COMMAND, error.to_string()),
    }
}

/// The strokes of one shape. `outline` is the mask the lines came from and its width, for strokes
/// whose width follows the shape's outline.
pub fn prepare_strokes(
    lines: Vec<vectorcraft_trace::CenterlineBranch>,
    node: &Node,
    paint: Paint,
    origin: Point,
    step: f64,
    outline: Option<(&[bool], usize)>,
) -> Result<Vec<(PathData, Appearance)>> {
    if lines.is_empty() {
        return Err(bad(COMMAND, "shape has no centerline at this tolerance"));
    }
    let mut paths = Vec::with_capacity(lines.len());
    for line in lines {
        vectorcraft_doc::cancel::check()?;
        if outline.is_some() && line.path.subpaths.iter().any(|sub| sub.closed) {
            return Err(bad(COMMAND, "variable width is not supported for closed centerline rings; turn variableWidth off"));
        }
        if line.square_ends[0] != line.square_ends[1] {
            if !matches!(paint, Paint::Solid { .. })
                || node.opacity != 1.0
                || node.appearance.fill().is_some_and(|fill| !fill.visible || fill.opacity != 1.0)
            {
                return Err(bad(COMMAND, "mixed centerline caps require a visible, opaque solid fill"));
            }
            let pieces = line
                .split_mixed(vectorcraft_doc::cancel::is_cancelled)
                .map_err(trace_error)?
                .ok_or_else(|| bad(COMMAND, "mixed centerline caps require a straight, constant-width interior seam"))?;
            paths.extend(pieces);
        } else {
            paths.push(line);
        }
    }
    if let Some((mask, width)) = outline {
        vectorcraft_trace::follow_outline(&mut paths, mask, width, vectorcraft_doc::cancel::is_cancelled).map_err(trace_error)?;
    }
    let mut strokes = Vec::with_capacity(paths.len());
    for mut line in paths {
        vectorcraft_doc::cancel::check()?;
        let profile = match outline {
            Some(_) => Some(sparse_profile(&line.sides, PROFILE_PIXELS / (line.width * 0.5))?),
            None => {
                line.seat_ends_for_uniform_width();
                None
            }
        };
        line.path.transform(Affine::translate((origin.x, origin.y)) * Affine::scale(step));
        let mut appearance = Appearance::basic(Paint::None, paint.clone(), line.width * step);
        if let Some(stroke) = appearance.stroke_mut() {
            stroke.cap = if line.square_ends[0] { LineCap::Square } else { LineCap::Round };
            if line.sharp_corner {
                stroke.join = LineJoin::Miter;
                // Reconstruction accepts turns whose miter ratio is below two.
                stroke.miter_limit = 2.0;
            } else {
                stroke.join = LineJoin::Round;
            }
            stroke.profile = profile;
        }
        strokes.push((line.path, appearance));
    }
    Ok(strokes)
}

/// How far, in mask pixels, a side of a written profile may stray from the measured outline. A
/// pixel is half the tolerance. A slanted outline is measured on a staircase one pixel high.
const PROFILE_PIXELS: f64 = 1.0;

/// The rounds in which each span of a profile gains one point. A profile still unfinished then has
/// every span halved as well, which ends it in as many rounds as the measurements can be halved.
const GREEDY_PROFILE_ROUNDS: usize = 64;

/// Few enough of the measured `sides` to edit, whose smooth profile is within [`profile_slack`] of
/// them all. Points are added where the profile strays farthest, one between each pair of points a round.
pub fn sparse_profile(sides: &[(f64, f64, f64)], slack: f64) -> Result<WidthProfile> {
    sparse_profile_with_rounds(sides, slack).map(|(profile, _)| profile)
}

fn profile_error(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// How far a profile may stray where the wider side is `wider`: `slack`, and less where a stroke
/// that far off would lose its width.
fn profile_slack(slack: f64, wider: f64) -> f64 {
    slack.min(0.5 * wider)
}

/// The measurements every profile keeps: the ends and both sides of each step.
fn profile_pins(sides: &[(f64, f64, f64)], slack: f64) -> Vec<bool> {
    let mut kept = vec![false; sides.len()];
    if let Some(first) = kept.first_mut() {
        *first = true;
    }
    if let Some(last) = kept.last_mut() {
        *last = true;
    }
    // Two measurements at one position are a step, which only both of them can make.
    for (i, pair) in sides.windows(2).enumerate() {
        let [(t, left, right), (u, next_left, next_right)] = pair else { continue };
        let wider = left.max(*right).max(*next_left).max(*next_right);
        if t == u
            && profile_error((*left, *right), (*next_left, *next_right)) > profile_slack(slack, wider)
            && let Some([first, second]) = kept.get_mut(i..i + 2)
        {
            *first = true;
            *second = true;
        }
    }
    kept
}

/// [`sparse_profile`] with the number of passes over `sides` it took.
fn sparse_profile_with_rounds(sides: &[(f64, f64, f64)], slack: f64) -> Result<(WidthProfile, usize)> {
    let mut kept = profile_pins(sides, slack);
    let mut rounds = 0;
    loop {
        rounds += 1;
        let points: Vec<_> = sides.iter().zip(&kept).filter(|(_, keep)| **keep).map(|(&p, _)| p).collect();
        let mut worst: Option<(f64, usize)> = None;
        let mut previous = 0;
        let mut midpoints = vec![];
        let mut added = vec![];
        for (i, &(t, left, right)) in sides.iter().enumerate() {
            if i.is_multiple_of(64) {
                vectorcraft_doc::cancel::check()?;
            }
            if kept.get(i) == Some(&true) {
                added.extend(worst.take().map(|(_, at)| at));
                if rounds > GREEDY_PROFILE_ROUNDS && i - previous > 1 {
                    midpoints.push(previous + (i - previous) / 2);
                }
                previous = i;
            } else {
                let stray = profile_error(WidthProfile::at_points(&points, t), (left, right));
                if stray > profile_slack(slack, left.max(right)) && worst.is_none_or(|(most, _)| stray > most) {
                    worst = Some((stray, i));
                }
            }
        }
        if added.is_empty() {
            return Ok((WidthProfile { points }, rounds));
        }
        // A new point changes the slopes of the spans beside it, so a finished span is halved too.
        for i in added.into_iter().chain(midpoints) {
            if let Some(keep) = kept.get_mut(i) {
                *keep = true;
            }
        }
    }
}
