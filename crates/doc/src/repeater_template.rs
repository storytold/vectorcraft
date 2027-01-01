//! Match named template areas to source artwork and repeat the resulting tile.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::repeater::MAX_REPEATER_CELLS;
use crate::repeater_path::STEP_SLACK;
use crate::{Node, NodeKind, RepeatKind, RepeatSpec, VariantBases};

/// A named object overrides the name of its symbol definition.
pub fn template_name(node: &Node) -> Option<&str> {
    node.name.as_deref().filter(|name| !name.is_empty()).or(match &node.kind {
        NodeKind::SymbolInstance { symbol, .. } => Some(symbol.as_str()),
        _ => None,
    })
}

/// [`template_name`] in a document: an unnamed instance of a symbol's variant has the symbol's name, also
/// once print has replaced the instance with its art ([`crate::NodeExtras::laid_out_as`]). `base_symbol`
/// gives the symbol that a symbol of the document is listed as ([`crate::VariantLookup::base_symbol`],
/// [`crate::SymbolBoxes::base_symbol`]).
pub fn template_name_in<'a>(node: &'a Node, base_symbol: impl FnOnce(&'a str) -> &'a str) -> Option<&'a str> {
    let node = node.extras().laid_out_as.as_deref().unwrap_or(node);
    let name = template_name(node)?;
    let own = node.name.as_deref().is_some_and(|own| !own.is_empty());
    Some(if own { name } else { base_symbol(name) })
}

/// The named areas from the template group, snapshotted in its own centered frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeaterTemplate {
    tile: Rect,
    areas: Vec<TemplateArea>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateArea {
    pub name: String,
    pub bounds: Rect,
}

impl RepeaterTemplate {
    pub fn new(mut areas: Vec<TemplateArea>) -> Option<Self> {
        let tile = areas.iter().map(|area| area.bounds).reduce(|a, b| a.union(b))?;
        let to_origin = tile.center().to_vec2();
        for area in &mut areas {
            area.bounds = area.bounds - to_origin;
        }
        let value = Self { tile: tile - to_origin, areas };
        value.valid().then_some(value)
    }

    pub fn areas(&self) -> &[TemplateArea] {
        &self.areas
    }

    pub(crate) fn valid(&self) -> bool {
        positive(self.tile)
            && (1..=MAX_REPEATER_CELLS).contains(&self.areas.len())
            && self.areas.iter().all(|area| !area.name.is_empty() && positive(area.bounds) && self.tile.contains_rect(area.bounds))
    }

    pub(crate) fn placements(&self, region: Rect, sources: &[NamedTile<'_>], reverse_rows: bool) -> Option<Vec<TemplatePlacement>> {
        let areas: Vec<_> = self.areas.iter().map(|area| NamedTile { name: &area.name, bounds: area.bounds }).collect();
        ordered_template_placements(self.tile, region, &areas, sources, reverse_rows)
    }

    pub(crate) fn scale(&mut self, sx: f64, sy: f64) {
        let transform = Affine::scale_non_uniform(sx, sy);
        self.tile = transform.transform_rect_bbox(self.tile);
        for area in &mut self.areas {
            area.bounds = transform.transform_rect_bbox(area.bounds);
        }
    }
}

impl RepeatSpec {
    /// Would the areas of this Repeater's template take other art when symbol `from` is renamed to
    /// `to`? They would when an instance without a name of its own matches an area named `from`, or
    /// comes to match one named `to` that another object matches already. An instance of a variant
    /// matches by the name `bases` gives.
    pub fn symbol_rename_moves_template_art(&self, from: &str, to: &str, bases: &VariantBases) -> bool {
        let RepeatKind::Repeater(grid) = &self.kind else { return false };
        let (Some(template), art) = (grid.template.as_deref(), self.repeated()) else { return false };
        let taken =
            |name: &str| template.areas.iter().any(|area| area.name == name) && art.iter().any(|node| name_with_bases(node, bases) == Some(name));
        art.iter().any(|node| unnamed_instance_of(node, from, bases)) && (taken(from) || taken(to))
    }

