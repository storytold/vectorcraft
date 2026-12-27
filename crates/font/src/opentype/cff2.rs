//! CFF2 variable export using the authored cubic outlines and the same design axes as TrueType.

use super::masters::{AdvanceChanges, DrawnMaster, REGULAR_REGION, check_between, influences};
use super::{AdvanceVariations, Letters, Plan, WIDTH, shear, too_many_masters};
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

    /// The points, each with its two coordinates.
    fn pairs(&self) -> Vec<[f64; 2]> {
        self.points.as_chunks::<2>().0.iter().map(|point| point.map(f64::from)).collect()
    }

    /// Takes away what the `earlier` changes, each with its share, already add. Font readers round half a unit up.
    fn subtract(&mut self, earlier: &[(&Self, f64)]) {
        let added = |value: &dyn Fn(&Self) -> Option<i32>| {
            let sum: f64 = earlier.iter().filter_map(|(design, share)| Some(f64::from(value(design)?) * share)).sum();
            (sum + 0.5).floor() as i32
        };
        for (index, point) in self.points.iter_mut().enumerate() {
            *point -= added(&|design| design.points.get(index).copied());
        }
        for (index, metric) in self.metrics.iter_mut().enumerate() {
            *metric -= added(&|design| design.metrics.get(index).copied());
        }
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
        crate::formats::transformed_cubic_outline_and_bounds(path, &transformed)?
    } else {
        crate::formats::cubic_outline_and_bounds(&transformed)?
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
    let (outline, _) = crate::formats::positioned_cubic_outline(path, bearing_offset)?;
    crate::formats::check_cubic_topology(path, &outline)?;
    for (source, rounded) in path.subpaths().zip(outline.subpaths()) {
        if rounded.area() == 0.
            && crate::design::has_fill(&BezPath::from_vec(source.to_vec()))?
            && !crate::design::has_fill(&BezPath::from_vec(rounded.to_vec()))?
        {
            return Err("A variable OTF contour cannot preserve its fill on the font grid.".into());
        }
    }
    Ok(outline)
}

