//! The parameters of custom shapes, and the live shapes they make.

use std::ops::RangeInclusive;

use craft_geom::shapes;
use serde_json::Value;
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::{bad, number_or, str_param};
use vectorcraft_tools::addons::box3d::CustomShape;

/// The sides of a polygon and the points of a star: whole numbers in this range.
const COUNTS: RangeInclusive<u32> = 3..=1000;
/// `rounded` and `randomized` of a polygon or star.
pub const ROUNDING: RangeInclusive<f64> = -10.0..=10.0;
/// A star's inner radius as a fraction of its outer radius.
pub const SPOKE_RATIO: RangeInclusive<f64> = 0.01..=1.0;
/// A spiral's `turns`.
pub const TURNS: RangeInclusive<f64> = 0.01..=1024.0;
/// A spiral's `divergence`.
pub const DIVERGENCE: RangeInclusive<f64> = 0.0..=1000.0;
/// A spiral's `innerRadius`, as a fraction of its radius.
pub const INNER_RADIUS: RangeInclusive<f64> = 0.0..=0.999;
/// The `arcMode` names; `slice` and `open` are also read as `pie` and `arc`.
const ARC_MODES: [&str; 4] = ["whole", "pie", "chord", "arc"];

/// The number `p` gives for `key`, or `default` when `p` leaves it out. A number
/// outside `range` is an error that names `key` and the range.
pub fn ranged(p: &Value, key: &str, default: f64, range: &RangeInclusive<f64>, cmd: &str) -> Result<f64> {
    let x = number_or(p, key, default, cmd)?;
    if !range.contains(&x) {
        let (min, max) = (range.start(), range.end());
        return Err(bad(cmd, format!("`{key}` must be between {min} and {max} (got {x})")));
    }
    Ok(x)
}

/// The number of sides or points `p` gives for `key`, or `default` when `p` leaves it out.
/// A fraction or a number outside [`COUNTS`] is an error.
pub fn count(p: &Value, key: &str, default: u32, cmd: &str) -> Result<u32> {
    count_from(p, key, default, *COUNTS.start(), cmd)
}

fn count_from(p: &Value, key: &str, default: u32, min: u32, cmd: &str) -> Result<u32> {
    let x = number_or(p, key, f64::from(default), cmd)?;
    let max = *COUNTS.end();
    if x.fract() != 0.0 || !(f64::from(min)..=f64::from(max)).contains(&x) {
        return Err(bad(cmd, format!("`{key}` must be a whole number between {min} and {max} (got {x})")));
    }
    Ok(x as u32)
}

/// The size `p` gives for `key`, or `default` when `p` leaves it out.
pub fn size_or(p: &Value, key: &str, default: f64, cmd: &str) -> Result<f64> {
    not_negative(number_or(p, key, default, cmd)?, key, cmd)
}

/// `x`, the value of `key`, when it is not below 0; else command `cmd`'s refusal.
pub fn not_negative(x: f64, key: &str, cmd: &str) -> Result<f64> {
    if x < 0.0 {
        return Err(bad(cmd, format!("`{key}` must be a number not below 0")));
    }
    Ok(x)
}

/// The four corner radii `p` gives as `radii` ([tl, tr, br, bl]), or `None` when `p` leaves it out.
/// Anything but four numbers that are not negative is an error.
pub fn radii_param(p: &Value, cmd: &str) -> Result<Option<[f64; 4]>> {
    let key = "radii";
    match vectorcraft_engine_base::params::given(p, key) {
        None => Ok(None),
        Some(v) => {
            let four = v.as_array().filter(|a| a.len() == 4).and_then(|a| {
                let mut out = [0.0; 4];
                for (slot, item) in out.iter_mut().zip(a) {
                    *slot = item.as_f64().filter(|r| *r >= 0.0)?;
                }
                Some(out)
            });
            four.map(Some).ok_or_else(|| bad(cmd, format!("`{key}` must be four numbers not below 0: [tl, tr, br, bl]")))
        }
    }
}

/// Which of a rectangle's corners ([tl, tr, br, bl]) `p` lists as `corners`, or `None` when `p`
/// leaves it out. Anything but a list of whole numbers from 0 to 3 is an error.
fn corners_param(p: &Value, cmd: &str) -> Result<Option<[bool; 4]>> {
    let Some(v) = vectorcraft_engine_base::params::given(p, "corners") else { return Ok(None) };
    let picked = v.as_array().and_then(|list| {
        let mut picked = [false; 4];
        for k in list {
            *picked.get_mut(usize::try_from(k.as_u64()?).ok()?)? = true;
        }
        Some(picked)
    });
    picked.map(Some).ok_or_else(|| bad(cmd, format!("`corners` must list corners from 0 to 3 (tl, tr, br, bl), not {v}")))
}