    /// Keeps the art that the areas of this Repeater's template take when symbol `from` is renamed to
    /// `to`: the areas named `from` take the new name, or, when that would mix up the art of other
    /// objects, the instances of the symbol or of its variants without a name of their own take the
    /// name `from`.
    pub fn keep_template_art(&mut self, from: &str, to: &str, bases: &VariantBases) {
        let count = self.repeated().len();
        let others = |node: &Arc<Node>| {
            name_with_bases(node, bases).is_some_and(|name| name == to || (name == from && !unnamed_instance_of(node, from, bases)))
        };
        let RepeatKind::Repeater(grid) = &mut self.kind else { return };
        let Some(template) = &mut grid.template else { return };
        if template.areas.iter().any(|area| area.name == to) || self.source.iter().take(count).any(others) {
            for node in self.source.iter_mut().take(count).filter(|node| unnamed_instance_of(node, from, bases)) {
                Arc::make_mut(node).name = Some(from.to_string());
            }
        } else {
            for area in template.areas.iter_mut().filter(|area| area.name == from) {
                area.name = to.to_string();
            }
        }
    }
}

/// Is `node` an instance of `symbol`, or of a variant of it, without a name of its own?
fn unnamed_instance_of(node: &Node, symbol: &str, bases: &VariantBases) -> bool {
    node.name.as_deref().is_none_or(str::is_empty)
        && matches!(&node.kind, NodeKind::SymbolInstance { .. })
        && name_with_bases(node, bases) == Some(symbol)
}

/// The name of `node` for the areas of a template, with the base symbols that `bases` gives.
fn name_with_bases<'a>(node: &'a Node, bases: &'a VariantBases) -> Option<&'a str> {
    let name = template_name(node)?;
    let own = node.name.as_deref().is_some_and(|own| !own.is_empty());
    Some(bases.get(name).filter(|_| !own).map_or(name, String::as_str))
}

#[derive(Clone, Copy)]
pub struct NamedTile<'a> {
    pub name: &'a str,
    pub bounds: Rect,
}

#[derive(Clone, Copy, Debug)]
pub struct TemplatePlacement {
    pub area: usize,
    pub source: usize,
    pub art_transform: Affine,
    pub area_transform: Affine,
}

/// Fill the region with the template. Each named area takes the first source with that name.
/// Artwork is centered and proportionally fitted to its area. The caller can use
/// `area_transform` to move the area's original outline with the artwork.
/// An invalid extent, non-finite fit, or placement beyond the work budget returns `None`.
pub fn template_placements(tile: Rect, region: Rect, areas: &[NamedTile<'_>], sources: &[NamedTile<'_>]) -> Option<Vec<TemplatePlacement>> {
    ordered_template_placements(tile, region, areas, sources, false)
}

