//! The masters and named instances at a weight and an optical size, and the variation region of each drawing of a glyph.

use super::{Features, Letters, Plan, Style, one_char, parse_rules, rules};
use craft_font_cff2::AxisRegion;
use std::collections::{BTreeMap, BTreeSet};
use write_fonts::types::F2Dot14;

/// The optical size, in points, that the regular drawings have when the settings name none.
pub const DEFAULT_OPTICAL_SIZE: u16 = 12;
/// The optical sizes a font can use, in points.
pub const OPTICAL_SIZES: std::ops::RangeInclusive<u16> = 1..=1000;
/// The most places on the weight and optical size axes that can have masters of their own.
pub const MAX_LOCATION_MASTERS: usize = 16;
/// The most named instances of a font, not counting its regular one.
pub(super) const MAX_INSTANCES: usize = 20;

const REGULAR_WEIGHT: u16 = 400;
const HEAVY_WEIGHT: u16 = 900;
/// 1 in 2.14 fixed point, the end of a normalized axis.
const AXIS_END: i16 = 16384;
/// The region of a drawing that does not depend on an axis.
const ANYWHERE: AxisRegion = AxisRegion { start: 0, peak: 0, end: 0 };
/// The region on the weight and optical size axes of a variation that every drawing has.
pub(super) const REGULAR_REGION: [AxisRegion; 2] = [ANYWHERE; 2];

/// The drawings of each glyph by optical size and weight.
pub(super) type OpticalDrawings = BTreeMap<char, BTreeMap<(u16, u16), char>>;

fn regular_weight() -> u16 {
    REGULAR_WEIGHT
}

/// The drawings for one weight and one optical size.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LocationMaster {
    /// The weight, from 400 to 900.
    #[serde(default = "regular_weight")]
    pub weight: u16,
    /// The optical size in points, which differs from the one of the regular drawings.
    pub optical_size: u16,
    /// The `A=B` rules that name the drawing `B` of each glyph `A`.
    pub rules: String,
}

/// A named style at one weight and one optical size.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LocationInstance {
    /// The weight, from 400 to 900.
    #[serde(default = "regular_weight")]
    pub weight: u16,
    /// The optical size in points, which differs from the one of the regular drawings.
    pub optical_size: u16,
    /// The style name.
    pub name: String,
}

/// The optical size axis of a font, in points. It ends at the smallest and the largest size that has a master.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpticalRange {
    pub min: u16,
    pub default: u16,
    pub max: u16,
}

impl OpticalRange {
    /// `size` on the normalized axis, in 2.14 fixed point. A size outside the axis takes its nearer end.
    fn normalized(self, size: u16) -> i16 {
        let size = size.clamp(self.min, self.max);
        let range = if size < self.default { self.default - self.min } else { self.max - self.default };
        normalized(i32::from(size) - i32::from(self.default), i32::from(range)).to_bits()
    }

    /// The size at a normalized coordinate, in whole points.
    fn size_at(self, coordinate: i16) -> u16 {
        let range = if coordinate < 0 { self.default - self.min } else { self.max - self.default };
        (f64::from(self.default) + f64::from(coordinate) * f64::from(range) / f64::from(AXIS_END)).round() as u16
    }

    /// The axis value that a reader which drops the rest of a 2.14 coordinate places exactly at `size`.
    pub fn coordinate_value(self, size: u16) -> f32 {
        let size = size.clamp(self.min, self.max);
        if [self.min, self.default, self.max].contains(&size) {
            return f32::from(size);
        }
        let range = if size < self.default { self.default - self.min } else { self.max - self.default };
        let coordinate = f32::from(self.normalized(size));
        f32::from(self.default) + (coordinate + 0.25_f32.copysign(coordinate)) * f32::from(range) / f32::from(AXIS_END)
    }
}

/// `offset` from the default of an axis whose end on that side is `range` away, on the normalized axis.
pub(super) fn normalized(offset: i32, range: i32) -> F2Dot14 {
    if range <= 0 {
        return F2Dot14::ZERO;
    }
    let fixed = (offset.abs() * 65536 + range / 2) / range * offset.signum();
    F2Dot14::from_bits(((fixed + 2) >> 2) as i16)
}

/// One drawing of a glyph other than the regular one, and where it takes part.
pub(super) struct DrawnMaster {
    pub character: char,
    /// The place of the drawing in [`Plan::weight_sources`].
    pub source: usize,
    /// The region on the weight axis, then the one on the optical size axis.
    pub region: [AxisRegion; 2],
}

impl DrawnMaster {
    /// Whether the drawing is for another optical size than the regular one.
    pub fn is_optical(&self) -> bool {
        self.region[1].peak != 0
    }

    /// How much the drawing counts at the place of `other`.
    fn influence_at(&self, other: &Self) -> f64 {
        self.share_at(other.region.map(|axis| axis.peak))
    }

    /// How much the drawing counts at a normalized weight and optical size.
    fn share_at(&self, place: [i16; 2]) -> f64 {
        self.region.iter().zip(place).map(|(region, at)| tent(*region, at)).product()
    }
}

