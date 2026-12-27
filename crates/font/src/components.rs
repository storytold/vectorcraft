//! Composed glyphs, and the anchors that combining marks attach by.

use crate::design::Letters;
use crate::opentype::rules;
use craft_geom::{Affine, BezPath, FillRule, PathData};
use std::collections::{BTreeMap, BTreeSet};
use vectorcraft_text::retype::is_nonspacing_mark;
use write_fonts::{
    tables::{
        gdef::MarkGlyphSets,
        gpos::{
            AnchorTable, BaseArray, BaseRecord, Mark2Array, Mark2Record, MarkArray, MarkBasePosFormat1, MarkMarkPosFormat1, MarkRecord,
            PositionLookup,
        },
        layout::{ClassDef, Lookup, LookupFlag},
    },
    types::GlyphId16,
};

type Coordinate = [i16; 2];
type Glyph = (BezPath, u16);

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum AnchorClass {
    Top,
    Bottom,
}

impl AnchorClass {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }
}

/// The anchors that combining marks and the glyphs under them attach by.
#[derive(Default)]
pub struct Anchors {
    bases: BTreeMap<char, BTreeMap<AnchorClass, Coordinate>>,
    marks: BTreeMap<char, (AnchorClass, Coordinate)>,
}

impl Anchors {
    /// Whether the font positions any combining mark.
    pub fn positions_marks(&self) -> bool {
        !self.active_classes().is_empty()
    }