fn ordered_template_placements(
    tile: Rect,
    region: Rect,
    areas: &[NamedTile<'_>],
    sources: &[NamedTile<'_>],
    reverse_rows: bool,
) -> Option<Vec<TemplatePlacement>> {
    if !(positive(tile) && positive(region)) {
        return None;
    }
    let mut named = BTreeMap::new();
    for (index, source) in sources.iter().enumerate() {
        if !source.name.is_empty() && positive(source.bounds) {
            named.entry(source.name).or_insert((index, source.bounds));
        }
    }
    let matched: Vec<_> = areas
        .iter()
        .enumerate()
        .filter_map(|(area, entry)| {
            let &(source, source_bounds) = named.get(entry.name)?;
            positive(entry.bounds).then_some((area, source, entry.bounds, source_bounds))
        })
        .map(|(area, source, bounds, source_bounds)| {
            let scale = (bounds.width() / source_bounds.width()).min(bounds.height() / source_bounds.height());
            let transform =
                Affine::translate(bounds.center().to_vec2()) * Affine::scale(scale) * Affine::translate(-source_bounds.center().to_vec2());
            (scale > 0.0 && transform.is_finite()).then_some((area, source, bounds, transform))
        })
        .collect::<Option<Vec<_>>>()?;
    if matched.is_empty() {
        return Some(Vec::new());
    }
    let columns = tile_indices((region.x0, region.x1), tile.x0, tile.width(), |offset| {
        matched.iter().any(|(_, _, bounds, _)| reaches((bounds.x0 + offset, bounds.x1 + offset), (region.x0, region.x1)))
    })?;
    let rows = tile_indices((region.y0, region.y1), tile.y0, tile.height(), |offset| {
        matched.iter().any(|(_, _, bounds, _)| reaches((bounds.y0 + offset, bounds.y1 + offset), (region.y0, region.y1)))
    })?;
    // With no column to place in, the rows would cost work that the limit below does not see.
    if columns.is_empty() || rows.is_empty() {
        return Some(Vec::new());
    }
    let count = |range: &Range<i64>| usize::try_from(range.end.checked_sub(range.start)?).ok();
    let budget = count(&columns)?.checked_mul(count(&rows)?)?.checked_mul(matched.len())?;
    if budget > MAX_REPEATER_CELLS {
        return None;
    }
    let mut placements = Vec::new();
    // Match pattern paint order, reversing rows after a reflection.
    for index in rows.clone() {
        let row = if reverse_rows { index } else { rows.end - 1 - (index - rows.start) };
        for column in columns.clone().rev() {
            let offset = Vec2::new(column as f64 * tile.width(), row as f64 * tile.height());
            let translation = Affine::translate(offset);
            for &(area, source, bounds, transform) in &matched {
                if overlaps(bounds + offset, region) {
                    let art_transform = translation * transform;
                    if !art_transform.is_finite() {
                        return None;
                    }
                    placements.push(TemplatePlacement { area, source, art_transform, area_transform: translation });
                }
            }
        }
    }
    Some(placements)
}

/// Whether an area overlaps the region by more than the rounding of their shared edge.
fn overlaps(area: Rect, region: Rect) -> bool {
    reaches((area.x0, area.x1), (region.x0, region.x1)) && reaches((area.y0, area.y1), (region.y0, region.y1))
}

/// [`overlaps`] along one axis.
fn reaches(area: (f64, f64), region: (f64, f64)) -> bool {
    let overlap = area.1.min(region.1) - area.0.max(region.0);
    overlap > (area.1 - area.0).min(region.1 - region.0) * STEP_SLACK
}

/// Indices of the grid tiles that can overlap the region along one axis. `reached` tells whether
/// any area of the tile at an offset overlaps it. Every tile with such an area is included.
fn tile_indices(region: (f64, f64), origin: f64, step: f64, reached: impl Fn(f64) -> bool) -> Option<Range<i64>> {
    // The quotients are rounded, so start one tile further out on each side.
    let first = ((region.0 - origin) / step).floor() - 1.0;
    let end = ((region.1 - origin) / step).ceil() + 1.0;
    // Adjacent integers must remain distinct when converted back to floating-point offsets.
    let exact = -((1_u64 << 53) as f64)..=(1_u64 << 53) as f64;
    let mut tiles = (exact.contains(&first) && exact.contains(&end)).then_some(first as i64..end as i64)?;
    // Drop the added tile and one that only touches the region, so neither counts toward the work limit.
    for _ in 0..2 {
        if !tiles.is_empty() && !reached(tiles.start as f64 * step) {
            tiles.start += 1;
        }
        if !tiles.is_empty() && !reached((tiles.end - 1) as f64 * step) {
            tiles.end -= 1;
        }
    }
    Some(tiles)
}

/// Whether a template can place art or an area with `bounds`: finite, with positive width and height.
pub(crate) fn positive(bounds: Rect) -> bool {
    bounds.is_finite() && bounds.width().is_finite() && bounds.height().is_finite() && bounds.width() > 0.0 && bounds.height() > 0.0
}

#[cfg(test)]
mod tests {
    use super::{NamedTile, template_placements};
    use craft_geom::Rect;

    #[test]
    fn template_individual_fits_reject_zero_and_nonfinite_transforms() {
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let area = NamedTile { name: "tile", bounds: tile };
        for bounds in [Rect::ZERO, Rect::new(0.0, 0.0, f64::INFINITY, 1.0)] {
            let source = NamedTile { name: "tile", bounds };
            assert!(template_placements(tile, tile, &[area], &[source]).unwrap().is_empty());
        }
        let overflow = NamedTile { name: "tile", bounds: Rect::new(0.0, 0.0, 1e-320, 1e-320) };
        assert!(template_placements(tile, tile, &[area], &[overflow]).is_none());
        let source = NamedTile { name: "tile", bounds: Rect::new(0.0, 0.0, 1e-10, 1e-10) };
        let copies = template_placements(tile, tile, &[area], &[source]).unwrap();
        assert_eq!(copies.len(), 1);
        assert!(copies[0].art_transform.is_finite());
        assert!(template_placements(tile, Rect::ZERO, &[area], &[source]).is_none());
    }

    #[test]
    fn each_named_area_uses_its_source_in_the_original_template_and_adjacent_tiles() {
        let tile = Rect::new(20.0, 20.0, 40.0, 40.0);
        let areas = [
            NamedTile { name: "left", bounds: Rect::new(20.0, 20.0, 30.0, 40.0) },
            NamedTile { name: "right", bounds: Rect::new(30.0, 20.0, 40.0, 40.0) },
            NamedTile { name: "unmatched", bounds: tile },
        ];
        let sources = [
            NamedTile { name: "right", bounds: Rect::new(-3.0, -3.0, 3.0, 3.0) },
            NamedTile { name: "left", bounds: Rect::new(0.0, 0.0, 10.0, 20.0) },
        ];
        let result = template_placements(tile, Rect::new(20.0, 20.0, 60.0, 40.0), &areas, &sources).expect("valid layout");
        assert_eq!(result.len(), 4);
        for copy in result {
            assert_eq!(areas[copy.area].name, sources[copy.source].name);
            let fitted = copy.art_transform.transform_rect_bbox(sources[copy.source].bounds);
            let placed_area = copy.area_transform.transform_rect_bbox(areas[copy.area].bounds);
            assert!(placed_area.contains_rect(fitted));
            assert_eq!(fitted.center(), placed_area.center());
        }
    }

    #[test]
    fn a_thin_target_uses_its_actual_tile_count_for_the_work_limit() {
        let tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        let area = NamedTile { name: "unit", bounds: tile };
        let target = Rect::new(-20_000.0, 0.0, 20_000.0, 1.0);
        assert_eq!(template_placements(tile, target, &[area], &[area]).unwrap().len(), 40_000);

        let too_wide = Rect::new(0.0, 0.0, (super::MAX_REPEATER_CELLS + 1) as f64, 1.0);
        assert!(template_placements(tile, too_wide, &[area], &[area]).is_none());
    }

    #[test]
    fn a_tile_past_the_target_by_rounding_gets_no_copy_but_a_narrow_overlap_does() {
        let tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        let area = NamedTile { name: "unit", bounds: tile };
        let count = |x0, x1| template_placements(tile, Rect::new(x0, 0.0, x1, 1.0), &[area], &[area]).unwrap().len();
        assert_eq!(count(-1e-12, 3.0 + 1e-12), 3);
        assert_eq!(count(1e-12, 3.0 - 1e-12), 3);
        assert_eq!(count(-0.0005, 3.0005), 5);
        // Far from the origin, a tile that overlaps the target by a sliver still counts.
        assert_eq!(count(1_000_000.999_5, 1_000_001.0), 1);
        // So does an area that is narrow next to its tile, when the target holds all of it.
        let tile = Rect::new(0.0, 0.0, 1e5, 1.0);
        let narrow = NamedTile { name: "narrow", bounds: Rect::new(0.0, 0.0, 1e-5, 1.0) };
        let copies = template_placements(tile, Rect::new(0.0, 0.0, 1e5 + 5e-5, 1.0), &[narrow], &[narrow]).unwrap();
        assert_eq!(copies.len(), 2);
    }

    #[test]
    fn a_tile_far_from_the_template_that_overlaps_the_target_by_a_sliver_gets_a_copy() {
        let tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        let wide = NamedTile { name: "wide", bounds: tile };
        let half = NamedTile { name: "half", bounds: Rect::new(0.0, 0.0, 0.5, 1.0) };
        let source = |name| NamedTile { name, bounds: tile };
        let (low, high) = (1_000_000.0, 1_000_001.0);
        // Both slivers are just over one part in a billion of the tile's width.
        let slivers = [
            (Rect::new(low - 1.05e-9, 0.0, high, 1.0), 999_999.0),
            (Rect::new(low, 0.0, high + 1.05e-9, 1.0), 1_000_001.0),
            (Rect::new(0.0, low - 1.05e-9, 1.0, high), 999_999.0),
            (Rect::new(0.0, low, 1.0, high + 1.05e-9), 1_000_001.0),
        ];
        for (target, past) in slivers {
            // A narrower area in the template does not change where the wide one goes.
            for (areas, sources) in [(&[wide][..], &[source("wide")][..]), (&[wide, half][..], &[source("wide"), source("half")][..])] {
                let copies = template_placements(tile, target, areas, sources).unwrap();
                let wide: Vec<_> = copies.iter().filter(|copy| copy.area == 0).map(|copy| copy.area_transform.translation()).collect();
                assert_eq!(wide.len(), 2, "{target:?}");
                assert!(wide.iter().any(|at| at.x.max(at.y) == past), "{target:?}: {wide:?}");
            }
        }
    }

    #[test]
    fn tiles_past_the_target_by_rounding_do_not_count_toward_the_work_limit() {
        let tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        let area = NamedTile { name: "unit", bounds: tile };
        let width = super::MAX_REPEATER_CELLS as f64;
        for error in [-1e-10, 0.0, 1e-10] {
            let target = Rect::new(-error, -error, width + error, 1.0 + error);
            let copies = template_placements(tile, target, &[area], &[area]).map(|copies| copies.len());
            assert_eq!(copies, Some(super::MAX_REPEATER_CELLS), "off by {error}");
        }
    }

    #[test]
    fn a_long_target_that_misses_every_area_does_not_visit_its_tiles() {
        let tile = Rect::new(0.0, 0.0, 1.0, 1.0);
        let right = NamedTile { name: "corner", bounds: Rect::new(0.5, 0.5, 1.0, 1.0) };
        for target in [Rect::new(0.1, 0.0, 0.2, 1e12), Rect::new(0.0, 0.1, 1e12, 0.2)] {
            assert_eq!(template_placements(tile, target, &[right], &[right]).map(|copies| copies.len()), Some(0), "{target:?}");
        }
    }

    #[test]
    fn a_subarea_outside_the_target_does_not_get_a_copy() {
        let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        let area = NamedTile { name: "right", bounds: Rect::new(10.0, 0.0, 20.0, 20.0) };
        // The second target reaches the area only by rounding.
        for width in [8.0, 10.0 + 1e-12] {
            let output = template_placements(tile, Rect::new(0.0, 0.0, width, 20.0), &[area], &[area]).expect("valid layout");
            assert!(output.is_empty(), "a target {width} pt wide");
        }
    }

    #[test]
    fn a_translated_fit_that_overflows_rejects_the_whole_layout() {
        let u = 2.0_f64.powi(1020);
        let tile = Rect::new(0.0, 0.0, u, 1.0);
        let area = NamedTile { name: "tile", bounds: tile };
        let source = NamedTile { name: "tile", bounds: Rect::new(-7.0 * u, 0.0, -6.0 * u, 1.0) };
        assert!(template_placements(tile, Rect::new(0.0, 0.0, 12.0 * u, 1.0), &[area], &[source]).is_none());
        let nine = template_placements(tile, Rect::new(0.0, 0.0, 9.0 * u, 1.0), &[area], &[source]).expect("finite layout");
        assert_eq!(nine.len(), 9);
        assert!(nine.iter().all(|copy| copy.art_transform.is_finite()));
    }
}