/// Checks that `ch` keeps an advance and stays inside the coordinates of a font between its drawings `drawn`. The changes
/// for a weight and for an optical size add up at a place that has no drawing of its own. `regular` holds the points of
/// the regular drawing, and `changes` what each of `drawn` adds to them.
pub(super) fn check_between(
    letters: &Letters,
    ch: char,
    drawn: &[DrawnMaster],
    regular: &[[f64; 2]],
    changes: &[Vec<[f64; 2]>],
    advances: &AdvanceChanges,
) -> Result<(), String> {
    let plan = &letters.plan;
    let Some(range) = plan.optical else { return Ok(()) };
    if !drawn.iter().any(DrawnMaster::is_optical) {
        return Ok(());
    }
    let spacing = letters[&ch].1 > 0 && drawn.iter().all(|master| letters[&master.character].1 > 0);
    let minimum = f64::from(u8::from(spacing));
    let check_advance = !plan.anchors.attaches(ch);
    let shear = if plan.slant_axis { super::shear() } else { 0. };
    // Each exported change is rounded, so a slanted point can lie up to a unit further out for each drawing.
    let limit = f64::from(i16::MAX) - if plan.slant_axis { drawn.len() as f64 + 1. } else { 0. };
    let outside = |[x, y]: [f64; 2]| [x, y, x + shear * y].into_iter().any(|value| value.abs() > limit);
    // Most outlines cannot leave the coordinates even when all their changes add up.
    let reaches = |(index, point): (usize, &[f64; 2])| {
        let reach =
            |axis: usize| point[axis].abs() + changes.iter().filter_map(|change| change.get(index)).map(|change| change[axis].abs()).sum::<f64>();
        outside([reach(0), reach(1)])
    };
    let far: Vec<(usize, &[f64; 2])> = regular.iter().enumerate().filter(|&point| reaches(point)).collect();
    // The changes run straight along each axis between the places where a region starts, peaks or ends.
    let stops = |axis: usize| -> BTreeSet<i16> {
        drawn.iter().flat_map(|master| [master.region[axis].start, master.region[axis].peak, master.region[axis].end]).chain([0]).collect()
    };
    let (weights, sizes) = (stops(0), stops(1));
    for (&weight, &size) in weights.iter().flat_map(|weight| sizes.iter().map(move |size| (weight, size))) {
        let place = [weight, size];
        let shares: Vec<(usize, f64)> = drawn.iter().map(|master| master.share_at(place)).enumerate().filter(|&(_, share)| share != 0.).collect();
        // One drawing alone only moves the glyph between its regular shape and that drawing.
        if shares.len() < 2 || drawn.iter().any(|master| master.region.map(|axis| axis.peak) == place) {
            continue;
        }
        let point = |index: usize, start: &[f64; 2]| {
            let mut point = *start;
            for (change, share) in shares.iter().filter_map(|&(master, share)| Some((changes.get(master)?.get(index)?, share))) {
                point = [point[0] + change[0] * share, point[1] + change[1] * share];
            }
            point
        };
        let message = if check_advance && !advances.keep_one(&shares, minimum) {
            "Add a master where a weight and an optical size combine. The other masters leave this glyph no advance there."
        } else if far.iter().any(|&(index, start)| outside(point(index, start))) {
            "Add a master where a weight and an optical size combine. The other masters move the outline of this glyph too far there."
        } else {
            continue;
        };
        let (weight, size) = (weight_at(weight), range.size_at(size));
        return Err(format!("{message}\n{ch} weight {weight}, optical size {size}"));
    }
    Ok(())
}

/// The regular advance and each fitted change, at default width and at the narrow end.
pub(super) struct AdvanceChanges {
    pub regular: [i32; 2],
    pub changes: Vec<[i32; 2]>,
}

impl AdvanceChanges {
    /// Font readers round the advance after applying the variation deltas.
    fn keep_one(&self, shares: &[(usize, f64)], minimum: f64) -> bool {
        (0..2).all(|width| {
            let added: f64 = shares.iter().map(|&(master, share)| f64::from(self.changes[master][width]) * share).sum();
            (f64::from(self.regular[width]) + added + 0.5).floor() >= minimum
        })
    }
}

/// The weight at a normalized coordinate.
fn weight_at(coordinate: i16) -> u16 {
    let offset = f64::from(coordinate) * f64::from(HEAVY_WEIGHT - REGULAR_WEIGHT) / f64::from(AXIS_END);
    REGULAR_WEIGHT + offset.round() as u16
}

/// How much a region along one axis counts at the normalized coordinate `at`.
fn tent(region: AxisRegion, at: i16) -> f64 {
    let AxisRegion { start, peak, end } = region;
    if peak == 0 || at == peak {
        return 1.;
    }
    if at <= start || at >= end {
        return 0.;
    }
    let [start, peak, end, at] = [start, peak, end, at].map(f64::from);
    if at < peak { (at - start) / (peak - start) } else { (end - at) / (end - peak) }
}

/// The drawings before `index` that also count at the place of that drawing, each with its share. The variation of the
/// drawing is what these leave of its difference from the regular one.
pub(super) fn influences(masters: &[DrawnMaster], index: usize) -> Vec<(usize, f64)> {
    let (earlier, rest) = masters.split_at(index.min(masters.len()));
    let Some(master) = rest.first() else { return Vec::new() };
    earlier.iter().map(|other| other.influence_at(master)).enumerate().filter(|&(_, share)| share != 0.).collect()
}

/// The regions of drawings at `locations`, each a normalized weight and optical size. A region reaches from the regular
/// drawing to the end of each axis it is on, and stops at the earlier drawings on the same axes, where it would change
/// the outline.
fn optical_regions(locations: &[[i16; 2]]) -> Vec<[AxisRegion; 2]> {
    let mut regions: Vec<[AxisRegion; 2]> = Vec::with_capacity(locations.len());
    for location in locations {
        let mut region = location.map(|peak| match peak {
            0 => ANYWHERE,
            1.. => AxisRegion { start: 0, peak, end: AXIS_END },
            _ => AxisRegion { start: -AXIS_END, peak, end: 0 },
        });
        for earlier in &regions {
            let reaches = region.iter().zip(earlier).all(|(axis, earlier)| {
                (axis.peak == 0) == (earlier.peak == 0) && (axis.peak == earlier.peak || (axis.start < earlier.peak && earlier.peak < axis.end))
            });
            if reaches {
                stop_at(&mut region, earlier);
            }
        }
        regions.push(region);
    }
    regions
}

/// Ends `region` at the peak of `earlier` along the axis on which that keeps the larger part of the region, or along both
/// when the parts are equal.
fn stop_at(region: &mut [AxisRegion; 2], earlier: &[AxisRegion; 2]) {
    let kept = |axis: &AxisRegion, stop: i16| {
        let bound = if stop < axis.peak { axis.start } else { axis.end };
        let [peak, stop, bound] = [axis.peak, stop, bound].map(f64::from);
        (stop - peak) / (bound - peak)
    };
    let parts = [0, 1].map(|axis| (region[axis].peak != earlier[axis].peak).then(|| kept(&region[axis], earlier[axis].peak)));
    let largest = parts.into_iter().flatten().fold(0., f64::max);
    for ((axis, earlier), part) in region.iter_mut().zip(earlier).zip(parts) {
        if part != Some(largest) {
            continue;
        }
        if earlier.peak < axis.peak {
            axis.start = earlier.peak;
        } else {
            axis.end = earlier.peak;
        }
    }
}

/// The key that style menus compare: names that differ only in case, spaces or hyphens are one style.
fn picker_key(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).flat_map(char::to_lowercase).collect()
}