/// The region of a drawing on every axis of the font. `drawn` is its region on the weight and optical size axes.
fn region(plan: &Plan, drawn: [AxisRegion; 2], combination: u8) -> Vec<AxisRegion> {
    let zero = AxisRegion { start: 0, peak: 0, end: 0 };
    let negative = AxisRegion { start: -16384, peak: -16384, end: 0 };
    let [weight, optical] = drawn;
    let mut axes = Vec::new();
    if !plan.masters.is_empty() {
        axes.push(weight);
    }
    if plan.width_axis {
        axes.push(if combination & WIDTH_AXIS != 0 { negative } else { zero });
    }
    if plan.slant_axis {
        axes.push(if combination & SLANT_AXIS != 0 { negative } else { zero });
    }
    if plan.optical.is_some() {
        axes.push(optical);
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

/// The most variation regions of one glyph that every reader of the font takes. Some leave out a glyph that has more.
const MAX_GLYPH_REGIONS: usize = 64;

/// The designs of one drawing at each combination of the width and slant axes, or their changes there.
type Designs = BTreeMap<u8, Design>;

/// A drawing for another weight or optical size.
struct Master<'a> {
    designs: &'a Designs,
    region: [AxisRegion; 2],
    /// The changes of the drawings before this one that also count at its place, each with its share.
    earlier: Vec<(&'a Designs, f64)>,
}

/// Compute the residual for each axis combination. At a combined peak, summing the
/// individual and residual regions reproduces the positioned master's rounded cubic
/// outline and advance. Positive width scaling also reproduces the side bearings.
/// Returns the residuals of `master`.
fn variations(
    plan: &Plan,
    base: &Designs,
    master: Option<&Master<'_>>,
    regions: &mut Regions,
    glyph: &mut Glyph,
    mut carets: Option<&mut AdvanceVariations>,
) -> Result<Designs, String> {
    let mut residuals = Designs::new();
    for &combination in base.keys() {
        if master.is_none() && combination == 0 {
            continue;
        }
        // The residuals of the combinations inside this one count here too, so this one adds only what they leave.
        let inside = |part: u8| part & combination == part;
        let regular = &base[&combination];
        let (target, from) = match master {
            Some(master) => (master.designs.get(&combination).ok_or("Missing CFF2 master axis design.")?, regular),
            None => (regular, &base[&0]),
        };
        let mut terms = vec![(target, 1), (from, -1)];
        terms.extend(residuals.iter().filter(|&(&part, _)| inside(part)).map(|(_, residual)| (residual, -1)));
        let mut delta = Design::combine(&terms)?;
        if let Some(master) = master.filter(|master| !master.earlier.is_empty()) {
            // A font reader adds the changes of all these combinations and rounds their sum once.
            let earlier: Vec<_> = master
                .earlier
                .iter()
                .flat_map(|&(changes, share)| changes.iter().filter(move |&(&part, _)| inside(part)).map(move |(_, change)| (change, share)))
                .collect();
            delta.subtract(&earlier);
        }
        if plan.slant_axis || plan.has_drawn_masters() {
            // The point defining an outline extremum can change between masters.
            // CFF2 provides the actual side bearings from the interpolated outline.
            delta.metrics[1..].fill(0);
        }
        let has_outline_delta = delta.points.iter().any(|&point| point != 0);
        let has_glyph_delta = delta.metrics != [0; 3] || has_outline_delta;
        // GDEF can use a zero-advance region to round proportional caret positions.
        let caret_region = carets.is_some() && combination & SLANT_AXIS == 0;
        if !caret_region && !has_glyph_delta {
            residuals.insert(combination, delta);
            continue;
        }
        let axes = region(plan, master.map_or(REGULAR_REGION, |master| master.region), combination);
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
        residuals.insert(combination, delta);
    }
    Ok(residuals)
}

fn check_fitted_masters(
    letters: &Letters,
    character: char,
    drawn: &[DrawnMaster],
    regular: &Design,
    base_changes: &Designs,
    residuals: &[Designs],
) -> Result<(), String> {
    if !drawn.iter().any(DrawnMaster::is_optical) {
        return Ok(());
    }
    let width_delta = |changes: &Designs| changes.get(&WIDTH_AXIS).map_or(0, |delta| delta.metrics[0]);
    let advance = regular.metrics[0];
    let advances = AdvanceChanges {
        regular: [advance, advance + width_delta(base_changes)],
        changes: residuals
            .iter()
            .map(|added| {
                let advance = added[&0].metrics[0];
                [advance, advance + width_delta(added)]
            })
            .collect(),
    };
    let changes: Vec<_> = residuals.iter().map(|added| added[&0].pairs()).collect();
    check_between(letters, character, drawn, &regular.pairs(), &changes, &advances)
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
        let base_changes = variations(plan, &base, None, &mut regions, &mut glyph, carets.as_mut())?;
        let drawn = plan.drawn_masters(character);
        let mut residuals: Vec<Designs> = Vec::with_capacity(drawn.len());
        for (index, &DrawnMaster { character: master, region, .. }) in drawn.iter().enumerate() {
            let (master_path, master_advance) = &letters[&master];
            let master_outline =
                authored_outline(master_path, plan.bearing_offset(master)).map_err(|error| format!("{error}\n{character}={master}"))?;
            if !crate::design::matching_master_winding(path, master_path) || !crate::design::matching_master_winding(&outline, &master_outline) {
                return Err(format!("Match the winding of corresponding weight contours.\n{character}={master}"));
            }
            let width = if plan.anchors.attaches(character) { *advance } else { *master_advance };
            let designs = designs(&master_outline, width, enabled)?;
            let earlier = influences(&drawn, index).into_iter().filter_map(|(other, share)| Some((residuals.get(other)?, share))).collect();
            let located = Master { designs: &designs, region, earlier };
            let added = variations(plan, &base, Some(&located), &mut regions, &mut glyph, carets.as_mut())
                .map_err(|error| format!("{error}\n{character}={master}"))?;
            residuals.push(added);
        }
        check_fitted_masters(letters, character, &drawn, &base[&0], &base_changes, &residuals)?;
        if glyph.variations.len() > MAX_GLYPH_REGIONS {
            return Err(too_many_masters(character));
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
    let encode = if plan.slant_axis || plan.has_drawn_masters() { craft_font_cff2::encode_advance_only } else { craft_font_cff2::encode };
    let tables = encode(axis_count, &regions.axes, &glyphs, crate::MAX_FONT_COLLECTION_BYTES)?;
    font.add_raw(Tag::new(b"CFF2"), tables.cff2);
    font.add_raw(Tag::new(b"HVAR"), tables.hvar);
    Ok((axis_count, caret_variations))
}