    pub(crate) fn positioned_scripts(&self) -> impl Iterator<Item = write_fonts::types::Tag> + '_ {
        self.bases.keys().copied().map(crate::opentype::script_tag)
    }

    /// Whether `ch` is a combining mark that attaches to a base glyph, directly or stacked on another mark.
    pub fn attaches(&self, ch: char) -> bool {
        is_nonspacing_mark(ch) && self.marks.get(&ch).is_some_and(|(class, _)| self.reached_classes().contains(class))
    }

    /// Whether `ch` is a combining mark that the font does not use as a base glyph. A mark with only base anchors is a
    /// base glyph, and one with a mark anchor as well stays a mark that others stack on.
    pub fn is_mark(&self, ch: char) -> bool {
        is_nonspacing_mark(ch) && (self.marks.contains_key(&ch) || !self.bases.contains_key(&ch))
    }

    /// Whether custom metrics of `ch` need an advance of 0: shaping gives every combining mark a zero advance in a font
    /// that positions marks.
    pub(crate) fn needs_zero_advance(&self, ch: char) -> bool {
        self.is_mark(ch) && self.positions_marks()
    }

    pub(crate) fn check_weight_anchors(&self, base: char, master: char, check_horizontal: bool) -> Result<(), String> {
        let active = self.active_classes();
        let moves = |regular: &Coordinate, heavy: &Coordinate| regular[1] != heavy[1] || check_horizontal && regular[0] != heavy[0];
        let role = |ch| {
            let base = self.bases.get(&ch).is_some_and(|anchors| anchors.keys().any(|class| active.contains(class)));
            let mark = is_nonspacing_mark(ch) && self.marks.get(&ch).is_some_and(|(class, _)| active.contains(class));
            (base, mark)
        };
        let (regular_role, heavy_role) = (role(base), role(master));
        let different_roles = regular_role != (false, false) && heavy_role != (false, false) && regular_role != heavy_role;
        let moving_base = self.bases.get(&base).zip(self.bases.get(&master)).is_some_and(|(regular, heavy)| {
            let regular = regular.iter().filter(|(class, _)| active.contains(class)).collect::<Vec<_>>();
            let heavy = heavy.iter().filter(|(class, _)| active.contains(class)).collect::<Vec<_>>();
            !regular.is_empty()
                && !heavy.is_empty()
                && (regular.len() != heavy.len()
                    || regular.into_iter().zip(heavy).any(|((class, point), (other_class, other))| class != other_class || moves(point, other)))
        });
        let moving_mark = regular_role.1
            && heavy_role.1
            && self.marks.get(&base).zip(self.marks.get(&master)).is_some_and(|((class, regular), (heavy_class, heavy))| {
                active.contains(class) && active.contains(heavy_class) && (class != heavy_class || moves(regular, heavy))
            });
        if different_roles || moving_base || moving_mark {
            return Err(format!("Use matching anchors on the glyph and its weight master.\n{base}={master}"));
        }
        Ok(())
    }

    pub(crate) fn validate_export(&self) -> Result<(), String> {
        self.unmatched_marks().next().map_or(Ok(()), |(_, error)| Err(error))
    }

    /// Each combining mark with an anchor that no base glyph, and no mark that reaches one, has a base anchor for, with the
    /// error export gives for it.
    pub fn unmatched_marks(&self) -> impl Iterator<Item = (char, String)> + '_ {
        let reached = self.reached_classes();
        let unmatched = self.marks.iter().filter(move |&(&ch, (class, _))| is_nonspacing_mark(ch) && !reached.contains(class));
        unmatched.map(|(&ch, _)| ch).map(|ch| (ch, format!("Add a matching base anchor for this combining mark.\n{ch}")))
    }

    /// Whether `ch` is a combining mark with a mark anchor. Base anchors on it hold the marks that stack on it.
    fn is_anchored_mark(&self, ch: char) -> bool {
        is_nonspacing_mark(ch) && self.marks.contains_key(&ch)
    }

    /// The glyphs with base anchors that are not marks themselves.
    fn base_glyphs(&self) -> impl Iterator<Item = (&char, &BTreeMap<AnchorClass, Coordinate>)> {
        self.bases.iter().filter(|&(&ch, _)| !self.is_anchored_mark(ch))
    }

    /// The marks that also have base anchors, for the marks that stack on them.
    fn stacking_marks(&self) -> impl Iterator<Item = (&char, &BTreeMap<AnchorClass, Coordinate>)> {
        self.bases.iter().filter(|&(&ch, _)| self.is_anchored_mark(ch))
    }

    /// The classes that a mark can attach by: those of the base glyphs, and those of the marks that attach to a base
    /// glyph directly or through other marks.
    fn reached_classes(&self) -> BTreeSet<AnchorClass> {
        let mut reached: BTreeSet<_> = self.base_glyphs().flat_map(|(_, points)| points.keys().copied()).collect();
        loop {
            let before = reached.len();
            for (ch, points) in self.stacking_marks() {
                if self.marks.get(ch).is_some_and(|(class, _)| reached.contains(class)) {
                    reached.extend(points.keys().copied());
                }
            }
            if reached.len() == before {
                return reached;
            }
        }
    }

    /// The classes that at least one combining mark attaches by.
    fn active_classes(&self) -> Vec<AnchorClass> {
        let used = |class: &AnchorClass| self.marks.iter().any(|(&ch, (kind, _))| kind == class && is_nonspacing_mark(ch));
        self.reached_classes().into_iter().filter(used).collect()
    }

    fn attachment(&self, base: char, mark: char) -> Option<(Coordinate, Coordinate)> {
        let &(class, mark) = self.marks.get(&mark)?;
        Some((*self.bases.get(&base)?.get(&class)?, mark))
    }

    /// The one of `parts` that `mark` stacks on when it follows them in a recipe. As in shaped text, only the closest
    /// combining mark with an anchor of the same class counts, and only when that is a base anchor.
    fn stacked_on(&self, parts: &[(char, Coordinate)], mark: char) -> Option<(char, Coordinate)> {
        let class = self.marks.get(&mark)?.0;
        let holds = |ch: char| self.bases.get(&ch).is_some_and(|points| points.contains_key(&class));
        let attaches_by_class = |ch: char| self.marks.get(&ch).is_some_and(|(kind, _)| *kind == class);
        let closest = parts.iter().rev().find(|&&(ch, _)| self.is_anchored_mark(ch) && (holds(ch) || attaches_by_class(ch)));
        closest.copied().filter(|&(ch, _)| holds(ch))
    }

    pub(crate) fn positioning(&self, ids: &BTreeMap<char, u16>) -> Option<MarkPositioning> {
        let active = self.active_classes();
        if active.is_empty() {
            return None;
        }
        let glyph_id = |ch: &char| GlyphId16::new(ids[ch]);
        let anchor = |[x, y]: Coordinate| AnchorTable::format_1(x, y);
        // The marks that attach by one of `classes`, each with its place in that list.
        let mark_table = |classes: &[AnchorClass]| {
            let (glyphs, records): (Vec<_>, Vec<_>) = self
                .marks
                .iter()
                .filter(|&(&ch, _)| is_nonspacing_mark(ch))
                .filter_map(|(ch, (class, point))| {
                    let index = classes.iter().position(|kind| kind == class)?;
                    Some((glyph_id(ch), MarkRecord::new(index as u16, anchor(*point))))
                })
                .unzip();
            (glyphs, MarkArray::new(records))
        };

        let base_classes: Vec<_> = active.iter().copied().filter(|class| self.base_glyphs().any(|(_, points)| points.contains_key(class))).collect();
        let (marks, mark_array) = mark_table(&base_classes);
        let records = self
            .base_glyphs()
            .map(|(_, points)| BaseRecord::new(base_classes.iter().map(|class| points.get(class).copied().map(anchor)).collect()))
            .collect();
        let bases = self.base_glyphs().map(|(ch, _)| glyph_id(ch)).collect();
        let table = MarkBasePosFormat1::new(marks.into_iter().collect(), bases, mark_array, BaseArray::new(records));
        let to_base = PositionLookup::MarkToBase(Lookup::new(LookupFlag::empty(), vec![table]));

        // Each class has a lookup that skips the marks with no anchor of that class, so a mark below the base does not
        // come between two marks above it.
        let mut pass = Vec::new();
        let mut glyph_sets = Vec::new();
        for class in active {
            let (holders, records): (Vec<_>, Vec<_>) = self
                .stacking_marks()
                .filter_map(|(ch, points)| Some((glyph_id(ch), Mark2Record::new(vec![Some(anchor(*points.get(&class)?))]))))
                .unzip();
            if holders.is_empty() {
                continue;
            }
            let (marks, mark_array) = mark_table(&[class]);
            let set: BTreeSet<_> = marks.iter().chain(&holders).copied().collect();
            let table = MarkMarkPosFormat1::new(marks.into_iter().collect(), holders.into_iter().collect(), mark_array, Mark2Array::new(records));
            let mut lookup = Lookup::new(LookupFlag::USE_MARK_FILTERING_SET, vec![table]);
            lookup.mark_filtering_set = Some(glyph_sets.len() as u16);
            glyph_sets.push(set.into_iter().collect());
            pass.push(PositionLookup::MarkToMark(lookup));
        }
        // A shaper can place a mark from where its parent is when the lookup runs, so a parent has to come first. The top
        // lookup runs before the bottom one. A stack that goes back from bottom to top needs another pass each time.
        let returns_to_top = self
            .stacking_marks()
            .any(|(ch, points)| points.contains_key(&AnchorClass::Top) && self.marks.get(ch).is_some_and(|(class, _)| *class == AnchorClass::Bottom));
        let to_marks = std::iter::repeat_n(pass, if returns_to_top { MARK_PASSES } else { 1 }).flatten().collect();

        let bases = self.base_glyphs().map(|(ch, _)| (glyph_id(ch), 1));
        let marks = ids.keys().filter(|&&ch| self.is_mark(ch)).map(|ch| (glyph_id(ch), 3));
        let glyph_classes = bases.chain(marks).collect();
        let glyph_sets = (!glyph_sets.is_empty()).then(|| MarkGlyphSets::new(glyph_sets));
        Some(MarkPositioning { to_base, to_marks, glyph_classes, glyph_sets })
    }
}