/// Whether `name` can name an instance of a font of `style` beside the names in `used`, which it joins.
pub(super) fn takes_instance_name(style: Style, name: &str, used: &mut BTreeSet<String>) -> bool {
    let full = picker_key(&style.instance_name(name));
    !picker_key(name).is_empty()
        && name.len() <= 48
        && name.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-'))
        && name.trim() == name
        && full != picker_key(style.label())
        && used.insert(full)
}

/// Whether `name` calls an upright style italic.
pub(super) fn misnames_upright(style: Style, name: &str) -> bool {
    let key = picker_key(name);
    !style.italic() && (key.contains("italic") || key.contains("oblique") || key == "it")
}

impl Plan {
    /// The glyphs that have a drawing at another weight or optical size.
    pub fn family_bases(&self) -> BTreeSet<char> {
        self.masters.keys().chain(self.optical_masters.keys()).copied().collect()
    }

    /// Whether the font has drawings for other weights or optical sizes.
    pub(crate) fn has_drawn_masters(&self) -> bool {
        !self.masters.is_empty() || self.optical.is_some()
    }

    /// Removes the drawings of `ch` for other optical sizes that `keep` rejects and returns them.
    pub(super) fn drop_optical_masters(&mut self, ch: char, keep: impl Fn(char) -> bool) -> Vec<char> {
        let Some(masters) = self.optical_masters.get_mut(&ch) else { return Vec::new() };
        let dropped = masters.values().copied().filter(|&master| !keep(master)).collect();
        masters.retain(|_, master| keep(*master));
        if masters.is_empty() {
            self.optical_masters.remove(&ch);
        }
        dropped
    }

    /// Leaves out the axes and instances that have no drawings any more.
    pub(super) fn drop_unused_axes(&mut self) {
        if self.optical_masters.is_empty() {
            self.optical = None;
            self.location_instances.clear();
        }
        if self.masters.is_empty() {
            self.weight_instances.clear();
            self.location_instances.retain(|instance| instance.weight == REGULAR_WEIGHT);
        }
    }

    /// The drawings of `ch` in the order their variations add up: the intermediate weights, the heavy weight, then the
    /// other optical sizes.
    pub(super) fn drawn_masters(&self, ch: char) -> Vec<DrawnMaster> {
        let mut drawn = Vec::new();
        let weight = |weight| super::normalized_weight(weight).to_bits();
        let mut start = 0;
        let middle = self.intermediate_masters.get(&ch);
        let middle_count = middle.map_or(0, BTreeMap::len);
        if let Some(&heavy) = self.masters.get(&ch) {
            let ends = middle.into_iter().flat_map(BTreeMap::keys).copied().skip(1).chain([HEAVY_WEIGHT]);
            for (index, ((&at, &character), end)) in middle.into_iter().flatten().zip(ends).enumerate() {
                let region = AxisRegion { start, peak: weight(at), end: weight(end) };
                drawn.push(DrawnMaster { character, source: index + 1, region: [region, ANYWHERE] });
                start = region.peak;
            }
            drawn.push(DrawnMaster { character: heavy, source: 0, region: [AxisRegion { start, peak: AXIS_END, end: AXIS_END }, ANYWHERE] });
        }
        let first = usize::from(self.masters.contains_key(&ch)) + middle_count;
        if let (Some(range), Some(masters)) = (self.optical, self.optical_masters.get(&ch)) {
            // The drawings for the regular weight come first, so those for another weight only add what these leave.
            let mut located: Vec<_> = masters
                .iter()
                .enumerate()
                .map(|(index, (&(size, at), &character))| (first + index, [weight(at), range.normalized(size)], character))
                .collect();
            located.sort_by_key(|&(_, [at, size], _)| (at != 0, size.unsigned_abs(), at));
            let locations: Vec<_> = located.iter().map(|&(_, location, _)| location).collect();
            let regions = optical_regions(&locations);
            drawn.extend(located.into_iter().zip(regions).map(|((source, _, character), region)| DrawnMaster { character, source, region }));
        }
        drawn
    }
}

impl Features {
    /// The masters at an optical size, by size and then by weight.
    pub(super) fn sorted_location_masters(&self) -> Vec<&LocationMaster> {
        let mut masters: Vec<_> = self.location_masters.iter().collect();
        masters.sort_by_key(|master| (master.optical_size, master.weight));
        masters
    }

    /// The optical size axis: from the smallest to the largest size of the masters. `None` without one.
    pub fn optical_range(&self) -> Option<OpticalRange> {
        let sizes = || self.location_masters.iter().map(|master| master.optical_size);
        let default = self.optical_size;
        Some(OpticalRange { min: sizes().min()?.min(default), default, max: sizes().max()?.max(default) })
    }

    /// Adds `master`, or replaces the one at its weight and optical size, and keeps the list in the order of the axes.
    /// An error leaves the settings as they were.
    pub fn set_location_master(&mut self, master: LocationMaster) -> Result<(), String> {
        self.check_location(master.weight, master.optical_size)?;
        if rules(&master.rules)?.is_empty() {
            return Err("Enter master rules for each weight and optical size.".into());
        }
        let place = |master: &LocationMaster| (master.optical_size, master.weight);
        let replaces = self.location_masters.iter().any(|known| place(known) == place(&master));
        if !replaces && self.location_masters.len() >= MAX_LOCATION_MASTERS {
            return Err("Use at most 16 places with masters for an optical size.".into());
        }
        self.location_masters.retain(|known| place(known) != place(&master));
        self.location_masters.push(master);
        self.location_masters.sort_by_key(place);
        Ok(())
    }

    /// Adds `instance`, or replaces the one at its weight and optical size, and keeps the list in the order of the axes.
    /// An error leaves the settings as they were.
    pub fn set_location_instance(&mut self, instance: LocationInstance) -> Result<(), String> {
        let place = |instance: &LocationInstance| (instance.optical_size, instance.weight);
        let mut instances = self.location_instances.clone();
        instances.retain(|known| place(known) != place(&instance));
        instances.push(instance);
        instances.sort_by_key(place);
        let before = std::mem::replace(&mut self.location_instances, instances);
        let mut names = self.weight_instances.values().map(|name| picker_key(&self.style.instance_name(name))).collect();
        let checked = self.check_location_instances(!self.weight_masters.trim().is_empty(), &mut names);
        if checked.is_err() {
            self.location_instances = before;
        }
        checked
    }

