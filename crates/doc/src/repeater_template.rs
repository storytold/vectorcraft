//! Match named template areas to source artwork and repeat the resulting tile.

use std::collections::BTreeMap;
use std::ops::Range;

use craft_geom::{Affine, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::repeater::MAX_REPEATER_CELLS;
use crate::repeater_path::STEP_SLACK;
use crate::{Node, NodeKind};

/// A named object overrides the name of its symbol definition.
pub fn template_name(node: &Node) -> Option<&str> {
    node.name.as_deref().filter(|name| !name.is_empty()).or(match &node.kind {
        NodeKind::SymbolInstance { symbol, .. } => Some(symbol.as_str()),
        _ => None,
    })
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
    let narrowest = |side: fn(&Rect) -> f64| matched.iter().map(|(_, _, bounds, _)| side(bounds)).fold(f64::INFINITY, f64::min);
    let columns = tile_indices(region.x0, region.x1, tile.x0, tile.width(), narrowest(Rect::width))?;
    let rows = tile_indices(region.y0, region.y1, tile.y0, tile.height(), narrowest(Rect::height))?;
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
    let common = area.intersect(region);
    let reaches = |overlap: f64, area: f64, region: f64| overlap > area.min(region) * STEP_SLACK;
    reaches(common.width(), area.width(), region.width()) && reaches(common.height(), area.height(), region.height())
}

/// Indices of the grid tiles that overlap this half-open interval. A tile that overlaps it by less
/// than [`overlaps`] asks of the `narrowest` area is left out.
fn tile_indices(min: f64, max: f64, origin: f64, step: f64, narrowest: f64) -> Option<Range<i64>> {
    let slack = narrowest.min(max - min) / step * STEP_SLACK;
    let first = ((min - origin) / step + slack).floor();
    let end = ((max - origin) / step - slack).ceil().max(first + 1.0);
    // Adjacent integers must remain distinct when converted back to floating-point offsets.
    let exact = -((1_u64 << 53) as f64)..=(1_u64 << 53) as f64;
    (exact.contains(&first) && exact.contains(&end) && end > first).then_some(first as i64..end as i64)
}

fn positive(bounds: Rect) -> bool {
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