/// How often the mark-to-mark lookups run when a mark that attaches at the bottom holds marks at the top.
const MARK_PASSES: usize = 4;

/// The lookups that place combining marks, with the `GDEF` data that they need.
pub(crate) struct MarkPositioning {
    /// Places marks on base glyphs, for the `mark` feature.
    pub(crate) to_base: PositionLookup,
    /// Places marks on other marks, for the `mkmk` feature. Empty when no mark has a base anchor.
    pub(crate) to_marks: Vec<PositionLookup>,
    pub(crate) glyph_classes: ClassDef,
    /// The sets of marks that the lookups in `to_marks` read.
    pub(crate) glyph_sets: Option<MarkGlyphSets>,
}

fn point(text: &str) -> Option<Coordinate> {
    let (x, y) = text.split_once(':')?;
    let bound = |value: &str| value.parse::<i16>().ok().filter(|v| (-16000..=16000).contains(v));
    Some([bound(x)?, bound(y)?])
}

/// Whether the anchors entered as `bases` and `marks` make the exported font position marks. Anchors
/// that do not parse count as positioning nothing; `apply` reports their error.
pub(crate) fn anchors_position_marks(letters: &Letters, bases: &str, marks: &str) -> bool {
    let glyph = |text: &str| glyph_character(text).filter(|ch| letters.contains_key(ch)).ok_or_else(String::new);
    read_anchors(bases, marks, &glyph).is_ok_and(|anchors| anchors.positions_marks())
}

fn read_anchors(bases: &str, marks: &str, glyph: &impl Fn(&str) -> Result<char, String>) -> Result<Anchors, String> {
    let mut anchors = Anchors::default();
    let parse = |value: &str| {
        let (class, position) = value.split_once(':')?;
        Some((AnchorClass::parse(class)?, point(position)?))
    };
    for (ch, value) in rules(bases)? {
        let ch = glyph(ch)?;
        let (class, position) = parse(value).ok_or("Enter base anchors as A=top:300:700 or A=bottom:300:0.")?;
        if anchors.bases.entry(ch).or_default().insert(class, position).is_some() {
            return Err("Use one base anchor per glyph and position.".into());
        }
    }
    for (ch, value) in rules(marks)? {
        let ch = glyph(ch)?;
        let (class, position) = parse(value).ok_or("Enter each mark anchor as a glyph, top or bottom, and two coordinates.")?;
        if anchors.marks.insert(ch, (class, position)).is_some() {
            return Err("Use one mark anchor per mark glyph.".into());
        }
        if anchors.bases.contains_key(&ch) && !is_nonspacing_mark(ch) {
            return Err(format!("Use both a base anchor and a mark anchor only on a combining mark.\n{ch}"));
        }
    }
    Ok(anchors)
}

fn component_depth(
    ch: char,
    composites: &BTreeMap<char, Vec<(char, Coordinate)>>,
    depths: &mut BTreeMap<char, usize>,
    level: usize,
) -> Result<usize, String> {
    let Some(parts) = composites.get(&ch) else { return Ok(0) };
    let limit = "Use at most eight levels of glyph components without cycles.";
    if level >= 8 {
        return Err(limit.into());
    }
    if let Some(&depth) = depths.get(&ch) {
        return if level + depth <= 8 { Ok(depth) } else { Err(limit.into()) };
    }
    let mut depth = 1;
    for &(part, _) in parts {
        depth = depth.max(1 + component_depth(part, composites, depths, level + 1)?);
    }
    depths.insert(ch, depth);
    Ok(depth)
}

struct Sources<'a> {
    inputs: &'a BTreeMap<char, Glyph>,
    composites: &'a BTreeMap<char, Vec<(char, Coordinate)>>,
    anchors: &'a Anchors,
    placement: &'a dyn Fn(char) -> i32,
}

fn resolve(ch: char, sources: &Sources<'_>, cache: &mut BTreeMap<char, Glyph>, work: &mut usize) -> Result<(), String> {
    let Sources { inputs, composites, anchors, placement } = *sources;
    if !composites.contains_key(&ch) || cache.contains_key(&ch) {
        return Ok(());
    }
    if !inputs[&ch].0.is_empty() {
        return Err(format!("Remove drawn outlines from the artboard that uses components.\n{ch}"));
    }
    let parts = &composites[&ch];
    for (part, _) in parts {
        resolve(*part, sources, cache, work)?;
    }
    let get = |part: &char| cache.get(part).unwrap_or(&inputs[part]);
    let base = parts[0].0;
    let advance = if anchors.attaches(ch) || anchors.attaches(base) { 0 } else { get(&base).1 };
    if advance == 0 && !is_nonspacing_mark(ch) {
        return Err(format!("Start a spacing glyph with a component that has an advance.\n{ch}"));
    }
    let mut paths = Vec::new();
    for (part, [x, y]) in parts {
        let path = &get(part).0;
        if path.is_empty() {
            return Err(format!("Draw a closed outline for this component source.\n{part}"));
        }
        *work = work.checked_sub(path.elements().len()).ok_or("Use fewer or simpler glyph components.")?;
        // A source with custom metrics is placed at its exported bearing. Composed sources are already placed.
        let dx = if cache.contains_key(part) { 0 } else { placement(*part) };
        let moved = Affine::translate((f64::from(*x) + f64::from(dx), f64::from(*y))) * path;
        paths.push(PathData::from_bezpath(&moved));
    }
    let paths: Vec<_> = paths.iter().map(|path| (path, FillRule::NonZero)).collect();
    let joined = craft_pathops::try_boolean_n(&paths, |inside| !inside.is_empty())
        .map_err(|e| format!("Glyph components could not be joined.\n{ch}: {e:?}"))?
        .to_bezpath();
    if joined.elements().len() > 32000 {
        return Err("Use at most 32,000 outline elements per composed glyph.".into());
    }
    cache.insert(ch, (joined, advance));
    Ok(())
}