    /// Checks the optical sizes and weights, which need no glyphs.
    pub(super) fn check_optical_values(&self) -> Result<(), String> {
        if [Some(self.optical_size), self.preview_optical_size].into_iter().flatten().any(|size| !OPTICAL_SIZES.contains(&size)) {
            return Err("Use optical sizes from 1 to 1,000 points.".into());
        }
        if self.location_masters.len() > MAX_LOCATION_MASTERS {
            return Err("Use at most 16 places with masters for an optical size.".into());
        }
        let mut places = BTreeSet::new();
        for master in &self.location_masters {
            self.check_location(master.weight, master.optical_size)?;
            if !places.insert((master.optical_size, master.weight)) {
                return Err(format!(
                    "Enter the masters for one weight and optical size together.\nWeight {}, optical size {}",
                    master.weight, master.optical_size
                ));
            }
        }
        Ok(())
    }

    fn check_location(&self, weight: u16, size: u16) -> Result<(), String> {
        if !(REGULAR_WEIGHT..=HEAVY_WEIGHT).contains(&weight) || !OPTICAL_SIZES.contains(&size) {
            return Err(format!("Use a weight from 400 to 900 and an optical size from 1 to 1,000 points.\nWeight {weight}, optical size {size}"));
        }
        if size == self.optical_size {
            return Err(format!(
                "Use a different optical size from the regular drawings. Weights at that size have their own masters and instances.\nWeight {weight}, optical size {size}"
            ));
        }
        Ok(())
    }

    /// The drawings of each glyph by optical size and weight. A drawing at another weight than the regular one needs a
    /// heavy master in `heavy`, and the sizes at the ends of the axis need a drawing at the regular weight on each side
    /// that the glyph uses. `only` limits the checks to the rules of that character.
    pub(super) fn optical_master_rules(
        &self,
        heavy: &BTreeMap<char, char>,
        glyph: &impl Fn(&str) -> Result<char, String>,
        only: Option<char>,
    ) -> Result<OpticalDrawings, String> {
        if only.is_none() {
            self.check_optical_values()?;
        }
        let mut found = OpticalDrawings::new();
        for master in self.sorted_location_masters() {
            if master.rules.trim().is_empty() {
                return Err("Enter master rules for each weight and optical size.".into());
            }
            for (src, dst) in rules(&master.rules)?.into_iter().filter(|(src, _)| only.is_none_or(|ch| one_char(src) == Some(ch))) {
                let (base, drawing) = (glyph(src)?, glyph(dst)?);
                if base == drawing || found.entry(base).or_default().insert((master.optical_size, master.weight), drawing).is_some() {
                    return Err(format!("Map a glyph to one different drawing at each weight and optical size.\n{src}={dst}"));
                }
                if master.weight != REGULAR_WEIGHT && !heavy.contains_key(&base) {
                    return Err(format!("Add a heavy weight master before a master at another weight and optical size.\n{src}={dst}"));
                }
            }
        }
        let Some(range) = self.optical_range() else { return Ok(found) };
        for (base, drawings) in &found {
            let ends = [
                (range.min, drawings.keys().any(|&(size, _)| size < range.default)),
                (range.max, drawings.keys().any(|&(size, _)| size > range.default)),
            ];
            for (end, used) in ends {
                if used && !drawings.contains_key(&(end, REGULAR_WEIGHT)) {
                    return Err(format!("Add a master at weight 400 and optical size {end} for this glyph, where the axis ends.\n{base}"));
                }
            }
        }
        Ok(found)
    }

    /// Checks the named instances at an optical size. Their names join `used`, the names of the weight instances.
    pub(super) fn check_location_instances(&self, has_weights: bool, used: &mut BTreeSet<String>) -> Result<(), String> {
        if self.weight_instances.len() + self.location_instances.len() > MAX_INSTANCES {
            return Err("Use up to 20 named instances.".into());
        }
        let mut places = BTreeSet::new();
        for LocationInstance { weight, optical_size, name } in &self.location_instances {
            self.check_location(*weight, *optical_size)?;
            if self.optical_range().is_none_or(|range| !(range.min..=range.max).contains(optical_size)) {
                return Err(format!("Name an instance at an optical size between those of the masters.\n{name}"));
            }
            if *weight != REGULAR_WEIGHT && !has_weights {
                return Err(format!("Add weight masters before you name an instance at another weight.\n{name}"));
            }
            if misnames_upright(self.style, name) {
                return Err("Use upright names for upright weight instances.".into());
            }
            if !places.insert((*optical_size, *weight)) || !takes_instance_name(self.style, name, used) {
                return Err(format!("Give each weight and optical size one distinct style name using letters, numbers, spaces or hyphens.\n{name}"));
            }
        }
        Ok(())
    }