/// The mode `p` gives as `arcMode`, or `None` when `p` leaves it out. Any other
/// value than one of [`ARC_MODES`] (or `slice` or `open`) is an error.
pub fn arc_mode(p: &Value, cmd: &str) -> Result<Option<shapes::EllipseMode>> {
    let key = "arcMode";
    match vectorcraft_engine_base::params::given(p, key) {
        None => Ok(None),
        Some(v) => v.as_str().and_then(parse_mode).map(Some).ok_or_else(|| bad(cmd, format!("`{key}` must be one of {}", ARC_MODES.join(", ")))),
    }
}

/// Checks the ranges of the given values. The command checks whether each shape can take two sides.
pub fn check_configure(p: &Value, c: &str) -> Result<()> {
    size_or(p, "radius", 0.0, c)?;
    let radii = radii_param(p, c)?;
    if corners_param(p, c)?.is_some() && (radii.is_some() || num_param(p, "radius").is_none()) {
        return Err(bad(c, "`corners` goes with `radius`, not with `radii`"));
    }
    arc_mode(p, c)?;
    check_cut_whole(p, c)?;
    count_from(p, "sides", 6, 2, c)?;
    ranged(p, "spokeRatio", 0.5, &SPOKE_RATIO, c)?;
    ranged(p, "rounded", 0.0, &ROUNDING, c)?;
    ranged(p, "randomized", 0.0, &ROUNDING, c)?;
    ranged(p, "turns", 3.0, &TURNS, c)?;
    ranged(p, "divergence", 1.0, &DIVERGENCE, c)?;
    ranged(p, "innerRadius", 0.0, &INNER_RADIUS, c)?;
    Ok(())
}

fn num_param(p: &Value, k: &str) -> Option<f64> {
    p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite())
}

fn check_cut_whole(p: &Value, c: &str) -> Result<()> {
    let Some(cut) = p.get("cutWhole") else { return Ok(()) };
    if !cut.is_boolean() {
        return Err(bad(c, "`cutWhole` must be a boolean"));
    }
    if p.get("arcMode").is_some() || p.get("reset").is_some() {
        return Err(bad(c, "`cutWhole` cannot be used with `arcMode` or `reset`"));
    }
    if num_param(p, "startAngle").is_none() && num_param(p, "endAngle").is_none() {
        return Err(bad(c, "`cutWhole` requires `startAngle` or `endAngle`"));
    }
    Ok(())
}

fn apply_arc_params(p: &Value, pie: &mut (f64, f64), arc_mode: &mut shapes::EllipseMode) -> bool {
    let start = num_param(p, "startAngle").map(|angle| angle.rem_euclid(360.0));
    let end = num_param(p, "endAngle").map(|angle| angle.rem_euclid(360.0));
    let angles = (start.unwrap_or(pie.0), end.unwrap_or(pie.1));
    if p["cutWhole"].as_bool() == Some(true) && *arc_mode == shapes::EllipseMode::Whole {
        let span = (angles.1.rem_euclid(360.0) - angles.0.rem_euclid(360.0)).abs();
        if span.min(360.0 - span) < 1e-9 {
            return false;
        }
        *arc_mode = shapes::EllipseMode::Slice;
    }
    let mut changed = start.is_some() || end.is_some();
    *pie = angles;
    if let Some(m) = str_param(p, "arcMode").and_then(parse_mode) {
        *arc_mode = m;
        if *arc_mode == shapes::EllipseMode::Whole {
            *pie = (0.0, 360.0);
        } else if (pie.1 - pie.0).abs() < 1e-6 || ((pie.1 - pie.0).abs() - 360.0).abs() < 1e-6 {
            *pie = (0.0, 270.0);
        }
        changed = true;
    }
    changed
}

/// The corner radii `p` gives for a rectangle, as document lengths: `radii`, or `radius` for all
/// four or for its `corners`. A corner that is `None` keeps its radius.
pub fn rect_radii(p: &Value) -> Option<[Option<f64>; 4]> {
    // `check_configure` has refused radii that are not four numbers of 0 or more, and other corners.
    let c = "addon.shapes.configure";
    if let Some(radii) = radii_param(p, c).ok().flatten() {
        return Some(radii.map(Some));
    }
    let radius = num_param(p, "radius")?;
    let picked = corners_param(p, c).ok().flatten().unwrap_or([true; 4]);
    picked.contains(&true).then(|| picked.map(|corner| corner.then_some(radius)))
}

