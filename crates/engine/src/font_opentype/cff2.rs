//! CFF2 variable export using the authored cubic outlines and the same design axes as TrueType.

use super::{AdvanceVariations, Letters, Plan, WIDTH, normalized_weight, shear};
use craft_font_cff2::{AxisRegion, CubicCommand, Glyph, GlyphVariation};
use craft_geom::{Affine, BezPath, PathEl, Rect, Shape};
use std::collections::BTreeMap;
use write_fonts::{
    FontBuilder,
    tables::variations::RegionAxisCoordinates,
    types::{F2Dot14, Tag},
};

const WIDTH_AXIS: u8 = 1;
const SLANT_AXIS: u8 = 2;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Verb {
    Move,
    Line,
    Curve,
}

struct Design {
    verbs: Vec<Verb>,
    points: Vec<i32>,
    // Advance, left side bearing, right side bearing.
    metrics: [i32; 3],
}

impl Design {
    fn commands(&self) -> Result<Vec<CubicCommand>, String> {
        let mut points = self.points.iter().map(|&value| i16::try_from(value).map_err(|_| "A CFF2 coordinate is out of range.".to_owned()));
        self.verbs
            .iter()
            .map(|verb| {
                let mut next = || points.next().ok_or("Missing CFF2 outline point.")?;
                Ok(match verb {
                    Verb::Move => CubicCommand::Move([next()?, next()?]),
                    Verb::Line => CubicCommand::Line([next()?, next()?]),
                    Verb::Curve => CubicCommand::Curve([next()?, next()?, next()?, next()?, next()?, next()?]),
                })
            })
            .collect()
    }

    fn combine(terms: &[(&Self, i32)]) -> Result<Self, String> {
        let first = terms.first().ok_or("Missing CFF2 variation design.")?.0;
        let mut points = vec![0; first.points.len()];
        let mut metrics = [0; 3];
        for (design, factor) in terms {
            if first.verbs != design.verbs {
                return Err("Use matching contour counts, point order and cubic curve types for OTF weight masters.".into());
            }
            for (point, delta) in points.iter_mut().zip(&design.points) {
                *point += delta * factor;
            }
            for (metric, delta) in metrics.iter_mut().zip(design.metrics) {
                *metric += delta * factor;
            }
        }
        Ok(Self { verbs: first.verbs.clone(), points, metrics })
    }
}

fn design(path: &BezPath, advance: u16, combination: u8) -> Result<Design, String> {
    let narrow = combination & WIDTH_AXIS != 0;
    let width = if narrow { 1. + WIDTH } else { 1. };
    let slant = if combination & SLANT_AXIS != 0 { shear() } else { 0. };
    let advance = (f64::from(advance) * width).round() as i32;
    if path.is_empty() {
        return Ok(Design { verbs: Vec::new(), points: Vec::new(), metrics: [advance, 0, advance] });
    }
    let transformed = Affine::new([width, 0., slant, 1., 0., 0.]) * path;
    let (outline, bounds) = if combination != 0 {
        crate::font_formats::transformed_cubic_outline_and_bounds(path, &transformed)?
    } else {
        crate::font_formats::cubic_outline_and_bounds(&transformed)?
    };
    let mut verbs = Vec::new();
    let mut points = Vec::new();
    for element in outline.iter() {
        let mut point = |p: craft_geom::Point| points.extend([p.x as i32, p.y as i32]);
        match element {
            PathEl::MoveTo(p) => {
                verbs.push(Verb::Move);
                point(p);
            }
            PathEl::LineTo(p) => {
                verbs.push(Verb::Line);
                point(p);
            }
            PathEl::CurveTo(a, b, p) => {
                verbs.push(Verb::Curve);
                point(a);
                point(b);
                point(p);
            }
            PathEl::ClosePath => {}
            PathEl::QuadTo(_, _) => return Err("Expected a cubic glyph outline.".into()),
        }
    }
    Ok(Design { verbs, points, metrics: [advance, i32::from(bounds.x_min), advance - i32::from(bounds.x_max)] })
}

fn designs(path: &BezPath, advance: u16, enabled: u8) -> Result<BTreeMap<u8, Design>, String> {
    (0..=enabled)
        .filter(|combination| combination & enabled == *combination)
        .map(|combination| Ok((combination, design(path, advance, combination)?)))
        .collect()
}