    /// Adds the drawings for other optical sizes to `families`, the drawings of each glyph. `allow_incomplete` skips
    /// rules that are not finished.
    pub(super) fn add_optical_families(&self, families: &mut BTreeMap<char, Vec<char>>, allow_incomplete: bool) -> Result<(), String> {
        for master in self.sorted_location_masters() {
            for (base, drawing) in parse_rules(&master.rules, allow_incomplete)? {
                if let (Some(base), Some(drawing)) = (one_char(base), one_char(drawing)) {
                    families.entry(base).or_default().push(drawing);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::export;
    use craft_geom::{Rect, Shape};

    type TestResult = Result<(), String>;

    fn master(weight: u16, optical_size: u16, rules: &str) -> LocationMaster {
        LocationMaster { weight, optical_size, rules: rules.into() }
    }

    /// Rectangles whose right edge and advance tell the drawings apart: A is regular and B heavy, and C to F are drawn
    /// for other optical sizes.
    fn drawings() -> Letters {
        let rect = |right, advance| (Rect::new(20., 0., right, 650.).to_path(0.1), advance);
        Letters::from([
            ('A', rect(300., 600)),
            ('B', rect(500., 800)),
            ('C', rect(340., 660)),
            ('D', rect(610., 910)),
            ('E', rect(280., 560)),
            ('F', rect(260., 500)),
        ])
    }

    /// A has masters at 8 points, at 8 points heavy, at 24 points and at 72 points.
    fn features() -> Features {
        Features {
            weight_masters: "A=B".into(),
            location_masters: vec![master(900, 8, "A=D"), master(400, 72, "A=F"), master(400, 8, "A=C"), master(400, 24, "A=E")],
            ..Default::default()
        }
    }

    fn compiled(features: &Features, format: &str) -> Result<Vec<u8>, String> {
        let mut letters = drawings();
        features.apply(&mut letters)?;
        export(&letters, "Optical Proof", "", format)
    }

    fn set(face: &mut ttf_parser::Face<'_>, tag: &[u8; 4], value: f32) -> TestResult {
        face.set_variation(ttf_parser::Tag::from_bytes(tag), value).ok_or_else(|| "Missing axis".to_owned())
    }

    /// The right edge and the advance of A.
    fn extent(face: &ttf_parser::Face<'_>) -> Result<(i16, u16), String> {
        let id = face.glyph_index('A').ok_or("Missing A")?;
        Ok((face.glyph_bounding_box(id).ok_or("Missing bounds")?.x_max, face.glyph_hor_advance(id).ok_or("Missing advance")?))
    }

    /// The advance of A alone: `ttf_parser` reads no CFF2 outline from a font whose masters all have the same shape.
    fn advance(face: &ttf_parser::Face<'_>) -> Option<u16> {
        face.glyph_hor_advance(face.glyph_index('A')?)
    }

    #[test]
    fn each_master_is_drawn_at_its_weight_and_optical_size() -> TestResult {
        let features = features();
        let range = features.optical_range().ok_or("Missing axis")?;
        assert_eq!(range, OpticalRange { min: 8, default: 12, max: 72 });
        for format in ["ttf", "otf"] {
            let bytes = compiled(&features, format)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            let places = [
                (400., 12, (300, 600)),
                (900., 12, (500, 800)),
                (400., 8, (340, 660)),
                (900., 8, (610, 910)),
                (400., 24, (280, 560)),
                (400., 72, (260, 500)),
            ];
            for (weight, size, expected) in places {
                set(&mut face, b"wght", weight)?;
                set(&mut face, b"opsz", range.coordinate_value(size))?;
                assert_eq!(extent(&face)?, expected, "{format} at weight {weight} and optical size {size}");
            }
            // Between two masters the outline and the advance lie between theirs.
            set(&mut face, b"wght", 400.)?;
            set(&mut face, b"opsz", 48.)?;
            let (right, advance) = extent(&face)?;
            assert!((261..280).contains(&right) && (501..560).contains(&advance), "{format}: {right} and {advance} at 48 points");
        }
        Ok(())
    }

    #[test]
    fn width_and_slant_follow_the_masters_of_every_optical_size() -> TestResult {
        let features = Features { width_axis: true, slant_axis: true, ..features() };
        for format in ["ttf", "otf"] {
            let bytes = compiled(&features, format)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            for (weight, size, right, advance) in [(400., 8., 340., 660.), (900., 8., 610., 910.), (400., 72., 260., 500.)] {
                set(&mut face, b"wght", weight)?;
                set(&mut face, b"opsz", size)?;
                set(&mut face, b"wdth", 75.)?;
                set(&mut face, b"slnt", 0.)?;
                let (narrow, narrow_advance) = extent(&face)?;
                assert!((f64::from(narrow) - right * 0.75).abs() <= 1., "{format} right edge {narrow} at weight {weight}, size {size}");
                assert!(
                    (f64::from(narrow_advance) - advance * 0.75).abs() <= 1.,
                    "{format} advance {narrow_advance} at weight {weight}, size {size}"
                );
                set(&mut face, b"slnt", -12.)?;
                let (slanted, slanted_advance) = extent(&face)?;
                let lean = 650. * 12_f64.to_radians().tan();
                assert!((f64::from(slanted) - right * 0.75 - lean).abs() <= 1.5, "{format} slanted edge {slanted} at weight {weight}, size {size}");
                assert_eq!(slanted_advance, narrow_advance, "{format}: slant keeps the advance");
            }
        }
        Ok(())
    }

    #[test]
    fn a_font_can_vary_by_optical_size_alone() -> TestResult {
        let features = Features {
            optical_size: 10,
            location_masters: vec![master(400, 40, "A=C")],
            location_instances: vec![LocationInstance { weight: 400, optical_size: 40, name: "Display".into() }],
            ..Default::default()
        };
        for format in ["ttf", "otf"] {
            let bytes = compiled(&features, format)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            let axes: Vec<_> =
                face.variation_axes().into_iter().map(|axis| (axis.tag.to_bytes(), axis.min_value, axis.def_value, axis.max_value)).collect();
            assert_eq!(axes, [(*b"opsz", 10., 10., 40.)], "{format}: the regular drawings are at the start of the axis");
            set(&mut face, b"opsz", 40.)?;
            assert_eq!(extent(&face)?, (340, 660));
        }
        Ok(())
    }

    #[test]
    fn named_instances_keep_their_place_on_both_axes() -> TestResult {
        use skrifa::MetadataProvider as _;

        let mut features = features();
        features.width_axis = true;
        features.slant_axis = true;
        features.weight_instances.insert(700, "Bold".into());
        features.location_instances = vec![
            LocationInstance { weight: 400, optical_size: 8, name: "Caption".into() },
            LocationInstance { weight: 700, optical_size: 72, name: "Display Bold".into() },
        ];
        let bytes = compiled(&features, "ttf")?;
        let font = skrifa::FontRef::new(&bytes).map_err(|e| e.to_string())?;
        let name = |id| font.localized_strings(id).english_or_first().map(|name| name.to_string());
        let axes: Vec<_> = font.axes().iter().map(|axis| (axis.tag().to_string(), name(axis.name_id()))).collect();
        let axes: Vec<_> = axes.iter().map(|(tag, name)| (tag.as_str(), name.as_deref())).collect();
        assert_eq!(axes, [("wght", Some("Weight")), ("wdth", Some("Width")), ("slnt", Some("Slant")), ("opsz", Some("Optical Size"))]);
        let instances: Vec<_> =
            font.named_instances().iter().map(|instance| (name(instance.subfamily_name_id()), instance.user_coords().collect::<Vec<_>>())).collect();
        let expected = [
            ("Regular", vec![400., 100., 0., 12.]),
            ("Bold", vec![700., 100., 0., 12.]),
            ("Caption", vec![400., 100., 0., 8.]),
            ("Display Bold", vec![700., 100., 0., 72.]),
        ];
        assert_eq!(instances, expected.map(|(name, place)| (Some(name.to_owned()), place)));
        Ok(())
    }

    #[test]
    fn ligature_carets_follow_the_advance_of_an_optical_size() -> TestResult {
        let rect = |right, advance| (Rect::new(20., 0., right, 650.).to_path(0.1), advance);
        let mut letters = Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(640., 900))]);
        let features = Features {
            ligatures: "fi=ﬁ".into(),
            ligature_carets: "ﬁ=150".into(),
            location_masters: vec![master(400, 72, "ﬁ=W")],
            location_instances: vec![LocationInstance { weight: 400, optical_size: 72, name: "Display".into() }],
            ..Default::default()
        };
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Optical Caret", "", format)?;
            let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
            let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
            db.add_font(bytes);
            let carets = |style| db.face("Optical Caret", style).and_then(|face| face.ligature_carets(gid, 1));
            assert_eq!(carets("Regular"), Some(vec![150.]), "{format}");
            assert_eq!(carets("Display"), Some(vec![225.]), "{format}: the caret keeps its share of the 900-unit advance");
        }
        Ok(())
    }