/// The character that `text` names: the character itself, or its code as `\u{e9}`.
pub fn glyph_character(text: &str) -> Option<char> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix("\\u{").and_then(|text| text.strip_suffix('}')) {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
    }
    let mut characters = text.chars();
    characters.next().filter(|_| characters.next().is_none())
}

/// Builds the composed glyphs of `letters` from their recipes and reads the anchors. Every recipe and anchor is checked;
/// `sample` limits only the glyphs that are built to those its characters need. No outlines are built when
/// `build_outlines` is false, and `placement` is how far a glyph moves to its bearing.
pub fn apply(
    letters: &mut Letters,
    components: &str,
    bases: &str,
    marks: &str,
    sample: Option<&str>,
    build_outlines: bool,
    placement: &dyn Fn(char) -> i32,
) -> Result<Anchors, String> {
    let glyph =
        |text: &str| glyph_character(text).filter(|ch| letters.contains_key(ch)).ok_or_else(|| format!("Use one mapped glyph character.\n{text}"));
    let recipes = rules(components)?;
    let needed = sample
        .map(|sample| {
            let mut needed = sample.chars().collect();
            include_sources(&mut needed, components)?;
            Ok::<_, String>(needed)
        })
        .transpose()?;
    let is_needed = |ch: char| needed.as_ref().is_none_or(|needed| needed.contains(&ch));
    let mut origins = BTreeMap::new();
    for &(target, recipe) in &recipes {
        let first = recipe.split('+').next().unwrap_or_default();
        let first = first.split_once('@').map_or(first, |(source, _)| source);
        origins.insert(glyph(target)?, glyph(first)?);
    }
    let mut anchors = read_anchors(bases, marks, &glyph)?;
    let move_anchor = |mut ch, point: &mut Coordinate| -> Result<(), String> {
        for _ in 0..8 {
            let Some(&base) = origins.get(&ch) else { break };
            ch = base;
        }
        let dx = letters.fitted_offsets.get(&ch).copied().unwrap_or_default() + f64::from(placement(ch));
        if dx != 0. {
            let x = (f64::from(point[0]) + dx).round();
            if !(f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&x) {
                return Err("Keep anchors within the font coordinate range after fitting margins.".into());
            }
            point[0] = x as i16;
        }
        Ok(())
    };
    for (&ch, points) in &mut anchors.bases {
        if is_needed(ch) {
            for point in points.values_mut() {
                move_anchor(ch, point)?;
            }
        }
    }
    for (&ch, (_, point)) in &mut anchors.marks {
        if is_needed(ch) {
            move_anchor(ch, point)?;
        }
    }
    let mut composites = BTreeMap::new();
    for (target, recipe) in recipes {
        let ch = glyph(target)?;
        let mut parts: Vec<(char, Coordinate)> = Vec::new();
        for spec in recipe.split('+') {
            let (source, offset) = spec.split_once('@').map_or((spec, None), |(source, offset)| (source, Some(offset)));
            let part = glyph(source)?;
            let placement = match offset {
                None => [0, 0],
                Some("anchor") => {
                    let &first = parts.first().ok_or("Start a component recipe with its base glyph.")?;
                    let (base, [x, y]) = anchors.stacked_on(&parts[1..], part).unwrap_or(first);
                    let ([bx, by], [mx, my]) =
                        anchors.attachment(base, part).ok_or("Set matching base and mark anchors before attaching the accent.")?;
                    if is_needed(ch) {
                        let dx = bx.checked_sub(mx).ok_or("Use a smaller component offset.")?;
                        let dy = by.checked_sub(my).ok_or("Use a smaller component offset.")?;
                        [x.checked_add(dx).ok_or("Use a smaller component offset.")?, y.checked_add(dy).ok_or("Use a smaller component offset.")?]
                    } else {
                        [0, 0]
                    }
                }
                Some(value) => point(value).ok_or("Enter component offsets as x:y in font units.")?,
            };
            parts.push((part, placement));
        }
        let first_components = std::iter::successors(origins.get(&ch).copied(), |source| origins.get(source).copied());
        if !is_nonspacing_mark(ch)
            && first_components
                .take(8)
                .any(|source| anchors.attaches(source) || !origins.contains_key(&source) && letters.get(&source).is_some_and(|glyph| glyph.1 == 0))
        {
            return Err(format!("Start a spacing glyph with a component that has an advance.\n{ch}"));
        }
        if !(1..=8).contains(&parts.len()) || composites.insert(ch, parts).is_some() {
            return Err("Use one recipe of up to eight components per glyph.".into());
        }
    }
    let mut cache = BTreeMap::new();
    let mut work = 200_000;
    let mut depths = BTreeMap::new();
    for &ch in composites.keys() {
        component_depth(ch, &composites, &mut depths, 0)?;
    }
    if build_outlines {
        let sources = Sources { inputs: &letters.glyphs, composites: &composites, anchors: &anchors, placement };
        for &ch in composites.keys().filter(|&&ch| sample.is_none_or(|sample| sample.contains(ch))) {
            resolve(ch, &sources, &mut cache, &mut work)?;
        }
    }
    letters.glyphs.extend(cache);
    for &mark in anchors.marks.keys() {
        if anchors.attaches(mark)
            && let Some((_, advance)) = letters.glyphs.get_mut(&mark)
        {
            *advance = 0;
        }
    }
    Ok(anchors)
}

