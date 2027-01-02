//! Automatic margins, and kerning pairs suggested from the outlines.

use craft_geom::{Affine, BezPath, PathEl, Point, Rect, Shape, kurbo};

/// The widest advance that automatic spacing gives.
pub const MAX_AUTO_ADVANCE: u16 = 16_000;

/// `source` moved so that `visible` starts at `margin`, and the advance with `margin` on each side.
pub fn spacing_from_visible(source: &BezPath, visible: &BezPath, margin: u16) -> Result<(BezPath, u16), String> {
    let (bounds, advance) = fitted_advance(visible, margin)?;
    Ok((translate_to_margin(source, bounds, margin)?, advance))
}

/// The bounds of `visible`, and its advance with `margin` units on each side.
pub fn fitted_advance(visible: &BezPath, margin: u16) -> Result<(Rect, u16), String> {
    let bounds = spacing_bounds(visible)?;
    let advance = bounds.width().ceil() + 2. * f64::from(margin);
    if advance > f64::from(MAX_AUTO_ADVANCE) {
        return Err(SPACING_LIMIT.into());
    }
    Ok((bounds, advance as u16))
}

/// `source` moved so that `visible` starts at `margin`.
pub fn fit_origin(source: &BezPath, visible: &BezPath, margin: u16) -> Result<BezPath, String> {
    translate_to_margin(source, spacing_bounds(visible)?, margin)
}

const SPACING_LIMIT: &str = "Use a nonempty outline and margins that fit a 16,000-unit advance.";

fn spacing_bounds(visible: &BezPath) -> Result<Rect, String> {
    let bounds = visible.bounding_box();
    if !visible.is_finite() || bounds.width() <= 0. || bounds.height() <= 0. {
        return Err(SPACING_LIMIT.into());
    }
    Ok(bounds)
}

fn translate_to_margin(source: &BezPath, bounds: Rect, margin: u16) -> Result<BezPath, String> {
    let fitted = Affine::translate((f64::from(margin) - bounds.x0, 0.)) * source;
    crate::design::validate_coordinates(&fitted)?;
    Ok(fitted)
}

const COMPLEX: &str = "Simplify the glyphs or use a shorter sample for kerning.";

struct Edge {
    start: Point,
    end: Point,
    left: bool,
}

impl Edge {
    fn x(&self, y: f64) -> f64 {
        if self.start.y == self.end.y {
            return if self.left { self.start.x.max(self.end.x) } else { self.start.x.min(self.end.x) };
        }
        let t = (y - self.start.y) / (self.end.y - self.start.y);
        self.start.x + t * (self.end.x - self.start.x)
    }
}

fn pair_adjustment(left: &BezPath, advance: u16, right: &BezPath, gap: u16, budget: &mut usize) -> Result<Option<i16>, String> {
    let mut edges = Vec::new();
    for (path, is_left) in [(left, true), (right, false)] {
        if path.elements().len() > 32000 {
            return Err(COMPLEX.into());
        }
        crate::design::validate_coordinates(path)?;
        let mut first = Point::ZERO;
        let mut last = first;
        let remaining = std::cell::Cell::new((*budget).min(65536));
        let input = path.iter().take_while(|_| remaining.get() > 0);
        kurbo::flatten(input, 0.1, |el| {
            let p = match el {
                PathEl::MoveTo(p) => {
                    first = p;
                    last = p;
                    return;
                }
                PathEl::LineTo(p) => p,
                PathEl::ClosePath => first,
                _ => return,
            };
            if p != last && remaining.get() > 0 {
                remaining.set(remaining.get() - 1);
                let (start, end) = if p.y < last.y { (p, last) } else { (last, p) };
                edges.push(Edge { start, end, left: is_left });
            }
            last = p;
        });
        if remaining.get() == 0 {
            return Err(COMPLEX.into());
        }
    }
    edges.sort_unstable_by(|a, b| a.start.y.total_cmp(&b.start.y));
    let mut space = f64::INFINITY;
    let mut active: Vec<&Edge> = Vec::new();
    for edge in &edges {
        *budget = budget.checked_sub(active.len() + 1).ok_or(COMPLEX)?;
        active.retain(|prev| prev.end.y >= edge.start.y);
        for prev in &active {
            if prev.left == edge.left {
                continue;
            }
            let (a, b) = if edge.left { (edge, *prev) } else { (*prev, edge) };
            for y in [edge.start.y, edge.end.y.min(prev.end.y)] {
                space = space.min(f64::from(advance) + b.x(y) - a.x(y));
            }
        }
        active.push(edge);
    }
    if !space.is_finite() {
        return Ok(None);
    }
    let minimum = if advance == 0 { 0. } else { 1. - f64::from(advance) };
    let delta = (f64::from(gap) - space).ceil().max(minimum);
    Ok((delta >= f64::from(i16::MIN) && delta <= f64::from(i16::MAX)).then_some(delta as i16))
}