    #[test]
    fn masters_at_unusable_places_are_refused() {
        let refused = |features: Features| features.apply(&mut drawings()).expect_err("the settings are refused");
        let with = |location_masters| Features { weight_masters: "A=B".into(), location_masters, ..Default::default() };
        let cases = [
            (with(vec![master(400, 0, "A=C")]), "from 1 to 1,000 points"),
            (with(vec![master(1000, 8, "A=C")]), "a weight from 400 to 900"),
            (with(vec![master(400, 12, "A=C")]), "a different optical size"),
            (with(vec![master(400, 8, "A=C"), master(400, 8, "A=D")]), "together"),
            (with(vec![master(400, 8, " ")]), "Enter master rules"),
            (with(vec![master(400, 8, "A=A")]), "one different drawing"),
            (with(vec![master(400, 8, "A=C,A=D")]), "one different drawing"),
            (with(vec![master(400, 8, "A=?")]), "one mapped character"),
            (with(vec![master(400, 8, "C=E"), master(900, 8, "C=D")]), "heavy weight master"),
            (with(vec![master(900, 8, "A=D")]), "weight 400 and optical size 8"),
            (with(vec![master(400, 24, "A=C"), master(400, 72, "E=F")]), "optical size 72 for this glyph"),
            (with((0..17).map(|step| master(400, 20 + step, "A=C")).collect()), "at most 16"),
            (Features { optical_size: 0, ..Default::default() }, "from 1 to 1,000 points"),
            (Features { preview_optical_size: Some(1001), ..Default::default() }, "from 1 to 1,000 points"),
        ];
        for (features, expected) in cases {
            let places = features.location_masters.clone();
            let error = refused(features);
            assert!(error.contains(expected), "{places:?}: {error}");
        }
    }

    #[test]
    fn instances_need_a_place_and_a_name_of_their_own() {
        let instance = |weight, optical_size, name: &str| LocationInstance { weight, optical_size, name: name.into() };
        let refused = |features: Features| features.apply(&mut drawings()).expect_err("the settings are refused");
        for (instances, expected) in [
            (vec![instance(400, 100, "Poster")], "between those of the masters"),
            (vec![instance(700, 12, "Bold")], "a different optical size"),
            (vec![instance(400, 8, "Caption"), instance(400, 72, "caption")], "distinct style name"),
            (vec![instance(400, 8, "Caption"), instance(400, 8, "Small")], "distinct style name"),
            (vec![instance(400, 8, "Regular")], "distinct style name"),
            (vec![instance(400, 8, "Black")], "distinct style name"),
            (vec![instance(400, 8, "Caption Italic")], "upright names"),
        ] {
            let weights = BTreeMap::from([(900, "Black".to_owned())]);
            let error = refused(Features { weight_instances: weights, location_instances: instances.clone(), ..features() });
            assert!(error.contains(expected), "{instances:?}: {error}");
        }
        let sizes_only = Features { weight_masters: String::new(), location_masters: vec![master(400, 8, "A=C")], ..Default::default() };
        let error = refused(Features { location_instances: vec![instance(700, 8, "Bold")], ..sizes_only });
        assert!(error.contains("Add weight masters"), "{error}");
        let error = refused(Features { location_instances: vec![instance(400, 8, "Caption")], ..Default::default() });
        assert!(error.contains("between those of the masters"), "{error}");
    }

    #[test]
    fn setting_a_place_replaces_what_it_held_or_changes_nothing() -> TestResult {
        let mut features = features();
        features.set_location_master(master(400, 24, "A=C"))?;
        features.set_location_master(master(650, 24, "A=D"))?;
        let places: Vec<_> = features.location_masters.iter().map(|master| (master.optical_size, master.weight, master.rules.as_str())).collect();
        assert_eq!(places, [(8, 400, "A=C"), (8, 900, "A=D"), (24, 400, "A=C"), (24, 650, "A=D"), (72, 400, "A=F")]);
        let instance = |optical_size, name: &str| LocationInstance { weight: 400, optical_size, name: name.into() };
        features.set_location_instance(instance(72, "Display"))?;
        features.set_location_instance(instance(8, "Small"))?;
        features.set_location_instance(instance(8, "Caption"))?;
        assert_eq!(features.location_instances, [instance(8, "Caption"), instance(72, "Display")]);

        let before = features.clone();
        for refused in [master(400, 12, "A=C"), master(300, 8, "A=C"), master(400, 8, ""), master(400, 8, "A")] {
            assert!(features.set_location_master(refused.clone()).is_err(), "{refused:?}");
        }
        for refused in [instance(100, "Poster"), instance(24, "Display"), instance(24, "")] {
            assert!(features.set_location_instance(refused.clone()).is_err(), "{refused:?}");
        }
        assert_eq!(features, before);
        features.location_masters = (0..16).map(|step| master(400, 20 + step, "A=C")).collect();
        assert!(features.set_location_master(master(400, 72, "A=C")).is_err(), "the list is full");
        assert!(features.set_location_master(master(400, 20, "A=E")).is_ok(), "a place in the list can still change");
        Ok(())
    }