fn authored_outline(path: &BezPath, bearing_offset: i32) -> Result<BezPath, String> {
    let (outline, _) = crate::font_formats::positioned_cubic_outline(path, bearing_offset)?;
    crate::font_formats::check_cubic_topology(path, &outline)?;
    for (source, rounded) in path.subpaths().zip(outline.subpaths()) {
        if rounded.area() == 0.
            && crate::font_design::has_fill(&BezPath::from_vec(source.to_vec()))?
            && !crate::font_design::has_fill(&BezPath::from_vec(rounded.to_vec()))?
        {
            return Err("A variable OTF contour cannot preserve its fill on the font grid.".into());
        }
    }
    Ok(outline)
}

fn weight_region(start: F2Dot14, peak: F2Dot14, end: F2Dot14) -> AxisRegion {
    AxisRegion { start: start.to_bits(), peak: peak.to_bits(), end: end.to_bits() }
}

fn region(plan: &Plan, weight: Option<AxisRegion>, combination: u8) -> Vec<AxisRegion> {
    let zero = AxisRegion { start: 0, peak: 0, end: 0 };
    let negative = AxisRegion { start: -16384, peak: -16384, end: 0 };
    let mut axes = Vec::new();
    if !plan.masters.is_empty() {
        axes.push(weight.unwrap_or(zero));
    }
    if plan.width_axis {
        axes.push(if combination & WIDTH_AXIS != 0 { negative } else { zero });
    }
    if plan.slant_axis {
        axes.push(if combination & SLANT_AXIS != 0 { negative } else { zero });
    }
    axes
}

#[derive(Default)]
struct Regions {
    keys: BTreeMap<Vec<AxisRegion>, u16>,
    axes: Vec<Vec<AxisRegion>>,
}

impl Regions {
    fn index(&mut self, axes: Vec<AxisRegion>) -> Result<u16, String> {
        if let Some(&index) = self.keys.get(&axes) {
            return Ok(index);
        }
        let index = u16::try_from(self.axes.len()).map_err(|_| "Too many CFF2 variation regions.")?;
        self.axes.push(axes.clone());
        self.keys.insert(axes, index);
        Ok(index)
    }
}

/// Compute the residual for each axis combination. At a combined peak, summing the
/// individual and residual regions reproduces the positioned master's rounded cubic
/// outline and advance. Positive width scaling also reproduces the side bearings.
fn variations(
    plan: &Plan,
    base: &BTreeMap<u8, Design>,
    master: Option<(&BTreeMap<u8, Design>, AxisRegion)>,
    regions: &mut Regions,
    glyph: &mut Glyph,
    mut carets: Option<&mut AdvanceVariations>,
) -> Result<(), String> {
    for &combination in base.keys() {
        if master.is_none() && combination == 0 {
            continue;
        }
        let mut terms = Vec::new();
        for (&part, default) in base {
            if part & combination != part {
                continue;
            }
            let factor = if (part ^ combination).count_ones() % 2 == 0 { 1 } else { -1 };
            if let Some((other, _)) = master {
                terms.push((other.get(&part).ok_or("Missing CFF2 master axis design.")?, factor));
                terms.push((default, -factor));
            } else {
                terms.push((default, factor));
            }
        }
        let mut delta = Design::combine(&terms)?;
        if plan.slant_axis || !plan.masters.is_empty() {
            // The point defining an outline extremum can change between masters.
            // CFF2 provides the actual side bearings from the interpolated outline.
            delta.metrics[1..].fill(0);
        }
        let has_outline_delta = delta.points.iter().any(|&point| point != 0);
        let has_glyph_delta = delta.metrics != [0; 3] || has_outline_delta;
        // GDEF can use a zero-advance region to round proportional caret positions.
        let caret_region = carets.is_some() && combination & SLANT_AXIS == 0;
        if !caret_region && !has_glyph_delta {
            continue;
        }
        let axes = region(plan, master.map(|(_, weight)| weight), combination);
        let metric = |index| i16::try_from(delta.metrics[index]).map_err(|_| "A CFF2 metric delta is out of range.".to_owned());
        let advance_delta = metric(0)?;
        if let Some(carets) = carets.as_deref_mut().filter(|_| caret_region) {
            let coordinates = axes
                .iter()
                .map(|axis| RegionAxisCoordinates::new(F2Dot14::from_bits(axis.start), F2Dot14::from_bits(axis.peak), F2Dot14::from_bits(axis.end)))
                .collect();
            carets.push((coordinates, advance_delta));
        }
        if has_glyph_delta {
            glyph.variations.push(GlyphVariation {
                region: regions.index(axes)?,
                outline_deltas: if has_outline_delta { delta.commands()? } else { Vec::new() },
                advance_delta,
                left_bearing_delta: metric(1)?,
                right_bearing_delta: metric(2)?,
            });
        }
    }
    Ok(())
}