/// The kerning pairs `existing` with those added that bring neighbors in `sample` to `gap` units apart. Neighbors that
/// `classes` has an adjustment for get no pair, which would take the place of that adjustment.
pub fn suggest_pairs(
    glyphs: &std::collections::BTreeMap<char, (BezPath, u16)>,
    sample: &str,
    existing: &str,
    classes: &crate::kerning::KerningClasses,
    gap: u16,
) -> Result<String, String> {
    let by_class: std::collections::BTreeSet<_> = classes
        .with_amounts(|amounts| sample.chars().take(79).zip(sample.chars().skip(1)).filter(|&(a, b)| amounts.get(a, b).is_some()).collect())?;
    let parsed = crate::design::parse_pairs(existing)?;
    let mut remaining = crate::design::MAX_PAIRS - parsed.len();
    for ch in sample.chars().take(80) {
        if let Some((path, _)) = glyphs.get(&ch) {
            crate::design::validate_coordinates(path).map_err(|e| format!("{e}\n{ch}"))?;
            if path.is_empty() || path.area() == 0. {
                return Err(crate::design::empty_glyph(ch));
            }
        }
    }
    let mut budget = 500_000;
    let mut seen: std::collections::BTreeSet<_> = parsed.into_iter().map(|(a, b, _)| (a, b)).chain(by_class).collect();
    let mut result = existing.to_owned();
    for (a, b) in sample.chars().take(79).zip(sample.chars().skip(1)) {
        if remaining == 0 {
            break;
        }
        if !seen.insert((a, b)) {
            continue;
        }
        let (Some((left, width)), Some((right, _))) = (glyphs.get(&a), glyphs.get(&b)) else {
            continue;
        };
        if let Some(delta) = pair_adjustment(left, *width, right, gap, &mut budget)?.filter(|d| *d != 0) {
            if !result.trim().is_empty() {
                result.push_str(", ");
            }
            result.push_str(&format!("{a}{b} {delta}"));
            remaining -= 1;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggestions_never_reverse_the_advance() {
        let left = Rect::new(10., 0., 50., 200.).to_path(0.1);
        let right = Rect::new(400., 0., 450., 200.).to_path(0.1);
        assert_eq!(pair_adjustment(&left, 500, &right, 40, &mut 500_000), Ok(Some(-499)));
        assert_eq!(pair_adjustment(&left, 0, &right, 40, &mut 500_000), Ok(Some(0)));
    }
    #[test]
    fn staggered_serifs_only_face_the_opposite_stem() {
        let mut left = Rect::new(0., 0., 100., 700.).to_path(0.1);
        left.extend(Rect::new(100., 1., 250., 2.).to_path(0.1));
        let mut right = Rect::new(200., 0., 300., 700.).to_path(0.1);
        right.extend(Rect::new(50., 3., 200., 4.).to_path(0.1));
        assert_eq!(pair_adjustment(&left, 450, &right, 80, &mut 500_000).ok().flatten(), Some(-320));
    }
    #[test]
    fn keeps_thin_serifs_clear() {
        let block = Rect::new(50., 0., 450., 700.).to_path(0.1);
        let mut left = block.clone();
        left.extend(Rect::new(450., 1., 510., 2.).to_path(0.1));
        assert_eq!(pair_adjustment(&left, 500, &block, 80, &mut 500_000).ok().flatten(), Some(40));
    }
    #[test]
    fn comma_suggestions_use_the_font_pair_syntax() {
        let block = Rect::new(50., 0., 450., 700.).to_path(0.1);
        let glyphs = [('A', (block.clone(), 500)), (',', (block, 500))].into();
        assert_eq!(suggest_pairs(&glyphs, "A,A", "A, -12", &Default::default(), 80).unwrap_or_default(), "A, -12, ,A -20");
    }
    #[test]
    fn suggestions_leave_pairs_of_kerning_classes_alone() -> Result<(), String> {
        use crate::kerning::{KerningClasses, PairAdjustment};
        let block = Rect::new(50., 0., 450., 700.).to_path(0.1);
        let glyphs = [('A', (block.clone(), 500)), ('V', (block, 500))].into();
        let mut classes = KerningClasses::default();
        classes.add_class(true, "A", "A")?;
        classes.add_class(false, "V", "V")?;
        assert_eq!(suggest_pairs(&glyphs, "AVA", "", &classes, 80)?, "AV -20, VA -20", "classes without a pair adjust nothing");
        classes.pairs.push(PairAdjustment { left: "A".into(), right: "V".into(), amount: 0 });
        assert_eq!(suggest_pairs(&glyphs, "AVA", "", &classes, 80)?, "VA -20");
        Ok(())
    }
    #[test]
    fn suggestions_keep_manual_pairs_and_skip_unmapped_text() {
        let block = Rect::new(50., 0., 450., 700.).to_path(0.1);
        let glyphs = [('A', (block.clone(), 500)), ('V', (block, 500))].into();
        let classes = Default::default();
        let pairs = suggest_pairs(&glyphs, "AVAVA V?V", "AV -12", &classes, 80).unwrap_or_default();
        assert_eq!(pairs, "AV -12, VA -20");
        assert_eq!(suggest_pairs(&glyphs, "AVAVA", &pairs, &classes, 80).unwrap_or_default(), pairs);
        let full = (0..10920).filter_map(|i| char::from_u32(0x4e00 + i)).map(|ch| format!("{ch}V -5")).collect::<Vec<_>>().join(", ");
        assert!(suggest_pairs(&glyphs, "AV", &full, &classes, 80).is_ok_and(|pairs| pairs == full));
    }
    #[test]
    fn suggestions_name_the_letter_that_is_not_drawn() {
        let block = Rect::new(50., 0., 450., 700.).to_path(0.1);
        let glyphs = [('A', (block, 500)), ('V', (BezPath::new(), 500))].into();
        assert_eq!(suggest_pairs(&glyphs, "AV", "", &Default::default(), 80), Err(crate::design::empty_glyph('V')));
    }
    #[test]
    fn margins_translate_without_rescaling() -> Result<(), String> {
        let path = Rect::new(-12., -25., 388., 775.).to_path(0.1);
        let (p, w) = spacing_from_visible(&path, &path, 40)?;
        assert_eq!(p.bounding_box(), Rect::new(40., -25., 440., 775.));
        assert_eq!(w, 480);
        let empty = BezPath::new();
        assert!(spacing_from_visible(&empty, &empty, 40).is_err());
        let mut curve = BezPath::new();
        curve.move_to((0., 0.));
        curve.curve_to((16000., 100.), (200., 300.), (0., 500.));
        curve.close_path();
        assert!(spacing_from_visible(&curve, &curve, 50).is_err());
        Ok(())
    }
    #[test]
    fn kerning_accounts_for_the_facing_edges() {
        let block = Rect::new(50., 0., 450., 700.).to_path(0.1);
        assert_eq!(pair_adjustment(&block, 500, &block, 80, &mut 500_000).ok().flatten(), Some(-20));
        assert_eq!(pair_adjustment(&block, 400, &block, 80, &mut 500_000).ok().flatten(), Some(80));
        let dot = Rect::new(50., 800., 450., 850.).to_path(0.1);
        assert_eq!(pair_adjustment(&block, 500, &dot, 80, &mut 500_000).ok().flatten(), None);
    }
}