/// The character that an anchor rule names, whether or not an artboard is mapped to it.
fn named_glyph(text: &str) -> Result<char, String> {
    glyph_character(text).ok_or_else(|| format!("Use one mapped glyph character.\n{text}"))
}

/// The combining marks that attach to a base anchor, which export gives an advance of 0. Empty when the anchor rules
/// cannot be read.
pub fn attached_marks(bases: &str, marks: &str) -> std::collections::BTreeSet<char> {
    attached_marks_for(bases, marks, &named_glyph).unwrap_or_default()
}

/// The anchors entered as `bases` and `marks`, also of characters without an artboard. The set is empty when the anchor
/// rules cannot be read.
pub(crate) fn entered_anchors(bases: &str, marks: &str) -> Anchors {
    read_anchors(bases, marks, &named_glyph).unwrap_or_default()
}

/// Identifies attached marks while retaining invalid-anchor errors for user-facing role queries.
pub fn checked_attached_marks(bases: &str, marks: &str, mapped: &[(char, usize)]) -> Result<std::collections::BTreeSet<char>, String> {
    attached_marks_for(bases, marks, &|text| mapped_character(text, mapped))
}

fn attached_marks_for(bases: &str, marks: &str, glyph: &impl Fn(&str) -> Result<char, String>) -> Result<std::collections::BTreeSet<char>, String> {
    let anchors = read_anchors(bases, marks, glyph)?;
    Ok(anchors.marks.keys().copied().filter(|&ch| anchors.attaches(ch)).collect())
}

/// Characters whose glyphs a component recipe builds.
pub fn targets(components: &str) -> Result<std::collections::BTreeSet<char>, String> {
    Ok(rules(components)?.into_iter().filter_map(|(target, _)| glyph_character(target)).collect())
}

/// The characters that each component recipe places, by the character it builds.
pub fn sources_by_target(components: &str) -> Result<BTreeMap<char, Vec<char>>, String> {
    let sources = |recipe: &str| {
        recipe.split('+').filter_map(|part| glyph_character(part.split_once('@').map_or(part, |(source, _)| source))).collect::<Vec<_>>()
    };
    Ok(rules(components)?.into_iter().filter_map(|(target, recipe)| Some((glyph_character(target)?, sources(recipe)))).collect())
}

/// The `mapped` characters that component recipes can build from the `drawn` ones, and those. A drawing on the artboard
/// of a recipe's own glyph does not take the place of its parts.
pub fn built(
    components: &str,
    mapped: &[(char, usize)],
    mut drawn: std::collections::BTreeSet<char>,
) -> Result<std::collections::BTreeSet<char>, String> {
    let recipes = rules(components)?;
    for ch in recipes.iter().filter_map(|&(target, _)| glyph_character(target)) {
        drawn.remove(&ch);
    }
    // A font with deeper recipes is refused.
    for _ in 0..8 {
        let before = drawn.len();
        for &(target, recipe) in &recipes {
            let source = |spec: &str| glyph_character(spec.split_once('@').map_or(spec, |(source, _)| source));
            if let Ok(target) = mapped_character(target, mapped)
                && recipe.split('+').all(|spec| source(spec).is_some_and(|source| drawn.contains(&source)))
            {
                drawn.insert(target);
            }
        }
        if drawn.len() == before {
            break;
        }
    }
    Ok(drawn)
}

fn mapped_character(text: &str, mapped: &[(char, usize)]) -> Result<char, String> {
    glyph_character(text)
        .filter(|ch| mapped.binary_search_by_key(ch, |(character, _)| *character).is_ok())
        .ok_or_else(|| format!("Use one mapped glyph character.\n{text}"))
}

/// Mapped component recipe targets and sources, including sources that are themselves composed glyphs.
pub fn component_roles(
    components: &str,
    mapped: &[(char, usize)],
) -> Result<(std::collections::BTreeSet<char>, std::collections::BTreeSet<char>), String> {
    let mut targets = std::collections::BTreeSet::new();
    let mut sources = std::collections::BTreeSet::new();
    for (target, recipe) in rules(components)? {
        let target = mapped_character(target, mapped)?;
        if !targets.insert(target) || recipe.split('+').count() > 8 {
            return Err("Use one recipe of up to eight components per glyph.".into());
        }
        for spec in recipe.split('+') {
            let (source, offset) = spec.split_once('@').map_or((spec, None), |(source, offset)| (source, Some(offset)));
            if offset.is_some_and(|offset| offset != "anchor" && point(offset).is_none()) {
                return Err("Enter component offsets as x:y in font units.".into());
            }
            sources.insert(mapped_character(source, mapped)?);
        }
    }
    Ok((targets, sources))
}

/// Maps each glyph to the glyph whose placement moves its outline and anchors: the first component, followed through
/// nested recipes. Glyphs without a recipe map to themselves.
pub(crate) fn first_sources(components: &str) -> Result<impl Fn(char) -> char, String> {
    first_sources_until(components, |_| false)
}