pub(super) fn add(font: &mut FontBuilder<'_>, letters: &Letters, axis_count: u16) -> Result<(u16, BTreeMap<char, AdvanceVariations>), String> {
    let plan = &letters.plan;
    let enabled = (if plan.width_axis { WIDTH_AXIS } else { 0 }) | (if plan.slant_axis { SLANT_AXIS } else { 0 });
    let mut regions = Regions::default();
    let mut missing = Rect::new(50., 0., 550., 700.).to_path(0.1);
    missing.extend(Rect::new(100., 50., 500., 650.).to_path(0.1).reverse_subpaths());
    let mut glyphs = vec![Glyph { outline: design(&missing, 600, 0)?.commands()?, variations: Vec::new() }];
    let space = designs(&BezPath::new(), plan.font_metrics.space_advance, enabled)?;
    let mut space_glyph = Glyph::default();
    variations(plan, &space, None, &mut regions, &mut space_glyph, None)?;
    glyphs.push(space_glyph);
    let mut caret_variations = BTreeMap::new();
    for (&character, (path, advance)) in letters.iter() {
        let outline = authored_outline(path, plan.bearing_offset(character)).map_err(|error| format!("{error}\n{character}"))?;
        let base = designs(&outline, *advance, enabled).map_err(|error| format!("{error}\n{character}"))?;
        let mut glyph = Glyph { outline: base[&0].commands()?, variations: Vec::new() };
        let mut carets = plan.ligature_carets.contains_key(&character).then(Vec::new);
        variations(plan, &base, None, &mut regions, &mut glyph, carets.as_mut())?;
        if let Some(&heavy) = plan.masters.get(&character) {
            let mut add_master = |master, weight| {
                let (master_path, master_advance) = &letters[&master];
                let master_outline =
                    authored_outline(master_path, plan.bearing_offset(master)).map_err(|error| format!("{error}\n{character}={master}"))?;
                if !crate::font_design::matching_master_winding(path, master_path)
                    || !crate::font_design::matching_master_winding(&outline, &master_outline)
                {
                    return Err(format!("Match the winding of corresponding weight contours.\n{character}={master}"));
                }
                let width = if plan.anchors.attaches(character) { *advance } else { *master_advance };
                let design = designs(&master_outline, width, enabled)?;
                variations(plan, &base, Some((&design, weight)), &mut regions, &mut glyph, carets.as_mut())
                    .map_err(|error| format!("{error}\n{character}={master}"))
            };
            let mut start = normalized_weight(400);
            if let Some(intermediate) = plan.intermediate_masters.get(&character) {
                for ((&weight, &master), end) in intermediate.iter().zip(intermediate.keys().copied().skip(1).chain([900])) {
                    add_master(master, weight_region(start, normalized_weight(weight), normalized_weight(end)))?;
                    start = normalized_weight(weight);
                }
            }
            let peak = normalized_weight(900);
            add_master(heavy, weight_region(start, peak, peak))?;
        }
        if let Some(carets) = carets {
            caret_variations.insert(character, carets);
        }
        glyphs.push(glyph);
    }
    for (name, (path, advance)) in &letters.named_glyphs {
        let path = authored_outline(path, 0).map_err(|error| format!("{error}\n{name}"))?;
        let base = designs(&path, *advance, enabled).map_err(|error| format!("{error}\n{name}"))?;
        let mut glyph = Glyph { outline: base[&0].commands()?, variations: Vec::new() };
        variations(plan, &base, None, &mut regions, &mut glyph, None)?;
        glyphs.push(glyph);
    }
    let encode = if plan.slant_axis || !plan.masters.is_empty() { craft_font_cff2::encode_advance_only } else { craft_font_cff2::encode };
    let tables = encode(axis_count, &regions.axes, &glyphs, crate::font_collection::MAX_FONT_COLLECTION_BYTES)?;
    font.add_raw(Tag::new(b"CFF2"), tables.cff2);
    font.add_raw(Tag::new(b"HVAR"), tables.hvar);
    Ok((axis_count, caret_variations))
}