fn apply_poly_params(
    p: &Value,
    reset: bool,
    sides: &mut u32,
    spoke_ratio: &mut Option<f64>,
    star_ratio: &mut Option<f64>,
    rounded: &mut f64,
    randomized: &mut f64,
) -> bool {
    let mut changed = false;
    // Reset leaves the sides and a star's ratio as they are.
    if reset {
        *rounded = 0.0;
        *randomized = 0.0;
        changed = true;
    }
    // `check_configure` has refused values outside their ranges.
    if let Some(n_sides) = num_param(p, "sides") {
        *sides = n_sides as u32;
        changed = true;
    }
    // A star made a polygon keeps its ratio, and takes it back when it is made a star again.
    if let Some(star) = p.get("isStar").and_then(Value::as_bool) {
        if star {
            // A file can hold any kept ratio; one a star cannot have counts as none.
            let kept = star_ratio.take().filter(|r| (0.0..=1.0).contains(r));
            *spoke_ratio = Some(spoke_ratio.or(kept).unwrap_or(0.5));
        } else if let Some(sr) = spoke_ratio.take() {
            *star_ratio = Some(sr);
            if p.get("spokeRatio").is_none() {
                *sides = (*sides).max(*COUNTS.start());
            }
        }
        changed = true;
    }
    if let Some(sr) = num_param(p, "spokeRatio") {
        *spoke_ratio = Some(sr);
        changed = true;
    }
    if spoke_ratio.is_some() {
        *star_ratio = None;
    }
    if let Some(rnd) = num_param(p, "rounded") {
        *rounded = rnd;
        changed = true;
    }
    if let Some(rand) = num_param(p, "randomized") {
        *randomized = rand;
        changed = true;
    }
    changed
}

/// Gives `cs` the params `p` has for its shape, over the defaults when `reset` → whether any was given.
pub fn apply_shape_params(cs: &mut CustomShape, p: &Value, reset: bool) -> bool {
    match cs {
        CustomShape::Rectangle { radii, pie, arc_mode, .. } => {
            let mut changed = false;
            if reset {
                *radii = [0.0; 4];
                *pie = (0.0, 360.0);
                *arc_mode = shapes::EllipseMode::Whole;
                changed = true;
            }
            changed |= apply_arc_params(p, pie, arc_mode);
            if let Some((given, now)) = rect_radii(p).zip(cs.corner_lengths()) {
                cs.set_corner_lengths(std::array::from_fn(|i| given[i].unwrap_or(now[i])));
                changed = true;
            }
            changed
        }
        CustomShape::Ellipse { pie, arc_mode, .. } => {
            let mut changed = false;
            if reset {
                *pie = (0.0, 360.0);
                *arc_mode = shapes::EllipseMode::Whole;
                changed = true;
            }
            changed | apply_arc_params(p, pie, arc_mode)
        }
        CustomShape::Polygon { sides, spoke_ratio, star_ratio, rounded, randomized, pie, arc_mode, .. } => {
            if reset {
                *pie = (0.0, 360.0);
                *arc_mode = shapes::EllipseMode::Whole;
            }
            apply_poly_params(p, reset, sides, spoke_ratio, star_ratio, rounded, randomized) | apply_arc_params(p, pie, arc_mode)
        }
        CustomShape::Spiral { turns, divergence, inner_radius, .. } => {
            let mut changed = false;
            if reset {
                *turns = 3.0;
                *divergence = 1.0;
                *inner_radius = 0.0;
                changed = true;
            }
            if let Some(t) = num_param(p, "turns") {
                *turns = t;
                changed = true;
            }
            if let Some(div) = num_param(p, "divergence") {
                *divergence = div;
                changed = true;
            }
            if let Some(ir) = num_param(p, "innerRadius") {
                *inner_radius = ir;
                changed = true;
            }
            changed
        }
        CustomShape::Box3d { angle_x, angle_y, angle_z, parallel_x, parallel_y, parallel_z, .. } => {
            let mut changed = false;
            if reset {
                *angle_x = 30.0;
                *angle_y = 30.0;
                *angle_z = 0.0;
                *parallel_x = false;
                *parallel_y = true;
                *parallel_z = false;
                changed = true;
            }
            for (k, slot) in [("angleX", angle_x), ("angleY", angle_y), ("angleZ", angle_z)] {
                if let Some(v) = num_param(p, k) {
                    *slot = v;
                    changed = true;
                }
            }
            for (k, slot) in [("parallelX", parallel_x), ("parallelY", parallel_y), ("parallelZ", parallel_z)] {
                if let Some(v) = p.get(k).and_then(Value::as_bool) {
                    *slot = v;
                    changed = true;
                }
            }
            changed
        }
    }
}

fn parse_mode(m: &str) -> Option<shapes::EllipseMode> {
    match m {
        "whole" => Some(shapes::EllipseMode::Whole),
        "pie" | "slice" => Some(shapes::EllipseMode::Slice),
        "chord" => Some(shapes::EllipseMode::Chord),
        "arc" | "open" => Some(shapes::EllipseMode::Arc),
        _ => None,
    }
}