/// Follows up to eight first-component links, stopping at the first glyph that satisfies `stop`.
pub fn first_sources_until(components: &str, stop: impl Fn(char) -> bool) -> Result<impl Fn(char) -> char, String> {
    let mut origins = BTreeMap::new();
    for (target, recipe) in rules(components)? {
        let first = recipe.split('+').next().unwrap_or_default();
        if let (Some(target), Some(first)) = (glyph_character(target), glyph_character(first.split_once('@').map_or(first, |(source, _)| source))) {
            origins.insert(target, first);
        }
    }
    Ok(move |mut ch| {
        for _ in 0..8 {
            if stop(ch) {
                break;
            }
            let Some(&first) = origins.get(&ch) else { break };
            ch = first;
        }
        ch
    })
}

/// Adds the characters that the recipes of `used` are built from, and those of their sources.
pub fn include_sources(used: &mut std::collections::BTreeSet<char>, components: &str) -> Result<(), String> {
    let rules = rules(components)?;
    let mut pending: Vec<_> = used.iter().copied().collect();
    while let Some(ch) = pending.pop() {
        for (_, recipe) in rules.iter().filter(|(target, _)| glyph_character(target) == Some(ch)) {
            for part in recipe.split('+') {
                let source = part.split_once('@').map_or(part, |(source, _)| source);
                if let Some(ch) = glyph_character(source)
                    && used.insert(ch)
                {
                    pending.push(ch);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{formats::export, opentype::Features};
    use craft_geom::{Rect, Shape};

    #[test]
    fn component_sources_accept_unicode_escapes() -> Result<(), String> {
        let plus = Rect::new(20., 50., 200., 300.).to_path(0.1);
        let mut letters = Letters::from([('+', (plus, 300)), ('A', (BezPath::new(), 500))]);
        let components = r"A=\u{002B}";
        let mut sources = ['A'].into_iter().collect();
        include_sources(&mut sources, components)?;
        assert!(sources.contains(&'+'));
        Features { components: components.into(), ..Default::default() }.apply(&mut letters)?;
        assert_eq!(letters[&'A'].1, 300);
        Ok(())
    }

    /// An A with an advance of 500, and three marks of 70 by 90 units.
    fn marked_letters() -> Letters {
        let base = Rect::new(10., 0., 400., 600.).to_path(0.1);
        let accent = Rect::new(0., 0., 70., 90.).to_path(0.1);
        let marks = ['\u{301}', '\u{302}', '\u{303}'].map(|ch| (ch, (accent.clone(), 100)));
        Letters::from([('A', (base, 500)), marks[0].clone(), marks[1].clone(), marks[2].clone(), ('Ấ', (BezPath::new(), 900))])
    }

    /// The advance and the offsets of each glyph in `text`.
    fn shape(bytes: &[u8], text: &str) -> Result<Vec<(i32, i32, i32)>, String> {
        let font = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
        let data = harfrust::ShaperData::new(&font);
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let shaped = data.shaper(&font).build().shape(buffer, harfrust::ShapeOptions::new());
        Ok(shaped.glyph_positions().iter().map(|glyph| (glyph.x_advance, glyph.x_offset, glyph.y_offset)).collect())
    }

    /// The offsets of each glyph after the first in `text`, from the pen position after A.
    fn shaped_marks(letters: &Letters, format: &str, text: &str) -> Result<Vec<(i32, i32)>, String> {
        let glyphs = shape(&export(letters, "Proof", "", format)?, text)?;
        Ok(glyphs.into_iter().skip(1).map(|(_, x, y)| (x, y)).collect())
    }

    fn read(bases: &str, marks: &str) -> Result<Anchors, String> {
        read_anchors(bases, marks, &|text: &str| glyph_character(text).ok_or_else(|| text.to_owned()))
    }

    #[test]
    fn marks_stack_on_marks_in_text_and_in_recipes() -> Result<(), String> {
        let mut letters = marked_letters();
        Features {
            components: "Ấ=A+\u{302}@anchor+\u{303}@anchor+\u{301}@anchor".into(),
            base_anchors: "A=top:300:650,A=bottom:200:0,\u{302}=top:35:110".into(),
            mark_anchors: "\u{301}=top:10:0,\u{302}=top:10:0,\u{303}=bottom:30:90".into(),
            ..Default::default()
        }
        .apply(&mut letters)?;
        // The acute stands on the circumflex, and the mark below A between them does not separate the two.
        for format in ["ttf", "otf"] {
            assert_eq!(shaped_marks(&letters, format, "A\u{302}\u{303}\u{301}")?, [(-210, 650), (-330, -90), (-185, 760)], "{format}");
            assert_eq!(shaped_marks(&letters, format, "A\u{301}")?, [(-210, 650)], "{format}");
        }
        let composed = letters[&'Ấ'].0.bounding_box();
        assert_eq!((composed.y0, composed.y1, letters[&'Ấ'].1), (-90., 760. + 90., 500));
        Ok(())
    }

    #[test]
    fn a_mark_without_a_base_anchor_ends_the_stack() -> Result<(), String> {
        let mut letters = marked_letters();
        let features = Features {
            components: "Ấ=A".into(),
            base_anchors: "A=top:300:650,\u{302}=top:35:110".into(),
            mark_anchors: "\u{301}=top:10:0,\u{302}=top:10:0,\u{303}=top:10:0".into(),
            ..Default::default()
        };
        features.apply(&mut letters)?;
        assert_eq!(shaped_marks(&letters, "ttf", "A\u{302}\u{303}\u{301}")?, [(-210, 650), (-185, 760), (-210, 650)]);
        let anchors = read(&features.base_anchors, &features.mark_anchors)?;
        let (lower, upper) = (('\u{302}', [0, 0]), ('\u{303}', [25, 110]));
        assert_eq!(anchors.stacked_on(&[lower], '\u{301}'), Some(lower));
        assert_eq!(anchors.stacked_on(&[lower, upper], '\u{301}'), None);
        Ok(())
    }

    #[test]
    fn a_stack_can_alternate_between_bottom_and_top() -> Result<(), String> {
        let mut letters = marked_letters();
        Features {
            components: "Ấ=A+\u{302}@anchor+\u{303}@anchor+\u{301}@anchor".into(),
            base_anchors: "A=top:300:650,\u{302}=bottom:20:-30,\u{303}=top:35:110".into(),
            mark_anchors: "\u{301}=top:10:0,\u{302}=top:10:0,\u{303}=bottom:10:0".into(),
            ..Default::default()
        }
        .apply(&mut letters)?;
        // Each mark is placed from the final position of the one before it, as in the recipe.
        assert_eq!(shaped_marks(&letters, "ttf", "A\u{302}\u{303}\u{301}")?, [(-210, 650), (-200, 620), (-175, 730)]);
        assert_eq!(letters[&'Ấ'].0.bounding_box().y1, 730. + 90.);
        let twice = shaped_marks(&letters, "ttf", "A\u{302}\u{303}\u{302}\u{303}")?;
        assert_eq!(twice, [(-210, 650), (-200, 620), (-175, 730), (-165, 700)]);
        Ok(())
    }

    #[test]
    fn marks_stack_below_beside_kerning_and_ligature_carets() -> Result<(), String> {
        use skrifa::raw::TableProvider;

        let mut letters = marked_letters();
        let base = letters[&'A'].clone();
        letters.glyphs.insert('B', base);
        Features {
            components: "Ấ=A".into(),
            base_anchors: "A=bottom:200:0,\u{303}=bottom:35:-20".into(),
            mark_anchors: "\u{301}=bottom:10:90,\u{303}=bottom:30:90".into(),
            ligatures: "BB=Ấ".into(),
            ligature_carets: "Ấ=250".into(),
            ..Default::default()
        }
        .apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "AB -50", "ttf")?;
        assert_eq!(shape(&bytes, "A\u{303}\u{301}")?, [(500, 0, 0), (0, -330, -90), (0, -305, -200)]);
        assert_eq!(shape(&bytes, "AB")?, [(450, 0, 0), (500, 0, 0)]);
        let font = skrifa::FontRef::new(&bytes).map_err(|e| e.to_string())?;
        let gdef = font.gdef().map_err(|e| e.to_string())?;
        assert!(matches!(gdef.lig_caret_list(), Some(Ok(_))), "GDEF keeps the ligature carets");
        Ok(())
    }

    #[test]
    fn a_mark_can_attach_only_through_another_mark() -> Result<(), String> {
        let (bases, marks) = ("\u{302}=bottom:20:-30", "\u{302}=top:10:0,\u{303}=bottom:10:0");
        let mut letters = marked_letters();
        Features { components: "Ấ=A".into(), base_anchors: format!("A=top:300:650,{bases}"), mark_anchors: marks.into(), ..Default::default() }
            .apply(&mut letters)?;
        assert_eq!((letters[&'\u{302}'].1, letters[&'\u{303}'].1), (0, 0));
        assert_eq!(attached_marks(&format!("A=top:300:650,{bases}"), marks), ['\u{302}', '\u{303}'].into());
        assert_eq!(shaped_marks(&letters, "ttf", "A\u{302}\u{303}")?, [(-210, 650), (-200, 620)]);

        // Without a base glyph under the stack, no mark in it attaches.
        let unmatched = |bases: &str, marks: &str| Ok::<_, String>(read(bases, marks)?.unmatched_marks().map(|(ch, _)| ch).collect::<Vec<_>>());
        assert_eq!(unmatched(bases, marks)?, ['\u{302}', '\u{303}']);
        assert_eq!(unmatched("\u{302}=top:35:110", "\u{302}=top:10:0")?, ['\u{302}']);
        assert!(!read(bases, marks)?.positions_marks());
        Ok(())
    }

    #[test]
    fn only_a_combining_mark_has_both_kinds_of_anchor() -> Result<(), String> {
        let error = read("A=top:300:650,´=top:35:110", "´=top:10:0").err().ok_or("A spacing accent took both anchors.")?;
        assert_eq!(error, "Use both a base anchor and a mark anchor only on a combining mark.\n´");
        let anchors = read("A=top:300:650,\u{302}=top:35:110,\u{303}=top:35:110", "\u{302}=top:10:0")?;
        // A mark with only a base anchor is a base glyph.
        assert!(anchors.is_mark('\u{302}') && !anchors.is_mark('\u{303}'));
        Ok(())
    }

    #[test]
    fn both_anchors_of_a_stacking_mark_follow_its_bearing() -> Result<(), String> {
        let bearing = |ch: char| if ch == '\u{302}' { 20 } else { 0 };
        let (bases, marks) = ("A=top:300:650,\u{302}=top:35:110", "\u{301}=top:10:0,\u{302}=top:10:0");
        let anchors = apply(&mut marked_letters(), "Ấ=A", bases, marks, None, true, &bearing)?;
        assert_eq!(anchors.attachment('A', '\u{302}'), Some(([300, 650], [30, 0])));
        assert_eq!(anchors.attachment('\u{302}', '\u{301}'), Some(([55, 110], [10, 0])));
        Ok(())
    }

    #[test]
    fn weight_masters_of_a_stacking_mark_need_its_base_anchor() -> Result<(), String> {
        let marks = "\u{301}=top:10:0,\u{302}=top:10:0,\u{303}=top:10:0";
        let check = |bases: &str| read(bases, marks)?.check_weight_anchors('\u{302}', '\u{303}', true);
        assert!(check("A=top:300:650,\u{302}=top:35:110").is_err());
        assert!(check("A=top:300:650,\u{302}=top:35:110,\u{303}=top:35:120").is_err());
        check("A=top:300:650,\u{302}=top:35:110,\u{303}=top:35:110")
    }

    #[test]
    fn matching_weight_anchors_remain_fixed() {
        let mut anchors = Anchors::default();
        anchors.bases.insert('A', [(AnchorClass::Top, [150, 700])].into());
        anchors.bases.insert('B', [(AnchorClass::Top, [150, 710])].into());
        assert!(anchors.check_weight_anchors('A', 'B', true).is_ok());
        anchors.marks.insert('\u{300}', (AnchorClass::Top, [20, 20]));
        assert!(anchors.check_weight_anchors('A', 'B', false).is_err());
        assert!(anchors.check_weight_anchors('A', 'A', true).is_ok());
        anchors.bases.insert('B', [(AnchorClass::Top, [160, 700])].into());
        assert!(anchors.check_weight_anchors('A', 'B', false).is_ok());
        assert!(anchors.check_weight_anchors('A', 'B', true).is_err());
        anchors.bases.insert('C', [(AnchorClass::Bottom, [150, 0])].into());
        anchors.marks.insert('\u{301}', (AnchorClass::Bottom, [20, 20]));
        assert!(anchors.check_weight_anchors('\u{300}', '\u{301}', false).is_err());
    }

    #[test]
    fn weight_master_with_a_composed_mark_requires_an_advance() {
        let base = Rect::new(10., 0., 400., 600.).to_path(0.1);
        let accent = Rect::new(0., 0., 70., 90.).to_path(0.1);
        let mut letters = Letters::from([('A', (base, 500)), ('\u{300}', (accent, 100)), ('\u{301}', (BezPath::new(), 100))]);
        let error = Features {
            components: "\u{301}=\u{300}".into(),
            base_anchors: "A=top:300:650".into(),
            mark_anchors: "\u{300}=top:10:0".into(),
            weight_masters: "A=\u{301}".into(),
            ..Default::default()
        }
        .apply(&mut letters)
        .unwrap_err();
        assert_eq!(letters[&'\u{301}'].1, 0);
        assert!(error.starts_with("Use a weight master with an advance"), "{error}");
    }

    #[test]
    fn components_inherit_base_advance_and_export_mark_positioning() -> Result<(), String> {
        let base = Rect::new(10., 0., 400., 600.).to_path(0.1);
        let accent = Rect::new(0., 0., 70., 90.).to_path(0.1);
        let mut letters = Letters::from([('A', (base.clone(), 500)), ('B', (base, 500)), ('\u{300}', (accent, 100)), ('Á', (BezPath::new(), 900))]);
        Features {
            components: "Á=A+\u{300}@anchor".into(),
            base_anchors: "A=bottom:300:650,B=bottom:260:-100".into(),
            mark_anchors: "\u{300}=bottom:10:0".into(),
            ..Default::default()
        }
        .apply(&mut letters)?;
        assert_eq!((letters[&'Á'].0.bounding_box().y1, letters[&'Á'].1), (740., 500));
        assert_eq!(letters[&'\u{300}'].1, 0);
        assert!(export(&letters, "Proof", "", "svg").is_err());
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Proof", "AA -50", format)?;
            let font = harfrust::FontRef::from_index(&bytes, 0).map_err(|e| e.to_string())?;
            let data = harfrust::ShaperData::new(&font);
            let shaper = data.shaper(&font).build();
            for (text, x, y) in [("A\u{300}", -210, 650), ("B\u{300}", -250, -100)] {
                let mut sample = harfrust::UnicodeBuffer::new();
                sample.push_str(text);
                sample.guess_segment_properties();
                let shaped = shaper.shape(sample, harfrust::ShapeOptions::new());
                assert_eq!(shaped.glyph_positions().len(), 2);
                let mark = &shaped.glyph_positions()[1];
                assert_eq!((mark.x_offset, mark.y_offset, mark.x_advance), (x, y, 0));
            }
        }
        let base = Rect::new(10., 0., 400., 600.).to_path(0.1);
        let accent = Rect::new(0., 0., 70., 90.).to_path(0.1);
        let mut fitted = Letters::from([('A', (base, 500)), ('\u{300}', (accent, 100)), ('Á', (BezPath::new(), 900))]);
        for ch in ['A', '\u{300}'] {
            let glyph = fitted.glyphs.get_mut(&ch).unwrap();
            fitted.fitted_offsets.insert(ch, 50. - glyph.0.bounding_box().x0);
            *glyph = crate::spacing::spacing_from_visible(&glyph.0, &glyph.0, 50)?;
        }
        let anchors = apply(&mut fitted, "Á=A+\u{300}@anchor", "A=top:300:650,Á=top:300:650", "\u{300}=top:10:0", None, true, &|_| 0)?;
        assert_eq!(anchors.attachment('A', '\u{300}'), Some(([340, 650], [60, 0])));
        assert_eq!(anchors.attachment('Á', '\u{300}'), Some(([340, 650], [60, 0])));
        assert!(apply(&mut fitted, "Á=Á", "", "", Some("A"), true, &|_| 0).is_err());
        Ok(())
    }
}
