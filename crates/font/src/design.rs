//! The glyphs of a font design, and the TrueType, OpenType and WOFF2 files compiled from them.

use craft_geom::{BezPath, Rect};
use std::collections::{BTreeMap, BTreeSet};
/// The glyphs of a font design, as the exports take them.
pub struct Letters {
    /// The features, axes and settings to compile, which [`Features::apply`](crate::opentype::Features::apply) fills in.
    pub plan: crate::opentype::Plan,
    /// Font units from the top of the em to the baseline.
    pub baseline: i16,
    /// The outline and advance of each mapped character.
    pub glyphs: BTreeMap<char, (BezPath, u16)>,
    /// The outline and advance of each glyph that has a name and no character.
    pub named_glyphs: BTreeMap<String, (BezPath, u16)>,
    /// How far each fitted glyph moved from its drawing.
    pub fitted_offsets: BTreeMap<char, f64>,
    /// The glyphs a preview fills in; `None` for a font to export, which needs every glyph drawn.
    pub stand_ins: Option<StandIns>,
}

/// The mapped glyphs of a preview that are not drawn yet. Each has an outline that takes the place of the drawing.
#[derive(Default)]
pub struct StandIns {
    /// The mapped characters that are not drawn.
    pub characters: BTreeSet<char>,
    /// The names of the glyphs without a character that are not drawn.
    pub named: BTreeSet<String>,
}

impl Letters {
    /// The mapped characters that are drawn, or built from drawn ones, in the order of their code points.
    pub fn drawn(&self) -> impl Iterator<Item = char> + '_ {
        self.glyphs.keys().copied().filter(|&ch| !self.stands_in(ch))
    }

    /// Whether a preview fills in the glyph of `ch`, because it is mapped and not drawn yet.
    pub fn stands_in(&self, ch: char) -> bool {
        self.stand_ins.as_ref().is_some_and(|stand_ins| stand_ins.characters.contains(&ch))
    }

    /// The names of the glyphs without a character that a preview fills in.
    pub fn undrawn_names(&self) -> impl Iterator<Item = &str> {
        self.stand_ins.iter().flat_map(|stand_ins| &stand_ins.named).map(String::as_str)
    }

    /// The glyphs of the compiled font that take the place of missing ones, the font's own box for them included.
    pub fn stand_in_glyphs(&self) -> BTreeSet<u16> {
        let Some(stand_ins) = &self.stand_ins else { return BTreeSet::new() };
        // [`compile`] numbers the box and the space first, then the characters, then the named glyphs.
        let characters = self.glyphs.keys().map(|ch| stand_ins.characters.contains(ch));
        let named = self.named_glyphs.keys().map(|name| stand_ins.named.contains(name));
        let missing = [true, false].into_iter().chain(characters).chain(named);
        (0..=u16::MAX).zip(missing).filter_map(|(glyph, missing)| missing.then_some(glyph)).collect()
    }
}

/// Why a font cannot be exported while the artboard of the glyph `name` has no filled shape.
pub fn empty_glyph(name: impl std::fmt::Display) -> String {
    format!("{EMPTY_GLYPH_START}{name}{EMPTY_GLYPH_END}")
}

/// The error for an outline that has a contour without area once its points are on the font's grid.
pub(crate) const COLLAPSED: &str = "Remove stray points and collapsed contours.";
const EMPTY_GLYPH_START: &str = "The artboard for ";
const EMPTY_GLYPH_END: &str = " has no filled shape. Draw a closed path with a fill on it.";

/// What the font error `error` is about: the glyph named in its sentence, or the detail on its second line.
pub fn error_subject(error: &str) -> Option<&str> {
    let empty = error.strip_prefix(EMPTY_GLYPH_START).and_then(|rest| rest.strip_suffix(EMPTY_GLYPH_END));
    empty.or_else(|| error.split_once('\n').map(|(_, detail)| detail))
}

impl std::ops::Deref for Letters {
    type Target = BTreeMap<char, (BezPath, u16)>;
    fn deref(&self) -> &Self::Target {
        &self.glyphs
    }
}

/// Drawn glyphs with no other settings, for tests.
#[cfg(any(test, feature = "test-access"))]
impl<const N: usize> From<[(char, (BezPath, u16)); N]> for Letters {
    fn from(entries: [(char, (BezPath, u16)); N]) -> Self {
        Self {
            baseline: 800,
            glyphs: entries.into(),
            named_glyphs: BTreeMap::new(),
            plan: Default::default(),
            fitted_offsets: BTreeMap::new(),
            stand_ins: None,
        }
    }
}

use crate::vertical::Measured;
use craft_geom::{CubicBez, PathEl, Shape};
use write_fonts::{
    FontBuilder,
    tables::{
        cmap::{
            Cmap, Cmap14, CmapSubtable, DefaultUvs, EncodingRecord, NonDefaultUvs, PlatformId, SequentialMapGroup, UnicodeRange, UvsMapping,
            VariationSelector,
        },
        gdef::Gdef,
        glyf::{Bbox, GlyfLocaBuilder, Glyph, SimpleGlyph},
        head::{Flags, Head, MacStyle},
        hhea::Hhea,
        hmtx::{Hmtx, LongMetric},
        maxp::Maxp,
        name::{Name, NameRecord},
        os2::{Os2, SelectionFlags},
        post::Post,
    },
    types::{Fixed, GlyphId, NameId, Tag, Uint24, Version16Dot16},
};

/// Checks that `path` is finite and within 16,000 units of the origin.
pub fn validate_coordinates(path: &BezPath) -> Result<(), String> {
    let b = path.control_box();
    if !path.is_finite() || b.min_x() < -16000. || b.min_y() < -16000. || b.max_x() > 16000. || b.max_y() > 16000. {
        return Err("Keep outlines within 16,000 units of the origin.".into());
    }
    Ok(())
}

fn quadratic(path: &BezPath) -> Result<BezPath, String> {
    validate_coordinates(path)?;
    let mut out = BezPath::new();
    let mut last = None;
    let invalid = "Use closed outlines for every glyph.";
    for el in path.iter() {
        match el {
            PathEl::MoveTo(p) if last.is_none() => {
                out.move_to(p);
                last = Some(p);
            }
            PathEl::LineTo(p) if last.is_some() => {
                out.line_to(p);
                last = Some(p);
            }
            PathEl::QuadTo(c, p) if last.is_some() => {
                out.quad_to(c, p);
                last = Some(p);
            }
            PathEl::CurveTo(a, b, p) => {
                let curve = CubicBez::new(last.ok_or(invalid)?, a, b, p);
                for (_, _, q) in curve.to_quads(0.35) {
                    out.quad_to(q.p1, q.p2);
                }
                last = Some(p);
            }
            PathEl::ClosePath if last.take().is_some() => out.close_path(),
            _ => return Err(invalid.into()),
        }
        if out.elements().len() > 32000 {
            return Err("Simplify the glyph to fewer than 32,000 path elements.".into());
        }
    }
    if last.is_some() || out.is_empty() {
        return Err(invalid.into());
    }
    validate_coordinates(&out)?;
    if out.area() == 0. && !has_fill(&out)? {
        return Err(COLLAPSED.into());
    }
    Ok(out)
}

/// The TrueType outline of the closed `path`.
pub fn outline(path: &BezPath) -> Result<SimpleGlyph, String> {
    checked_glyph(SimpleGlyph::from_bezpath(&quadratic(path)?).map_err(|e| format!("Invalid outline: {e:?}"))?)
}

/// `glyph` moved `delta` units sideways. An error when it leaves the 16,000 units around the origin.
pub fn translate_glyph(mut glyph: SimpleGlyph, delta: i32) -> Result<SimpleGlyph, String> {
    if delta != 0 {
        let left = i32::from(glyph.bbox.x_min) + delta;
        let right = i32::from(glyph.bbox.x_max) + delta;
        if !(-16000..=16000).contains(&left) || !(-16000..=16000).contains(&right) {
            return Err("Keep outlines within 16,000 units of the origin.".into());
        }
        for contour in &mut glyph.contours {
            let mut points = Vec::from(std::mem::take(contour));
            for point in &mut points {
                point.x = (i32::from(point.x) + delta) as i16;
            }
            *contour = points.into();
        }
        glyph.bbox.x_min = left as i16;
        glyph.bbox.x_max = right as i16;
    }
    Ok(glyph)
}