    #[test]
    fn an_advance_lost_between_the_drawings_is_refused() -> TestResult {
        // The heavy drawing and the one for 72 points each take 400 of the 600 units away.
        let rect = |right, advance| (Rect::new(20., 0., right, 650.).to_path(0.1), advance);
        let mut letters = Letters::from([('A', rect(300., 600)), ('B', rect(180., 200)), ('C', rect(160., 200)), ('D', rect(140., 150))]);
        let mut features = Features { weight_masters: "A=B".into(), location_masters: vec![master(400, 72, "A=C")], ..Default::default() };
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let error = export(&letters, "Optical Proof", "", format).expect_err("the advance would be negative");
            assert!(error.contains("\nA weight 900, optical size 72"), "{format}: {error}");
        }
        features.set_location_master(master(900, 72, "A=D"))?;
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            export(&letters, "Optical Proof", "", format)?;
        }
        Ok(())
    }

    #[test]
    fn an_advance_of_two_between_drawings_is_kept() -> TestResult {
        let rect = |advance| (Rect::new(1., 0., 4., 650.).to_path(0.1), advance);
        let mut letters = Letters::from([('A', rect(10)), ('B', rect(6)), ('C', rect(6))]);
        let features = Features { weight_masters: "A=B".into(), location_masters: vec![master(400, 72, "A=C")], ..Default::default() };
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Optical Proof", "", format)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            set(&mut face, b"wght", 900.)?;
            set(&mut face, b"opsz", 72.)?;
            assert_eq!(advance(&face), Some(2), "{format}");
        }
        Ok(())
    }

    #[test]
    fn a_drawing_keeps_its_advance_where_half_a_unit_of_another_one_counts() -> TestResult {
        let rect = |advance| (Rect::new(20., 0., 300., 650.).to_path(0.1), advance);
        let mut letters = Letters::from([('A', rect(600)), ('B', rect(599)), ('C', rect(600))]);
        let location_masters = vec![master(400, 72, "A=C"), master(650, 72, "A=C")];
        let features = Features { weight_masters: "A=B".into(), location_masters, ..Default::default() };
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Optical Proof", "", format)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            set(&mut face, b"wght", 650.)?;
            set(&mut face, b"opsz", 72.)?;
            assert_eq!(advance(&face), Some(600), "{format}");
        }
        Ok(())
    }

    #[test]
    fn the_narrow_end_of_the_width_axis_keeps_an_advance() -> TestResult {
        // At the narrow end the rounded drawings leave 224 + 227 - 451 units.
        let rect = |right, advance| (Rect::new(20., 0., right, 650.).to_path(0.1), advance);
        let mut letters = Letters::from([('A', rect(300., 601)), ('B', rect(180., 299)), ('C', rect(160., 303))]);
        let location_masters = vec![master(400, 72, "A=C")];
        Features { weight_masters: "A=B".into(), location_masters, width_axis: true, ..Default::default() }.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let error = export(&letters, "Optical Proof", "", format).expect_err("the advance would be 0");
            assert!(error.contains("leave this glyph no advance there."), "{format}: {error}");
        }
        Ok(())
    }

    /// The heavy master reaches the drawing for weight 650 at half its strength, so its change ends in half a unit there.
    #[test]
    fn a_drawing_for_a_weight_and_a_size_keeps_its_advance_at_the_narrow_end() -> TestResult {
        let rect = |advance| (Rect::new(20., 0., 300., 650.).to_path(0.1), advance);
        for [regular, heavy] in [[601, 602], [600, 605], [1, 4]] {
            let mut letters = Letters::from([('A', rect(regular)), ('B', rect(heavy)), ('C', rect(regular)), ('D', rect(1))]);
            let location_masters = vec![master(400, 72, "A=C"), master(650, 72, "A=D")];
            for slant_axis in [false, true] {
                let location_masters = location_masters.clone();
                Features { weight_masters: "A=B".into(), location_masters, width_axis: true, slant_axis, ..Default::default() }
                    .apply(&mut letters)?;
                for format in ["ttf", "otf"] {
                    let bytes = export(&letters, "Optical Proof", "", format)?;
                    let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
                    set(&mut face, b"wght", 650.)?;
                    set(&mut face, b"opsz", 72.)?;
                    for width in [100., 75.] {
                        set(&mut face, b"wdth", width)?;
                        assert_eq!(advance(&face), Some(1), "{format} {regular} to {heavy}, width {width}, slant {slant_axis}");
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_drawing_for_a_size_keeps_its_outline_where_width_and_slant_meet() -> TestResult {
        let rect = |right, top| (Rect::new(20., 0., right, top).to_path(0.1), 400);
        let mut letters = Letters::from([('A', rect(301., 650.)), ('B', rect(302., 652.)), ('C', rect(301., 650.))]);
        let location_masters = vec![master(400, 72, "A=C"), master(525, 72, "A=C")];
        Features { weight_masters: "A=B".into(), location_masters, width_axis: true, slant_axis: true, ..Default::default() }.apply(&mut letters)?;
        let bytes = export(&letters, "Optical Proof", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        for (tag, value) in [(b"wght", 525.), (b"opsz", 72.), (b"wdth", 75.), (b"slnt", -12.)] {
            set(&mut face, tag, value)?;
        }
        // Width and slant move the top-right corner at (301, 650) to 301 - 75 + 138.
        assert_eq!(face.glyph_bounding_box(id).map(|bounds| bounds.x_max), Some(364));
        Ok(())
    }

    #[test]
    fn an_outline_that_leaves_the_coordinates_between_the_drawings_is_refused() -> TestResult {
        let rect = |left: f64| (Rect::new(left, 0., left + 200., 650.).to_path(0.1), 600);
        let mut letters = Letters::from([('A', rect(-12000.)), ('B', rect(12000.)), ('C', rect(12100.)), ('D', rect(12200.))]);
        let mut features = Features { weight_masters: "A=B".into(), location_masters: vec![master(400, 72, "A=C")], ..Default::default() };
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let error = export(&letters, "Optical Proof", "", format).expect_err("the outline would leave the coordinates");
            assert!(error.contains("\nA weight 900, optical size 72") && error.contains("too far"), "{format}: {error}");
        }
        features.set_location_master(master(900, 72, "A=D"))?;
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            export(&letters, "Optical Proof", "", format)?;
        }
        Ok(())
    }

    #[test]
    fn mismatched_drawings_for_an_optical_size_are_refused() {
        let mut letters = drawings();
        let mut triangle = craft_geom::BezPath::new();
        triangle.move_to((20., 0.));
        triangle.line_to((300., 0.));
        triangle.line_to((20., 650.));
        triangle.close_path();
        letters.glyphs.insert('C', (triangle, 600));
        let features = Features { location_masters: vec![master(400, 8, "A=C")], ..Default::default() };
        features.apply(&mut letters).expect("the rules are valid");
        assert!(super::super::check_weight_masters(&letters, 'A').is_err(), "the comparison reports the drawing");
        for format in ["ttf", "otf"] {
            assert!(export(&letters, "Optical Proof", "", format).is_err(), "{format} export refuses the drawing");
        }
    }

    #[test]
    fn empty_slant_parts_do_not_count_toward_the_truetype_limit() -> TestResult {
        let rect = |right| (Rect::new(20., 0., right, 650.).to_path(0.1), 600);
        let mut letters = Letters::from([('A', rect(300.)), ('B', rect(400.)), ('C', rect(500.))]);
        let features = Features {
            location_masters: (13..=23).map(|size| master(400, size, if size.is_multiple_of(2) { "A=B" } else { "A=C" })).collect(),
            width_axis: true,
            slant_axis: true,
            ..Default::default()
        };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Optical Proof", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        set(&mut face, b"opsz", 23.)?;
        assert_eq!(extent(&face)?, (500, 600));
        set(&mut face, b"wdth", 75.)?;
        set(&mut face, b"slnt", -12.)?;
        let lean = (650. * 12_f64.to_radians().tan()).round() as i16;
        assert_eq!(extent(&face)?, (375 + lean, 450));
        Ok(())
    }

    #[test]
    fn a_glyph_with_more_variations_than_a_reader_takes_is_refused() -> TestResult {
        // Neighboring drawings differ in width and height, so each of the 25 varies with the width and the slant too.
        let rect = |right, top, advance| (Rect::new(20., 0., right, top).to_path(0.1), advance);
        let mut letters =
            Letters::from([('A', rect(300., 650., 600)), ('B', rect(500., 700., 800)), ('C', rect(400., 750., 700)), ('D', rect(600., 550., 900))]);
        let rule = |step: u16| if step.is_multiple_of(2) { "A=C" } else { "A=D" };
        let features = Features {
            weight_masters: "A=B".into(),
            intermediate_masters: (0..8).map(|step| (450 + step * 50, rule(step).to_owned())).collect(),
            location_masters: (0..16).map(|step| master(400, 13 + step, rule(step))).collect(),
            width_axis: true,
            slant_axis: true,
            ..Default::default()
        };
        features.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let error = export(&letters, "Optical Proof", "", format).expect_err("the glyph has too many variations");
            assert!(error.contains("Use fewer masters") && error.ends_with('A'), "{format}: the error names the glyph: {error}");
        }
        Features { width_axis: false, slant_axis: false, ..features }.apply(&mut letters)?;
        let bytes = export(&letters, "Optical Proof", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        set(&mut face, b"opsz", 28.)?;
        assert_eq!(extent(&face)?, (600, 900), "the masters alone fit");
        Ok(())
    }

    #[test]
    fn settings_without_optical_sizes_are_read_and_written_as_before() -> TestResult {
        let old = serde_json::json!({"weightMasters": "A=B", "weightInstances": {"700": "Bold"}, "intermediateMasters": {"650": "A=C"}});
        let read: Features = serde_json::from_value(old).map_err(|e| e.to_string())?;
        assert_eq!((read.optical_size, read.preview_optical_size), (DEFAULT_OPTICAL_SIZE, None));
        assert!(read.location_masters.is_empty() && read.location_instances.is_empty());
        let written = serde_json::to_value(&read).map_err(|e| e.to_string())?;
        for key in ["opticalSize", "previewOpticalSize", "locationMasters", "locationInstances"] {
            assert!(written.get(key).is_none(), "{key} is not written");
        }
        let located = Features { optical_size: 14, preview_optical_size: Some(9), ..features() };
        let written = serde_json::to_value(&located).map_err(|e| e.to_string())?;
        assert_eq!(serde_json::from_value::<Features>(written).map_err(|e| e.to_string())?, located);
        Ok(())
    }

    #[test]
    fn dropping_a_drawing_keeps_the_others_of_the_glyph() -> TestResult {
        let mut letters = drawings();
        features().apply(&mut letters)?;
        assert_eq!(letters.plan.weight_sources('A').collect::<String>(), "BCDEF");
        assert_eq!(letters.plan.drop_weight_sources('A', |ch| ch != 'D'), ['D']);
        assert_eq!(letters.plan.weight_sources('A').collect::<String>(), "BCEF");
        assert_eq!(letters.plan.drop_weight_sources('A', |ch| ch != 'B'), ['B']);
        assert_eq!(letters.plan.weight_sources('A').collect::<String>(), "CEF");
        assert_eq!(letters.plan.family_bases(), BTreeSet::from(['A']));
        letters.plan.drop_weight_sources('A', |_| false);
        assert!(letters.plan.family_bases().is_empty());
        Ok(())
    }

    /// Adding up the variations of the drawings gives each drawing back at its own place, wherever the drawings are.
    #[test]
    fn the_variations_reproduce_every_drawing() {
        let layouts: [&[(u16, u16)]; 4] = [
            // Three sizes and three weights at each end.
            &[(400, 8), (650, 8), (900, 8), (400, 72), (650, 72), (900, 72)],
            // Drawings inside both axes, crossing each other's regions.
            &[(400, 72), (500, 20), (800, 30), (600, 40), (700, 20), (500, 60), (900, 72)],
            // Many sizes on one side, some only at a heavier weight.
            &[(400, 6), (400, 8), (400, 10), (550, 7), (900, 9), (900, 6)],
            // One drawing on each side.
            &[(400, 11), (400, 13)],
        ];
        for layout in layouts {
            let sizes = || layout.iter().map(|&(_, size)| size);
            let features = Features { location_masters: sizes().map(|size| master(400, size, "A=B")).collect(), ..Default::default() };
            let range = features.optical_range().unwrap();
            let locations: Vec<_> =
                layout.iter().map(|&(weight, size)| [super::super::normalized_weight(weight).to_bits(), range.normalized(size)]).collect();
            let regions = optical_regions(&locations).into_iter().enumerate();
            // The drawings on one axis come before those on both, as the plan of a font orders them.
            let mut masters: Vec<_> = regions.map(|(source, region)| DrawnMaster { character: 'A', source, region }).collect();
            masters.sort_by_key(|master| master.region[0].peak != 0);
            let value = |master: &DrawnMaster| 100. + 37. * (master.source * master.source) as f64;
            let mut variations: Vec<f64> = Vec::new();
            for index in 0..masters.len() {
                let earlier: f64 = influences(&masters, index).into_iter().map(|(other, share)| variations[other] * share).sum();
                variations.push(value(&masters[index]) - earlier);
            }
            for master in &masters {
                let sum: f64 = masters.iter().zip(&variations).map(|(other, variation)| other.influence_at(master) * variation).sum();
                assert!((sum - value(master)).abs() < 1e-6, "{sum} is not {} for drawing {} of {layout:?}", value(master), master.source);
            }
        }
    }
}