/// How far to move `glyph` for a left side bearing of `bearing`.
pub fn bearing_translation(glyph: &SimpleGlyph, bearing: i16) -> i32 {
    i32::from(bearing) - i32::from(glyph.bbox.x_min)
}

/// The TrueType outlines of weight masters, converted together so that their points match.
pub fn masters(sources: &[&BezPath]) -> Result<Vec<SimpleGlyph>, String> {
    converted_masters(sources)?.into_iter().map(checked_glyph).collect()
}

/// The outline [`masters`] gives for the source at `index`.
pub fn master_outline(sources: &[&BezPath], index: usize) -> Result<SimpleGlyph, String> {
    let glyph = converted_masters(sources)?.into_iter().nth(index).ok_or("Missing weight outline.")?;
    checked_glyph(glyph)
}

/// Whether each contour of `master` runs the same way as the one of `base` at its place. Contours that only one of them
/// has are not compared.
pub fn matching_master_winding(base: &BezPath, master: &BezPath) -> bool {
    !base.subpaths().zip(master.subpaths()).any(|(a, b)| a.area() * b.area() <= 0.)
}

/// Whether a contour of `before` runs the other way in `after`. A crossing contour with lobes in both directions
/// has no single direction, so the sign of its area alone does not count as a reversal.
pub(crate) fn contours_reverse(before: &BezPath, after: &BezPath) -> Result<bool, String> {
    for (before, after) in before.subpaths().zip(after.subpaths()) {
        if before.area() * after.area() < 0.
            && runs_one_way(&BezPath::from_vec(before.to_vec()))?
            && runs_one_way(&BezPath::from_vec(after.to_vec()))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether every filled part of `contour` winds the way its signed area does. The winding is read on both sides of
/// each drawn edge, because normalizing drops thin lobes, and of each edge of the fill, which splits edges where they
/// cross. At most `MAX_PROBES` edges are read because each reading scans the contour.
fn runs_one_way(contour: &BezPath) -> Result<bool, String> {
    use craft_geom::{FillRule, ParamCurve, PathData};
    const MAX_PROBES: usize = 4096;
    let fill = craft_pathops::try_normalize(&PathData::from_bezpath(contour), FillRule::NonZero)
        .map_err(|e| format!("The rounded outline could not be checked.\n{e}"))?
        .to_bezpath();
    let forward = contour.area() > 0.;
    let step = (contour.elements().len() + fill.elements().len()).div_ceil(MAX_PROBES).max(1);
    for edge in contour.segments().chain(fill.segments()).step_by(step) {
        let along = edge.eval(0.501) - edge.eval(0.499);
        if along.hypot() == 0. {
            continue;
        }
        let across = along.turn_90().normalize() * 1e-5;
        for point in [edge.eval(0.5) + across, edge.eval(0.5) - across] {
            let winding = contour.winding(point);
            if winding != 0 && (winding > 0) != forward {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The outlines of [`masters`] at the indexes `include` accepts, each with its index.
pub fn selected_master_outlines(sources: &[&BezPath], include: impl Fn(usize) -> bool) -> Result<Vec<(usize, SimpleGlyph)>, String> {
    converted_masters(sources)?
        .into_iter()
        .enumerate()
        .filter(|(index, _)| include(*index))
        .map(|(index, glyph)| checked_glyph(glyph).map(|glyph| (index, glyph)))
        .collect()
}

fn converted_masters(sources: &[&BezPath]) -> Result<Vec<SimpleGlyph>, String> {
    let invalid = "Match contour counts, point order and curve types for all weight masters.";
    let first = sources.first().ok_or(invalid)?;
    for source in sources {
        validate_coordinates(source)?;
        if source.elements().len() != first.elements().len() {
            return Err(invalid.into());
        }
    }
    let mut paths = vec![BezPath::new(); sources.len()];
    let mut previous = vec![None; sources.len()];
    for (index, first) in first.iter().enumerate() {
        if matches!(first, PathEl::CurveTo(..)) {
            let mut cubics = Vec::with_capacity(sources.len());
            for (source, previous) in sources.iter().zip(&mut previous) {
                let PathEl::CurveTo(a, b, end) = source.elements()[index] else { return Err(invalid.into()) };
                let start = previous.replace(end).ok_or(invalid)?;
                cubics.push(CubicBez::new(start, a, b, end));
            }
            let splines = craft_geom::kurbo::cubics_to_quadratic_splines(&cubics, 0.35).ok_or("Simplify the weight master curves.")?;
            for (path, spline) in paths.iter_mut().zip(splines) {
                for quad in spline.to_quads() {
                    path.quad_to(quad.p1, quad.p2);
                }
            }
        } else {
            for ((path, source), previous) in paths.iter_mut().zip(sources).zip(&mut previous) {
                let element = source.elements()[index];
                *previous = match (first, element) {
                    (PathEl::MoveTo(_), PathEl::MoveTo(point))
                    | (PathEl::LineTo(_), PathEl::LineTo(point))
                    | (PathEl::QuadTo(_, _), PathEl::QuadTo(_, point)) => Some(point),
                    (PathEl::ClosePath, PathEl::ClosePath) => None,
                    _ => return Err(invalid.into()),
                };
                path.push(element);
            }
        }
        if paths[0].elements().len() > 32000 {
            return Err("Simplify the weight master curves.".into());
        }
    }
    let paths = paths.iter().map(quadratic).collect::<Result<Vec<_>, _>>()?;
    SimpleGlyph::interpolatable_glyphs_from_bezpaths(&paths).map_err(|_| invalid.into())
}

fn checked_glyph(glyph: SimpleGlyph) -> Result<SimpleGlyph, String> {
    let collapsed = glyph.contours.iter().any(|contour| {
        let mut points = contour.iter().map(|p| (i64::from(p.x), i64::from(p.y)));
        let Some(a) = points.next() else { return true };
        let Some(b) = points.find(|p| *p != a) else { return true };
        points.all(|c| (b.0 - a.0) * (c.1 - a.1) == (b.1 - a.1) * (c.0 - a.0))
    });
    if glyph.contours.is_empty() || collapsed || !has_rounded_fill(&glyph)? {
        return Err(COLLAPSED.into());
    }
    Ok(glyph)
}

fn has_rounded_fill(glyph: &SimpleGlyph) -> Result<bool, String> {
    let Some(path) = glyph_path(glyph) else { return Ok(false) };
    has_fill(&path)
}

pub(crate) fn glyph_path(glyph: &SimpleGlyph) -> Option<BezPath> {
    use craft_geom::Point;
    let mut path = BezPath::new();
    for contour in &glyph.contours {
        let points: Vec<_> = contour.iter().map(|p| (Point::new(f64::from(p.x), f64::from(p.y)), p.on_curve)).collect();
        let &(first, on) = points.first()?;
        let (last, end_on) = points[points.len() - 1];
        path.move_to(if on {
            first
        } else if end_on {
            last
        } else {
            last.midpoint(first)
        });
        for (i, &(p, on_curve)) in points.iter().enumerate() {
            if on_curve {
                if i > 0 && points[i - 1].1 {
                    path.line_to(p);
                }
            } else {
                let (next, next_on) = points[(i + 1) % points.len()];
                path.quad_to(p, if next_on { next } else { p.midpoint(next) });
            }
        }
        path.close_path();
    }
    Some(path)
}

/// Whether `path` encloses an area that is filled.
pub fn has_fill(path: &BezPath) -> Result<bool, String> {
    use craft_geom::{FillRule, PathData};
    if path.area().abs() > 0.001 {
        return Ok(true);
    }
    let data = PathData::from_bezpath(path);
    let filled = craft_pathops::try_boolean_n(&[(&data, FillRule::NonZero)], |inside| !inside.is_empty())
        .map_err(|e| format!("The rounded outline could not be checked.\n{e:?}"))?;
    Ok(filled.to_bezpath().area() != 0.)
}

/// The most kerning pairs a font can have.
pub const MAX_PAIRS: usize = 10920;
/// The most glyphs a font can map.
pub const MAX_MAPPED_GLYPHS: usize = 65_000;
/// The error for a font with no glyphs or more than [`MAX_MAPPED_GLYPHS`].
pub const GLYPH_LIMIT_ERROR: &str = "Map between 1 and 65,000 glyphs.";

/// The kerning pairs of `input`, such as `AV -60, To -30`, up to [`MAX_PAIRS`].
pub fn parse_pairs(input: &str) -> Result<Vec<(char, char, i16)>, String> {
    parse_pairs_up_to(input, MAX_PAIRS, "Use at most 10,920 kerning pairs.")
}

/// The pairs of `input`; `too_many` is the error for more than `most` of them.
pub fn parse_pairs_up_to(mut input: &str, most: usize, too_many: &str) -> Result<Vec<(char, char, i16)>, String> {
    let invalid = "Enter pairs as AV -60, To -30 using mapped characters.";
    let mut pairs = Vec::new();
    while !input.trim_start().is_empty() {
        let mut chars = input.trim_start().chars();
        let a = chars.next().ok_or(invalid)?;
        let b = chars.next().ok_or(invalid)?;
        if a.is_whitespace() || b.is_whitespace() || !chars.as_str().starts_with(char::is_whitespace) {
            return Err(invalid.into());
        }
        let (amount, rest) = match chars.as_str().split_once(',') {
            Some((amount, rest)) if !rest.trim_start().is_empty() => (amount, rest),
            Some(_) => return Err(invalid.into()),
            None => (chars.as_str(), ""),
        };
        pairs.push((a, b, amount.trim().parse().map_err(|_| invalid)?));
        if pairs.len() > most {
            return Err(too_many.into());
        }
        input = rest;
    }
    Ok(pairs)
}

/// An individual pair as text with `rtl_text` shapes it.
struct ShapedPair {
    /// The glyphs of the pair in reading order.
    glyphs: (u16, u16),
    amount: i16,
    /// Whether the second glyph stands to the left of the first one.
    leftward: bool,
}

/// `pairs`, the amounts by the two characters in reading order, with their glyphs from `ids`.
fn shaped_pairs(ids: &BTreeMap<char, u16>, pairs: &BTreeMap<(char, char), i16>, rtl_text: bool) -> Vec<ShapedPair> {
    use crate::kerning::{direction, mirrored_glyph, runs_right_to_left};
    let shaped = |(&(first, second), &amount): (&(char, char), &i16)| {
        let leftward = runs_right_to_left(direction(first), direction(second), rtl_text);
        let glyph = |ch: char| if leftward { mirrored_glyph(ids, ch) } else { ids.get(&ch).copied() };
        Some(ShapedPair { glyphs: (glyph(first)?, glyph(second)?), amount, leftward })
    };
    pairs.iter().filter_map(shaped).collect()
}

/// The kerning of `pairs` and `classes` for text that runs from left to right, or from right to left with `rtl_text`.
fn pair_subtables(
    ids: &BTreeMap<char, u16>,
    pairs: &BTreeMap<(char, char), i16>,
    classes: &crate::kerning::KerningClasses,
    rtl_text: bool,
) -> Result<Vec<write_fonts::tables::gpos::PairPos>, String> {
    use write_fonts::tables::gpos::{PairPos, PairPosFormat1, PairSet, PairValueRecord, ValueRecord};
    use write_fonts::types::GlyphId16;
    // A shaper takes the first subtable that has the pair, so the individual pairs come before the classes.
    let mut subtables: Vec<PairPos> = Vec::new();
    if !pairs.is_empty() {
        let mut pairs = shaped_pairs(ids, pairs, rtl_text);
        // The records of a first glyph are in the order of the second one.
        pairs.sort_by_key(|pair| pair.glyphs);
        let can_move = pairs.iter().any(|pair| pair.leftward);
        let mut sets = BTreeMap::<GlyphId16, Vec<PairValueRecord>>::new();
        for ShapedPair { glyphs: (first, second), amount, leftward } in pairs {
            let value = crate::kerning::pair_value(amount, leftward, can_move);
            sets.entry(GlyphId16::new(first)).or_default().push(PairValueRecord::new(GlyphId16::new(second), value, ValueRecord::default()));
        }
        let coverage = sets.keys().copied().collect();
        subtables.push(PairPosFormat1::new(coverage, sets.into_values().map(PairSet::new).collect()).into());
    }
    subtables.extend(classes.positioning(ids, rtl_text)?.map(PairPos::from));
    Ok(subtables)
}

/// The `kern` table of `pairs`, which has at least one. It names the left glyph of a pair first, in every script
/// (<https://learn.microsoft.com/en-us/typography/opentype/spec/kern>).
fn legacy_kerning(ids: &BTreeMap<char, u16>, pairs: &BTreeMap<(char, char), i16>) -> Vec<u8> {
    let left_first = |ShapedPair { glyphs: (first, second), amount, leftward }| (if leftward { (second, first) } else { (first, second) }, amount);
    let pairs: BTreeMap<(u16, u16), i16> = shaped_pairs(ids, pairs, false).into_iter().map(left_first).collect();
    let n = pairs.len() as u16;
    let power = n.ilog2() as u16;
    let range = 6 << power;
    let mut words = vec![0, 1, 0, 14 + 6 * n, 1, n, range, power, 6 * n - range];
    words.extend(pairs.into_iter().flat_map(|((left, right), amount)| [left, right, amount as u16]));
    words.into_iter().flat_map(u16::to_be_bytes).collect()
}

fn add_positioning(
    font: &mut FontBuilder<'_>,
    ids: &BTreeMap<char, u16>,
    input: &str,
    plan: &crate::opentype::Plan,
    mut gdef: Option<Gdef>,
) -> Result<(), String> {
    use crate::kerning::{Direction, direction};
    use write_fonts::tables::{
        gpos::{Gpos, PositionLookup},
        layout::{Feature, FeatureList, FeatureRecord, LangSys, Lookup, LookupFlag, LookupList, Script, ScriptList, ScriptRecord},
    };
    let mut pairs = BTreeMap::new();
    let anchors = &plan.anchors;
    let positions_marks = anchors.positions_marks();
    let invalid = "Enter pairs as AV -60, To -30 using mapped characters.";
    for (a, b, value) in parse_pairs(input)? {
        if positions_marks && (anchors.is_mark(a) || anchors.is_mark(b)) {
            return Err("Use spacing glyphs in kerning pairs when mark positioning is enabled.".into());
        }
        if !ids.contains_key(&a) || !ids.contains_key(&b) || pairs.insert((a, b), value).is_some() {
            return Err(invalid.into());
        }
    }
    let mut features = Vec::new();
    let mut lookups = Vec::new();
    let rtl_scripts: BTreeSet<Tag> = ids
        .keys()
        .filter(|&&ch| direction(ch) == Some(Direction::RightToLeft))
        .map(|&ch| crate::opentype::script_tag(ch))
        .filter(|tag| *tag != Tag::new(b"DFLT"))
        .collect();
    // Two punctuation marks swap sides with the direction of their text, so the scripts of each direction have their own
    // kerning in a font that kerns such a pair.
    let undirected = pairs.keys().any(|&(a, b)| direction(a).is_none() && direction(b).is_none());
    let by_direction = !rtl_scripts.is_empty() && (undirected || plan.kerning_classes.has_undirected_pairs());
    for rtl_text in [false, true].into_iter().take(1 + usize::from(by_direction)) {
        let subtables = pair_subtables(ids, &pairs, &plan.kerning_classes, rtl_text)?;
        if subtables.is_empty() {
            break;
        }
        let flags = if positions_marks { LookupFlag::IGNORE_MARKS } else { LookupFlag::empty() };
        features.push(FeatureRecord::new(Tag::new(b"kern"), Feature::new(None, vec![lookups.len() as u16])));
        lookups.push(PositionLookup::Pair(Lookup::new(flags, subtables)));
    }
    let kerns = !lookups.is_empty();
    if !pairs.is_empty() {
        font.add_raw(Tag::new(b"kern"), legacy_kerning(ids, &pairs));
    }
    if let Some(marks) = anchors.positioning(ids) {
        for (tag, added) in [(b"mark", vec![marks.to_base]), (b"mkmk", marks.to_marks)] {
            if added.is_empty() {
                continue;
            }
            let first = lookups.len() as u16;
            lookups.extend(added);
            features.push(FeatureRecord::new(Tag::new(tag), Feature::new(None, (first..lookups.len() as u16).collect())));
        }
        let gdef = gdef.get_or_insert_with(Gdef::default);
        gdef.glyph_class_def = Some(marks.glyph_classes).into();
        gdef.mark_glyph_sets_def = marks.glyph_sets.into();
    }
    if let Some(gdef) = gdef {
        font.add_table(&gdef).map_err(|e| e.to_string())?;
    }
    if !features.is_empty() {
        let mut tags = BTreeSet::from([Tag::new(b"DFLT")]);
        if anchors.positions_marks() {
            tags.extend(anchors.positioned_scripts());
        }
        // Shapers take the kerning of Hebrew text from a record of its own script only.
        if kerns {
            tags.extend(&rtl_scripts);
        }
        let script = |tag: Tag| {
            // With kerning for each direction, the first feature is for text from left to right and the second for the other.
            let other_kerning = by_direction.then_some(u16::from(!rtl_scripts.contains(&tag)));
            let lang = LangSys::new((0..features.len() as u16).filter(|&index| Some(index) != other_kerning).collect());
            ScriptRecord::new(tag, Script::new(Some(lang), vec![]))
        };
        let scripts = ScriptList::new(tags.into_iter().map(script).collect());
        font.add_table(&Gpos::new(scripts, FeatureList::new(features), LookupList::new(lookups))).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Check that the family name has 1 to 48 ASCII letters, digits, spaces or hyphens.
pub fn validate_family(family: &str) -> Result<(), String> {
    let family = family.trim();
    if family.is_empty() || family.len() > 48 || !family.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-') {
        return Err("Use 1 to 48 letters A to Z, digits, spaces or hyphens for the family.".into());
    }
    Ok(())
}

/// Checks the family name, the glyphs and the kerning pairs of an export.
pub fn validate_settings(letters: &Letters, family: &str, pairs: &str) -> Result<(), String> {
    validate_family(family)?;
    validate_layout_settings(letters, pairs)
}

/// Returns whether a built-in glyph always reserves this name.
pub fn is_reserved_glyph_name(name: &str) -> bool {
    matches!(name, "space" | ".notdef") || name == crate::formats::glyph_name(' ')
}

/// Names used by the generated nominal glyphs and the font's built-in glyphs are reserved.
pub fn validate_named_glyph_names<'a>(nominal: impl IntoIterator<Item = char>, named: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let mut names: std::collections::BTreeSet<_> = nominal.into_iter().map(crate::formats::glyph_name).collect();
    for name in named {
        if is_reserved_glyph_name(name) || !names.insert(name.to_owned()) {
            return Err(format!("Use a distinct glyph name.\n{name}"));
        }
    }
    Ok(())
}

/// Checks the glyphs, the kerning pairs and the kerning classes, as [`validate_settings`] does without a family name.
pub fn validate_layout_settings(letters: &Letters, pairs: &str) -> Result<(), String> {
    if (letters.is_empty() && letters.named_glyphs.is_empty()) || letters.len() + letters.named_glyphs.len() > MAX_MAPPED_GLYPHS {
        return Err(GLYPH_LIMIT_ERROR.into());
    }
    for (&ch, (_, width)) in letters.iter() {
        if ch.is_whitespace() || ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}') || *width > 16000 {
            return Err(format!("Invalid character or width.\nU+{:04X}", ch as u32));
        }
    }
    if !letters.named_glyphs.is_empty() {
        validate_named_glyph_names(letters.keys().copied(), letters.named_glyphs.keys().map(String::as_str))?;
    }
    for (name, (_, width)) in &letters.named_glyphs {
        if *width > 16000 {
            return Err(format!("Use a glyph advance within 16,000 font units.\n{name}"));
        }
    }
    letters.plan.kerning_classes.check_glyphs(letters)?;
    if !pairs.trim().is_empty() {
        let ids = letters.keys().enumerate().map(|(i, &c)| (c, i as u16 + 2)).collect();
        add_positioning(&mut FontBuilder::new(), &ids, pairs, &letters.plan, None)?;
    }
    Ok(())
}

pub(crate) fn compile(letters: &Letters, family: &str, pairs: &str, timestamp: Option<i64>) -> Result<Vec<u8>, String> {
    sfnt(letters, family, pairs, Flavor::TrueType, timestamp)
}

/// Compiles the TrueType font that proofs and previews are drawn from. It has no SVG glyphs, and
/// its dates are the Unix epoch: nothing keeps this font.
pub(crate) fn compile_proof(letters: &Letters, family: &str, pairs: &str) -> Result<Vec<u8>, String> {
    sfnt(letters, family, pairs, Flavor::Proof, None)
}

/// What a font is compiled for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavor {
    TrueType,
    /// A TrueType font that proofs and previews are drawn from.
    Proof,
    Web,
    Cff,
}

pub(crate) fn compile_otf(letters: &Letters, family: &str, pairs: &str, timestamp: Option<i64>) -> Result<Vec<u8>, String> {
    sfnt(letters, family, pairs, Flavor::Cff, timestamp)
}

pub(crate) fn compile_woff2(letters: &Letters, family: &str, pairs: &str, timestamp: Option<i64>) -> Result<Vec<u8>, String> {
    woff2(&sfnt(letters, family, pairs, Flavor::Web, timestamp)?, letters.plan.metadata.version_parts()?)
}

fn add_variation_cmap(
    cmap: &mut Cmap,
    nominal: &BTreeMap<char, u16>,
    named: &BTreeMap<String, u16>,
    glyph_count: u16,
    sequences: &[crate::opentype::VariationSequence],
) -> Result<(), String> {
    if sequences.is_empty() {
        return Ok(());
    }
    let mappings = sequences
        .iter()
        .map(|sequence| {
            let glyph =
                sequence.glyph.as_ref().map(|name| named.get(name).copied().ok_or_else(|| format!("Missing named glyph.\n{name}"))).transpose()?;
            Ok::<_, String>(craft_font_cmap::Mapping { base: sequence.base, selector: sequence.selector, glyph })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let records = craft_font_cmap::compile(mappings, glyph_count, |character| nominal.get(&character).copied()).map_err(|error| error.to_string())?;
    let selectors: Vec<_> = records
        .into_iter()
        .map(|record| {
            let ranges: Vec<_> =
                record.defaults.into_iter().map(|range| UnicodeRange::new(Uint24::new(u32::from(range.start)), range.additional_count)).collect();
            let mappings: Vec<_> =
                record.non_defaults.into_iter().map(|mapping| UvsMapping::new(Uint24::new(u32::from(mapping.base)), mapping.glyph)).collect();
            let defaults = (!ranges.is_empty()).then(|| DefaultUvs::new(ranges.len() as u32, ranges));
            let alternatives = (!mappings.is_empty()).then(|| NonDefaultUvs::new(mappings.len() as u32, mappings));
            VariationSelector::new(Uint24::new(u32::from(record.selector)), defaults, alternatives)
        })
        .collect();
    let mut table = Cmap14::new(0, selectors.len() as u32, selectors);
    table.length = u32::try_from(write_fonts::dump_table(&table).map_err(|error| error.to_string())?.len())
        .map_err(|_| "Variation sequences exceed the cmap table size limit.")?;
    let index = cmap.encoding_records.partition_point(|record| record.platform_id == PlatformId::Unicode);
    cmap.encoding_records.insert(index, EncodingRecord::new(PlatformId::Unicode, 5, CmapSubtable::Format14(table)));
    Ok(())
}

fn post_table(letters: &Letters, cff: bool) -> Post {
    let mut post = if cff && letters.plan.is_variable() && !letters.named_glyphs.is_empty() {
        let nominal_names: Vec<_> = letters.keys().copied().map(crate::formats::glyph_name).collect();
        let names =
            [".notdef", "space"].into_iter().chain(nominal_names.iter().map(String::as_str)).chain(letters.named_glyphs.keys().map(String::as_str));
        Post::new_v2(names)
    } else {
        Post { version: Version16Dot16::VERSION_3_0, ..Default::default() }
    };
    post.italic_angle = Fixed::from_i32(i32::from(letters.plan.italic_angle));
    post.underline_position = (-100).into();
    post.underline_thickness = 50.into();
    post
}

/// The PostScript name that the font of the trimmed `family` and `style` has.
pub fn postscript_name(family: &str, style: crate::opentype::Style) -> String {
    format!("{}-{}", family.replace(' ', ""), style.label().replace(' ', ""))
}

/// The bold, italic and regular bits of `style` in the `head` and `OS/2` tables.
fn style_flags(style: crate::opentype::Style) -> (MacStyle, SelectionFlags) {
    let mut mac_style = MacStyle::empty();
    let mut selection = SelectionFlags::empty();
    if style.bold() {
        mac_style |= MacStyle::BOLD;
        selection |= SelectionFlags::BOLD;
    }
    if style.italic() {
        mac_style |= MacStyle::ITALIC;
        selection |= SelectionFlags::ITALIC;
    }
    if selection.is_empty() {
        selection |= SelectionFlags::REGULAR;
    }
    (mac_style, selection)
}

fn sfnt(letters: &Letters, family: &str, pairs: &str, flavor: Flavor, timestamp: Option<i64>) -> Result<Vec<u8>, String> {
    let web = matches!(flavor, Flavor::Web);
    let cff = matches!(flavor, Flavor::Cff);
    validate_settings(letters, family, "")?;
    let family = family.trim();
    let style = letters.plan.style;
    let label = style.label();
    let ps = postscript_name(family, style);
    let (major, minor) = letters.plan.metadata.version_parts()?;
    let version = format!("{major}.{minor:03}");
    let names = [family.to_owned(), label.into(), format!("{version};{ps}"), format!("{family} {label}"), format!("Version {version}"), ps];
    let mut name = Name::new(names.into_iter().enumerate().map(|(i, s)| NameRecord::new(3, 1, 0x409, NameId::new(i as u16 + 1), s.into())).collect());
    let supplementary_metadata = letters.plan.metadata.is_supplementary();
    for (id, _, value) in letters.plan.metadata.fields().filter(|(_, _, value)| !value.is_empty()) {
        let encoding = if crate::metadata::is_supplementary(value) {
            name.name_record.push(NameRecord::new(0, 4, 0, NameId::new(id), value.to_owned().into()));
            10
        } else {
            1
        };
        name.name_record.push(NameRecord::new(3, encoding, 0x409, NameId::new(id), value.to_owned().into()));
    }
    let mut ids = BTreeMap::from([(' ', 1u16)]);
    let mut builder = GlyfLocaBuilder::new();
    let authored = letters.plan.font_metrics;
    let (ascent, descent) = authored.vertical(letters.baseline);
    let mut metrics = vec![LongMetric::new(600, 50), LongMetric::new(authored.space_advance, 0)];
    let mut missing = Rect::new(50., 0., 550., 700.).to_path(0.1);
    missing.extend(Rect::new(100., 50., 500., 650.).to_path(0.1).reverse_subpaths());
    let fallback = outline(&missing)?;
    let mut bounds = fallback.bbox;
    // Every glyph in the order of its number, for the vertical metrics.
    let measure = |character, width, bbox: Bbox, top| Measured { character, width, bounds: (bbox != Bbox::default()).then_some(bbox), top };
    let mut measured = vec![measure(None, 600, bounds, None), measure(Some(' '), authored.space_advance, Bbox::default(), None)];
    builder.add_glyph(&fallback).and_then(|b| b.add_glyph(&Glyph::Empty)).map_err(|e| e.to_string())?;
    let mut points = 8;
    let mut contours = 2;
    let mut right = 600 - bounds.x_max;
    let mut cff_glyphs = Vec::new();
    let (mut cap_top, mut x_top) = (None, None);
    for (&ch, (path, width)) in letters.iter() {
        let offset = letters.plan.bearing_offset(ch);
        let bbox = if cff && letters.plan.is_variable() {
            crate::formats::positioned_cubic_outline(path, offset).map_err(|e| format!("{e}\n{ch}"))?.1
        } else if cff {
            let (bbox, program) = crate::formats::cff_glyph(path, *width, offset).map_err(|e| format!("{e}\n{ch}"))?;
            cff_glyphs.push((crate::formats::glyph_name(ch), program));
            bbox
        } else {
            let g = crate::opentype::base_outline(letters, ch).map_err(|e| format!("{e}\n{ch}"))?;
            points = points.max(g.contours.iter().map(|c| c.len()).sum::<usize>());
            contours = contours.max(g.contours.len());
            builder.add_glyph(&g).map_err(|e| e.to_string())?;
            g.bbox
        };
        bounds = bounds.union(bbox);
        // Unset cap and x-heights take the tops of the H and x glyphs.
        match ch {
            'H' if bbox.y_max > 0 => cap_top = Some(bbox.y_max),
            'x' if bbox.y_max > 0 => x_top = Some(bbox.y_max),
            _ => {}
        }
        right = right.min((*width as i16).saturating_sub(bbox.x_max));
        ids.insert(ch, metrics.len() as u16);
        metrics.push(LongMetric::new(*width, bbox.x_min));
        let top = letters.plan.vertical_writing.as_ref().map_or(Ok(None), |vertical| vertical.own_top(ch, path))?;
        measured.push(measure(Some(ch), *width, bbox, top));
    }
    let mut named_ids = BTreeMap::new();
    for (name, (path, width)) in &letters.named_glyphs {
        let bbox = if cff && letters.plan.is_variable() {
            crate::formats::positioned_cubic_outline(path, 0).map_err(|error| format!("{error}\n{name}"))?.1
        } else if cff {
            let (bbox, program) = crate::formats::cff_glyph(path, *width, 0).map_err(|error| format!("{error}\n{name}"))?;
            cff_glyphs.push((name.clone(), program));
            bbox
        } else {
            let glyph = outline(path).map_err(|error| format!("{error}\n{name}"))?;
            points = points.max(glyph.contours.iter().map(|contour| contour.len()).sum::<usize>());
            contours = contours.max(glyph.contours.len());
            builder.add_glyph(&glyph).map_err(|error| error.to_string())?;
            glyph.bbox
        };
        bounds = bounds.union(bbox);
        right = right.min((*width as i16).saturating_sub(bbox.x_max));
        named_ids.insert(name.clone(), metrics.len() as u16);
        metrics.push(LongMetric::new(*width, bbox.x_min));
        measured.push(measure(None, *width, bbox, None));
    }
    let count = metrics.len() as u16;
    let (glyf, loca, format) = builder.build();
    let mut mapped = ids.clone();
    mapped.entry('\u{a0}').or_insert(1);
    let mut cmap = Cmap::from_mappings(mapped.iter().map(|(&c, &id)| (c, GlyphId::new(id.into())))).map_err(|e| format!("{e:?}"))?;
    if supplementary_metadata && !ids.keys().any(|&ch| ch > '\u{ffff}') {
        let mut groups: Vec<SequentialMapGroup> = Vec::new();
        for (&ch, &id) in &mapped {
            let code = u32::from(ch);
            let id = u32::from(id);
            if let Some(group) = groups.last_mut()
                && group.end_char_code + 1 == code
                && group.start_glyph_id + code - group.start_char_code == id
            {
                group.end_char_code = code;
            } else {
                groups.push(SequentialMapGroup::new(code, code, id));
            }
        }
        let full = CmapSubtable::format_12(0, groups);
        cmap.encoding_records.insert(1, EncodingRecord::new(PlatformId::Unicode, 4, full.clone()));
        cmap.encoding_records.push(EncodingRecord::new(PlatformId::Windows, 10, full));
    }
    add_variation_cmap(&mut cmap, &mapped, &named_ids, count, &letters.plan.variation_sequences)?;
    for record in &cmap.encoding_records {
        if let write_fonts::tables::cmap::CmapSubtable::Format4(table) = &*record.subtable
            && 16 + 8 * table.end_code.len() + 2 * table.glyph_id_array.len() > usize::from(u16::MAX)
        {
            return Err("Use fewer separate Unicode ranges for this font.".into());
        }
    }
    // OpenType dates count seconds from 1904. Use the Unix epoch when the host has no clock.
    let date = write_fonts::types::LongDateTime::new(timestamp.unwrap_or_default().saturating_add(2_082_844_800));
    let mut flags = Flags::empty();
    if web {
        flags |= Flags::LOSSLESS_TRANSFORMED_FONT_DATA;
    }
    if letters.plan.is_variable() {
        flags |= Flags::LSB_AT_X_0;
    }
    let (mac_style, mut selection) = style_flags(style);
    let head = Head {
        flags,
        mac_style,
        created: date,
        modified: date,
        font_revision: Fixed::from_f64(f64::from(major) + f64::from(minor) / 1000.),
        units_per_em: 1000,
        lowest_rec_ppem: 8,
        index_to_loc_format: if cff { 0 } else { format as i16 },
        x_min: bounds.x_min,
        x_max: bounds.x_max,
        y_min: bounds.y_min,
        y_max: bounds.y_max,
        ..Default::default()
    };
    let angle = letters.plan.italic_angle;
    let (caret_rise, caret_run) = if angle == 0 { (1, 0) } else { (1000, (1000. * (-f64::from(angle)).to_radians().tan()).round() as i16) };
    let hhea = Hhea {
        ascender: ascent.into(),
        descender: descent.into(),
        line_gap: authored.line_gap.into(),
        caret_slope_rise: caret_rise,
        caret_slope_run: caret_run,
        number_of_h_metrics: count,
        advance_width_max: metrics.iter().map(|m| m.advance).max().unwrap_or(600).into(),
        min_left_side_bearing: bounds.x_min.into(),
        min_right_side_bearing: right.into(),
        x_max_extent: bounds.x_max.into(),
        ..Default::default()
    };
    let avg = metrics.iter().map(|m| u32::from(m.advance)).sum::<u32>() / u32::from(count);
    let ranges = unicode_ranges(ids.keys().copied().chain(['\u{a0}']));
    let code_pages = windows_code_pages(&ids);
    let kern_context = if pairs.trim().is_empty() && letters.plan.kerning_classes.pairs.is_empty() { 1 } else { 2 };
    let typographic = authored.has_typographic_override();
    let extended = typographic || authored.cap_height.is_some() || authored.x_height.is_some();
    if typographic {
        selection.insert(SelectionFlags::USE_TYPO_METRICS);
    }
    let os = Os2 {
        x_avg_char_width: avg as i16,
        us_weight_class: if style.bold() { 700 } else { 400 },
        us_width_class: 5,
        fs_type: letters.plan.metadata.fs_type,
        ach_vend_id: Tag::new(b"NONE"),
        fs_selection: selection,
        us_first_char_index: 32,
        us_last_char_index: ids.keys().next_back().map_or(0xa0, |&c| (c as u32).clamp(0xa0, 0xffff) as u16),
        s_typo_ascender: ascent,
        s_typo_descender: descent,
        s_typo_line_gap: authored.line_gap,
        us_win_ascent: bounds.y_max.max(ascent) as u16,
        us_win_descent: bounds.y_min.min(descent).unsigned_abs(),
        ul_code_page_range_1: (extended || code_pages != 0).then_some(code_pages),
        ul_code_page_range_2: (extended || code_pages != 0).then_some(0),
        sx_height: extended.then_some(authored.x_height.or(x_top).unwrap_or(0)),
        s_cap_height: extended.then_some(authored.cap_height.or(cap_top).unwrap_or(0)),
        us_default_char: extended.then_some(0),
        us_break_char: extended.then_some(32),
        us_max_context: extended.then_some(letters.plan.max_context().max(kern_context).min(usize::from(u16::MAX)) as u16),
        ul_unicode_range_1: ranges[0],
        ul_unicode_range_2: ranges[1],
        ul_unicode_range_3: ranges[2],
        ul_unicode_range_4: ranges[3],
        ..Default::default()
    };
    let post = post_table(letters, cff);
    let maxp = Maxp {
        num_glyphs: count,
        max_points: Some(points as u16),
        max_contours: Some(contours as u16),
        max_composite_points: Some(0),
        max_composite_contours: Some(0),
        max_zones: Some(1),
        max_twilight_points: Some(0),
        max_storage: Some(0),
        max_function_defs: Some(0),
        max_instruction_defs: Some(0),
        max_stack_elements: Some(0),
        max_size_of_instructions: Some(0),
        max_component_elements: Some(0),
        max_component_depth: Some(0),
    };
    let mut font = FontBuilder::new();
    let gdef = crate::opentype::add_tables(&mut font, &mut name, letters, &ids, &named_ids, cff)?;
    crate::svg_glyphs::add_table(&mut font, letters, &ids, flavor)?;
    name.name_record.sort();
    font.add_table(&head)
        .and_then(|f| f.add_table(&hhea))
        .and_then(|f| f.add_table(&Hmtx::new(metrics, vec![])))
        .and_then(|f| f.add_table(&os))
        .and_then(|f| f.add_table(&post))
        .and_then(|f| f.add_table(&cmap))
        .map_err(|e| e.to_string())?;
    font.add_raw(Tag::new(b"name"), letters.plan.metadata.name_table(&name)?);
    if cff {
        font.add_table(&Maxp::new(count)).map_err(|e| e.to_string())?;
        if !letters.plan.is_variable() {
            let bbox = [bounds.x_min, bounds.y_min, bounds.x_max, bounds.y_max];
            font.add_raw(Tag::new(b"CFF "), crate::formats::cff_data(cff_glyphs, family, bbox, letters)?);
        }
    } else {
        font.add_table(&maxp).and_then(|f| f.add_table(&glyf)).and_then(|f| f.add_table(&loca)).map_err(|e| e.to_string())?;
    }
    if let Some(vertical) = &letters.plan.vertical_writing {
        vertical.add_tables(&mut font, letters.baseline, &measured, cff)?;
    }
    add_positioning(&mut font, &ids, pairs, &letters.plan, gdef)?;
    let bytes = font.build();
    ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// The tables that a WOFF2 directory names by number, from 0 (<https://www.w3.org/TR/WOFF2/#table_dir_format>).
const WOFF2_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT",
    b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH",
    b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar",
    b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat", b"Gloc", b"Feat", b"Sill",
];

fn woff2(ttf: &[u8], (major, minor): (u16, u16)) -> Result<Vec<u8>, String> {
    let invalid = "Invalid TrueType table directory.";
    let count = u16::from_be_bytes(ttf.get(4..6).ok_or(invalid)?.try_into().map_err(|_| invalid)?);
    let mut out = vec![0; 48];
    out[..4].copy_from_slice(b"wOF2");
    out[4..8].copy_from_slice(&ttf[..4]);
    out[12..14].copy_from_slice(&count.to_be_bytes());
    out[16..20].copy_from_slice(&u32::try_from(ttf.len()).map_err(|_| invalid)?.to_be_bytes());
    out[24..26].copy_from_slice(&major.to_be_bytes());
    out[26..28].copy_from_slice(&minor.to_be_bytes());
    use std::io::Read;
    let mut tables: Box<dyn Read + '_> = Box::new(std::io::empty());
    for row in ttf.get(12..12 + 16 * usize::from(count)).ok_or(invalid)?.as_chunks::<16>().0 {
        let offset = u32::from_be_bytes(row[8..12].try_into().map_err(|_| invalid)?) as usize;
        let len = u32::from_be_bytes(row[12..].try_into().map_err(|_| invalid)?);
        let index = WOFF2_TAGS.iter().position(|tag| row.starts_with(*tag)).unwrap_or(WOFF2_TAGS.len()) as u8;
        // The glyph tables are stored as they are, which is their transform version 3.
        let transform = if matches!(&row[..4], b"glyf" | b"loca") { 0xc0 } else { 0 };
        out.push(transform | index);
        if index == 63 {
            out.extend_from_slice(&row[..4]);
        }
        for shift in [28, 21, 14, 7, 0] {
            if shift == 0 || len >> shift != 0 {
                out.push(((len >> shift) & 127) as u8 | if shift == 0 { 0 } else { 128 });
            }
        }
        let table = ttf.get(offset..offset.checked_add(len as usize).ok_or(invalid)?).ok_or(invalid)?;
        tables = Box::new(tables.chain(table));
    }
    let start = out.len();
    let params = brotli::enc::BrotliEncoderParams { quality: 5, ..Default::default() };
    brotli::BrotliCompress(&mut tables, &mut out, &params).map_err(|e| e.to_string())?;
    let size = u32::try_from(out.len() - start).map_err(|_| invalid)?;
    out[20..24].copy_from_slice(&size.to_be_bytes());
    out.resize(out.len().next_multiple_of(4), 0);
    let total = u32::try_from(out.len()).map_err(|_| invalid)?;
    out[8..12].copy_from_slice(&total.to_be_bytes());
    Ok(out)
}

fn windows_code_pages(ids: &BTreeMap<char, u16>) -> u32 {
    use encoding_rs::{
        WINDOWS_874, WINDOWS_1250, WINDOWS_1251, WINDOWS_1252, WINDOWS_1253, WINDOWS_1254, WINDOWS_1255, WINDOWS_1256, WINDOWS_1257, WINDOWS_1258,
    };
    [
        (0, WINDOWS_1252),
        (1, WINDOWS_1250),
        (2, WINDOWS_1251),
        (3, WINDOWS_1253),
        (4, WINDOWS_1254),
        (5, WINDOWS_1255),
        (6, WINDOWS_1256),
        (7, WINDOWS_1257),
        (8, WINDOWS_1258),
        (16, WINDOWS_874),
    ]
    .into_iter()
    .filter(|&(_, encoding)| {
        (0x20_u8..=u8::MAX).all(|byte| {
            encoding
                .decode_without_bom_handling_and_without_replacement(&[byte])
                .is_none_or(|decoded| decoded.chars().all(|ch| ch.is_control() || matches!(ch, ' ' | '\u{a0}') || ids.contains_key(&ch)))
        })
    })
    .fold(0, |bits, (bit, _)| bits | (1 << bit))
}

fn unicode_ranges(chars: impl Iterator<Item = char>) -> [u32; 4] {
    const BLOCKS: &[(u32, u32, usize)] = &[
        (0x0, 0x7f, 0),
        (0x80, 0xff, 1),
        (0x100, 0x17f, 2),
        (0x180, 0x24f, 3),
        (0x250, 0x2af, 4),
        (0x1d00, 0x1d7f, 4),
        (0x1d80, 0x1dbf, 4),
        (0x2b0, 0x2ff, 5),
        (0xa700, 0xa71f, 5),
        (0x300, 0x36f, 6),
        (0x1dc0, 0x1dff, 6),
        (0x370, 0x3ff, 7),
        (0x2c80, 0x2cff, 8),
        (0x400, 0x4ff, 9),
        (0x500, 0x52f, 9),
        (0x2de0, 0x2dff, 9),
        (0xa640, 0xa69f, 9),
        (0x530, 0x58f, 10),
        (0x590, 0x5ff, 11),
        (0xa500, 0xa63f, 12),
        (0x600, 0x6ff, 13),
        (0x750, 0x77f, 13),
        (0x7c0, 0x7ff, 14),
        (0x900, 0x97f, 15),
        (0x980, 0x9ff, 16),
        (0xa00, 0xa7f, 17),
        (0xa80, 0xaff, 18),
        (0xb00, 0xb7f, 19),
        (0xb80, 0xbff, 20),
        (0xc00, 0xc7f, 21),
        (0xc80, 0xcff, 22),
        (0xd00, 0xd7f, 23),
        (0xe00, 0xe7f, 24),
        (0xe80, 0xeff, 25),
        (0x10a0, 0x10ff, 26),
        (0x2d00, 0x2d2f, 26),
        (0x1b00, 0x1b7f, 27),
        (0x1100, 0x11ff, 28),
        (0x1e00, 0x1eff, 29),
        (0x2c60, 0x2c7f, 29),
        (0xa720, 0xa7ff, 29),
        (0x1f00, 0x1fff, 30),
        (0x2000, 0x206f, 31),
        (0x2e00, 0x2e7f, 31),
        (0x2070, 0x209f, 32),
        (0x20a0, 0x20cf, 33),
        (0x20d0, 0x20ff, 34),
        (0x2100, 0x214f, 35),
        (0x2150, 0x218f, 36),
        (0x2190, 0x21ff, 37),
        (0x27f0, 0x27ff, 37),
        (0x2900, 0x297f, 37),
        (0x2b00, 0x2bff, 37),
        (0x2200, 0x22ff, 38),
        (0x2a00, 0x2aff, 38),
        (0x27c0, 0x27ef, 38),
        (0x2980, 0x29ff, 38),
        (0x2300, 0x23ff, 39),
        (0x2400, 0x243f, 40),
        (0x2440, 0x245f, 41),
        (0x2460, 0x24ff, 42),
        (0x2500, 0x257f, 43),
        (0x2580, 0x259f, 44),
        (0x25a0, 0x25ff, 45),
        (0x2600, 0x26ff, 46),
        (0x2700, 0x27bf, 47),
        (0x3000, 0x303f, 48),
        (0x3040, 0x309f, 49),
        (0x30a0, 0x30ff, 50),
        (0x31f0, 0x31ff, 50),
        (0x3100, 0x312f, 51),
        (0x31a0, 0x31bf, 51),
        (0x3130, 0x318f, 52),
        (0xa840, 0xa87f, 53),
        (0x3200, 0x32ff, 54),
        (0x3300, 0x33ff, 55),
        (0xac00, 0xd7af, 56),
        (0x10900, 0x1091f, 58),
        (0x4e00, 0x9fff, 59),
        (0x2e80, 0x2eff, 59),
        (0x2f00, 0x2fdf, 59),
        (0x2ff0, 0x2fff, 59),
        (0x3400, 0x4dbf, 59),
        (0x20000, 0x2a6df, 59),
        (0x3190, 0x319f, 59),
        (0xe000, 0xf8ff, 60),
        (0x31c0, 0x31ef, 61),
        (0xf900, 0xfaff, 61),
        (0x2f800, 0x2fa1f, 61),
        (0xfb00, 0xfb4f, 62),
        (0xfb50, 0xfdff, 63),
        (0xfe20, 0xfe2f, 64),
        (0xfe10, 0xfe1f, 65),
        (0xfe30, 0xfe4f, 65),
        (0xfe50, 0xfe6f, 66),
        (0xfe70, 0xfeff, 67),
        (0xff00, 0xffef, 68),
        (0xfff0, 0xffff, 69),
        (0xf00, 0xfff, 70),
        (0x700, 0x74f, 71),
        (0x780, 0x7bf, 72),
        (0xd80, 0xdff, 73),
        (0x1000, 0x109f, 74),
        (0x1200, 0x137f, 75),
        (0x1380, 0x139f, 75),
        (0x2d80, 0x2ddf, 75),
        (0x13a0, 0x13ff, 76),
        (0x1400, 0x167f, 77),
        (0x1680, 0x169f, 78),
        (0x16a0, 0x16ff, 79),
        (0x1780, 0x17ff, 80),
        (0x19e0, 0x19ff, 80),
        (0x1800, 0x18af, 81),
        (0x2800, 0x28ff, 82),
        (0xa000, 0xa48f, 83),
        (0xa490, 0xa4cf, 83),
        (0x1700, 0x171f, 84),
        (0x1720, 0x173f, 84),
        (0x1740, 0x175f, 84),
        (0x1760, 0x177f, 84),
        (0x10300, 0x1032f, 85),
        (0x10330, 0x1034f, 86),
        (0x10400, 0x1044f, 87),
        (0x1d000, 0x1d0ff, 88),
        (0x1d100, 0x1d1ff, 88),
        (0x1d200, 0x1d24f, 88),
        (0x1d400, 0x1d7ff, 89),
        (0xf0000, 0xffffd, 90),
        (0x100000, 0x10fffd, 90),
        (0xfe00, 0xfe0f, 91),
        (0xe0100, 0xe01ef, 91),
        (0xe0000, 0xe007f, 92),
        (0x1900, 0x194f, 93),
        (0x1950, 0x197f, 94),
        (0x1980, 0x19df, 95),
        (0x1a00, 0x1a1f, 96),
        (0x2c00, 0x2c5f, 97),
        (0x2d30, 0x2d7f, 98),
        (0x4dc0, 0x4dff, 99),
        (0xa800, 0xa82f, 100),
        (0x10000, 0x1007f, 101),
        (0x10080, 0x100ff, 101),
        (0x10100, 0x1013f, 101),
        (0x10140, 0x1018f, 102),
        (0x10380, 0x1039f, 103),
        (0x103a0, 0x103df, 104),
        (0x10450, 0x1047f, 105),
        (0x10480, 0x104af, 106),
        (0x10800, 0x1083f, 107),
        (0x10a00, 0x10a5f, 108),
        (0x1d300, 0x1d35f, 109),
        (0x12000, 0x123ff, 110),
        (0x12400, 0x1247f, 110),
        (0x1d360, 0x1d37f, 111),
        (0x1b80, 0x1bbf, 112),
        (0x1c00, 0x1c4f, 113),
        (0x1c50, 0x1c7f, 114),
        (0xa880, 0xa8df, 115),
        (0xa900, 0xa92f, 116),
        (0xa930, 0xa95f, 117),
        (0xaa00, 0xaa5f, 118),
        (0x10190, 0x101cf, 119),
        (0x101d0, 0x101ff, 120),
        (0x102a0, 0x102df, 121),
        (0x10280, 0x1029f, 121),
        (0x10920, 0x1093f, 121),
        (0x1f030, 0x1f09f, 122),
        (0x1f000, 0x1f02f, 122),
    ];
    let mut result = [0; 4];
    for c in chars.map(u32::from) {
        if c > 0xffff {
            result[1] |= 1 << 25;
        }
        for &(start, end, bit) in BLOCKS {
            if (start..=end).contains(&c) {
                result[bit / 32] |= 1 << (bit % 32);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Shape;

    #[test]
    fn built_in_glyph_names_are_reserved_without_any_nominal_glyphs() -> Result<(), String> {
        for name in [".notdef", "space", "uni0020"] {
            assert!(is_reserved_glyph_name(name));
            assert!(validate_named_glyph_names([], [name]).is_err());
        }
        assert!(!is_reserved_glyph_name("uni0041"));
        validate_named_glyph_names([], ["uni0041", "space.alt"])?;
        assert!(validate_named_glyph_names(['A'], ["uni0041"]).is_err());
        Ok(())
    }

    #[test]
    fn windows_code_page_requires_printable_repertoire() {
        let mut ids: BTreeMap<_, _> = ('!'..='~')
            .chain('\u{a1}'..='\u{ff}')
            .chain("€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ".chars())
            .enumerate()
            .map(|(i, ch)| (ch, i as u16 + 2))
            .collect();
        assert_eq!(windows_code_pages(&ids) & 0b101, 0b001);
        ids.remove(&'€');
        assert_eq!(windows_code_pages(&ids) & 1, 0);
    }

    #[test]
    fn web_font_preserves_the_true_type_table_stream() -> Result<(), String> {
        let path = Rect::new(0., 0., 500., 700.).to_path(0.1);
        let ttf = sfnt(&Letters::from([('A', (path, 550))]), "Sample", "AA -20", Flavor::Web, None)?;
        let web = woff2(&ttf, (1, 0))?;
        assert_eq!(&web[..4], b"wOF2");
        assert_eq!(u32::from_be_bytes(web[8..12].try_into().map_err(|_| "size")?) as usize, web.len());
        let count = u16::from_be_bytes([web[12], web[13]]) as usize;
        let mut pos = 48;
        let mut expected = Vec::new();
        for row in ttf[12..12 + 16 * count].as_chunks::<16>().0 {
            let offset = u32::from_be_bytes(row[8..12].try_into().map_err(|_| "offset")?) as usize;
            let len = u32::from_be_bytes(row[12..].try_into().map_err(|_| "length")?) as usize;
            expected.extend_from_slice(&ttf[offset..offset + len]);
            pos += if web[pos] & 63 == 63 { 5 } else { 1 };
            let mut decoded = 0;
            loop {
                let byte = web[pos];
                pos += 1;
                decoded = (decoded << 7) | usize::from(byte & 127);
                if byte < 128 {
                    break;
                }
            }
            assert_eq!(decoded, len);
        }
        let mut actual = Vec::new();
        brotli::BrotliDecompress(&mut &web[pos..], &mut actual).map_err(|e| e.to_string())?;
        assert_eq!(actual, expected);
        Ok(())
    }

    /// The directory numbers the tables that the WOFF2 specification lists and spells out the others.
    #[test]
    fn a_web_font_names_known_tables_by_number() -> Result<(), String> {
        let tags = [b"COLR", b"CPAL", b"HVAR", b"SVG ", b"glyf"];
        let mut font = vec![0, 1, 0, 0, 0, tags.len() as u8, 0, 0, 0, 0, 0, 0];
        for tag in tags {
            font.extend(tag);
            // An empty table: the checksum, the offset and the length.
            font.extend([0; 12]);
        }
        let web = woff2(&font, (1, 0))?;
        assert!(web[48..].starts_with(b"\x22\0\x23\0\x3fHVAR\0\x24\0\xca\0"), "{:?}", &web[48..]);
        Ok(())
    }

    #[test]
    fn exported_variation_sequences_resolve_named_glyphs_and_defaults() -> Result<(), String> {
        use crate::opentype::{Features, VariationSequence};
        let nominal = Rect::new(40., 0., 240., 400.).to_path(0.1);
        let alternate = Rect::new(70., 0., 470., 600.).to_path(0.1);
        let mut letters = Letters::from([('A', (nominal, 500))]);
        letters.named_glyphs.insert("A.alt".into(), (alternate, 700));
        let features = Features {
            variation_sequences: vec![
                VariationSequence { base: 'A', selector: '\u{FE00}', glyph: None },
                VariationSequence { base: 'A', selector: '\u{FE01}', glyph: Some("A.alt".into()) },
                VariationSequence { base: '\u{20000}', selector: '\u{E0100}', glyph: Some("A.alt".into()) },
            ],
            ..Default::default()
        };
        features.apply(&mut letters)?;
        for bytes in [compile(&letters, "Variation Test", "", None)?, compile_otf(&letters, "Variation Test", "", None)?] {
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let a = face.glyph_index('A').ok_or("Missing nominal glyph")?;
            let alt = face.glyph_variation_index('A', '\u{FE01}').ok_or("Missing alternate glyph")?;
            assert_eq!(face.glyph_variation_index('A', '\u{FE00}'), Some(a));
            assert_eq!(face.glyph_variation_index('\u{20000}', '\u{E0100}'), Some(alt));
            assert_ne!(a, alt);
            assert!(face.glyph_index('\u{20000}').is_none());
            assert_eq!(face.glyph_hor_advance(a), Some(500));
            assert_eq!(face.glyph_hor_advance(alt), Some(700));
            assert_eq!(face.glyph_bounding_box(alt).map(|bounds| (bounds.x_min, bounds.x_max, bounds.y_max)), Some((70, 470, 600)));
        }
        let variable = Features { width_axis: true, ..features.clone() };
        variable.apply(&mut letters)?;
        for bytes in [compile(&letters, "Variable Variation Test", "", None)?, compile_otf(&letters, "Variable Variation Test", "", None)?] {
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let alt = face.glyph_variation_index('A', '\u{FE01}').ok_or("Missing variable alternate")?;
            assert!(face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).is_some());
            assert_eq!(face.glyph_hor_advance(alt), Some(525));
        }
        // A fractional outline that survives nominal quantization must also survive at the
        // narrow endpoint. Scaling the raw fractions first would collapse both x coordinates.
        for (left, right) in [(1.34, 1.51), (2., 3.), (-3., -2.)] {
            letters.named_glyphs.insert("A.alt".into(), (Rect::new(left, 0., right, 700.).to_path(0.1), 700));
            let bytes = compile_otf(&letters, "Narrow Variation Test", "", None)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let alt = face.glyph_variation_index('A', '\u{FE01}').ok_or("Missing narrow alternate")?;
            assert_eq!(face.glyph_index_by_name("A.alt"), Some(alt));
            assert!(face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).is_some());
            assert_eq!(face.glyph_hor_advance(alt), Some(525));
            assert!(face.glyph_bounding_box(alt).is_some_and(|bounds| bounds.x_max > bounds.x_min), "{left} to {right}");
        }

        let invalid = Features {
            variation_sequences: vec![VariationSequence { base: 'A', selector: '\u{FE00}', glyph: Some("missing".into()) }],
            ..Default::default()
        };
        assert!(invalid.apply(&mut letters).is_err());
        Ok(())
    }
    #[test]
    fn exported_font_maps_unicode_and_preserves_metrics_and_pairs() -> Result<(), String> {
        let path = Rect::new(40., 0., 540., 700.).to_path(0.1);
        let letters = Letters::from([('A', (path.clone(), 620)), ('🦀', (path, 800))]);
        let bytes = compile(&letters, "Test Face", "A🦀 -45", None)?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let a = face.glyph_index('A').ok_or("Missing A")?;
        let crab = face.glyph_index('🦀').ok_or("Missing crab")?;
        assert_eq!(face.glyph_hor_advance(a), Some(620));
        assert!(face.tables().gpos.is_some());
        assert_eq!(face.glyph_bounding_box(crab).map(|b| (b.x_min, b.y_max)), Some((40, 700)));
        assert_eq!(face.tables().kern.and_then(|k| k.subtables.into_iter().next()).and_then(|t| t.glyphs_kerning(a, crab)), Some(-45));
        assert!(compile(&letters, "Test Face", "AZ -10", None).is_err());
        assert!(compile(&letters, "Test Face", "AA 2,AA 3", None).is_err());
        assert!(compile(&letters, "", "", None).is_err());
        Ok(())
    }
}
