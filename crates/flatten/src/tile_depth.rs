//! The patterns in the art of a tile that is taken out of its pattern, drawn as deep as they were.
//!
//! A pattern inside [`MAX_TILE_DEPTH`] tiles is drawn in one paint
//! ([`PatternDef::stand_in_paint`]). Art that expansion places on the page is inside one tile fewer
//! than before, so without a change a pattern in it at that depth would draw its tiles.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_brush::BrushLookup;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, PatternDef, StandIn, add_pattern};
use vectorcraft_doc::swatches::map_node_paints;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};

use crate::names::unique_name;

/// Keep the patterns that paint `tiles`, tiles that a fill on the page of `d` was expanded to, drawn as
/// deep as they were in it: those that hold a pattern inside [`MAX_TILE_DEPTH`] tiles are replaced by
/// copies that hold the one paint drawn for it. The copies are added to `d` with their swatches, and a
/// pattern of `d` that is the same but for its name is used in place of a new one. Their art keeps its
/// ids, which random effects take their seed from. The patterns that symbols and brushes in the
/// tiles paint with stay as they are.
pub(crate) fn keep_depth(d: &mut Document, tiles: &mut [Node]) {
    let mut depths = Depths { d, stand_ins: StandIns::default(), copies: HashMap::new(), solids: HashMap::new() };
    for tile in tiles {
        depths.node(tile, 1);
    }
}

/// A snapshot of a document's pattern and swatch counts before expansion.
#[derive(Clone, Copy)]
pub struct Definitions {
    patterns: usize,
    swatches: usize,
}

impl Definitions {
    /// Record the current pattern and swatch counts in `d`.
    pub fn of(d: &Document) -> Self {
        Self { patterns: d.patterns.len(), swatches: d.swatches.len() }
    }

    /// Remove patterns and swatches appended to `d` since the snapshot.
    pub fn restore(self, d: &mut Document) {
        d.patterns.truncate(self.patterns);
        d.swatches.truncate(self.swatches);
    }
}

/// The one paint drawn for each pattern inside [`MAX_TILE_DEPTH`] tiles, looked up once.
#[derive(Default)]
pub(crate) struct StandIns {
    brushes: BrushLookup,
    found: RefCell<HashMap<String, StandIn>>,
}

impl StandIns {
    /// The paint drawn for `def`, a pattern of `d`: gray for art whose color is not looked up, and
    /// none on a separation's plate, where gray is the plate's own ink.
    pub(crate) fn of(&self, d: &Document, def: &PatternDef) -> StandIn {
        if let Some(known) = self.found.borrow().get(&def.name) {
            return known.clone();
        }
        let plate = d.brush_plate.is_some();
        let found = def.stand_in_paint(plate, &|st| self.brushes.stroke(d, st).is_some());
        let found = found.unwrap_or_else(|| StandIn::plain(if plate { Paint::None } else { Paint::solid(Color::gray(0.5)) }));
        self.found.borrow_mut().insert(def.name.clone(), found.clone());
        found
    }
}

/// The copies of the patterns of a document that hold the patterns in them at a given depth.
struct Depths<'a> {
    d: &'a mut Document,
    stand_ins: StandIns,
    /// The name of the copy of each pattern painted inside that many tiles, `None` for one that
    /// needs no copy.
    copies: HashMap<(String, u32), Option<String>>,
    /// The name of the pattern that is all in the see-through paint drawn for each pattern.
    solids: HashMap<String, String>,
}

impl Depths<'_> {
    /// Change the patterns that `n`, drawn inside `depth` tiles, paints with. Returns whether any did.
    fn node(&mut self, n: &mut Node, depth: u32) -> bool {
        let looks = depth >= MAX_TILE_DEPTH && self.holds_stand_ins(n);
        if looks {
            self.take_looks(n);
        }
        map_node_paints(n, &mut |p| self.paint(p, depth)) > 0 || looks
    }

    /// What draws `p`, a paint inside `depth` tiles, when that is not `p`.
    fn paint(&mut self, p: &Paint, depth: u32) -> Option<Paint> {
        let Paint::Pattern { pattern, xf } = p else { return None };
        if depth < MAX_TILE_DEPTH {
            if !xf.inverse().is_finite() {
                return None;
            }
            return self.copy(pattern, depth).map(|pattern| Paint::Pattern { pattern, xf: *xf });
        }
        let found = self.stand_in(p)?;
        if found.paint.is_none() || found.opacity >= 1.0 {
            return Some(found.paint);
        }
        // The paint of a character has no opacity of its own.
        Some(Paint::Pattern { pattern: self.solid(pattern, found), xf: *xf })
    }

    /// The one paint drawn for `p` inside [`MAX_TILE_DEPTH`] tiles when it is a pattern that draws. It
    /// does not overprint when the art it comes from isolates its blending: that overprint stays
    /// inside the art ([`StandIn::isolated`]).
    fn stand_in(&self, p: &Paint) -> Option<StandIn> {
        let Paint::Pattern { pattern, xf } = p else { return None };
        let def = self.d.pattern(pattern).filter(|def| def.nests_too_deep(*xf, MAX_TILE_DEPTH))?;
        let mut found = self.stand_ins.of(self.d, def);
        found.overprint &= !found.isolated;
        Some(found)
    }

    /// The name of a pattern whose tile is all in `found`, the paint drawn for pattern `name`.
    fn solid(&mut self, name: &str, found: StandIn) -> String {
        if let Some(known) = self.solids.get(name) {
            return known.clone();
        }
        let tile = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let art = Node { opacity: found.opacity, ..Node::path(NodeId(0), tile, Appearance::basic(found.paint, Paint::None, 0.0)) };
        let solid = self.name_of(PatternDef::new(name, vec![Arc::new(art)]));
        self.solids.insert(name.to_string(), solid.clone());
        solid
    }

    /// The name of the copy of pattern `name` for a paint inside `depth` tiles, or `None` when the
    /// pattern itself draws the same.
    fn copy(&mut self, name: &str, depth: u32) -> Option<String> {
        let key = (name.to_string(), depth);
        if let Some(known) = self.copies.get(&key) {
            return known.clone();
        }
        let copy = self.d.pattern(name).cloned().and_then(|mut def| {
            let mut changed = false;
            for a in &mut def.art {
                let mut art = (**a).clone();
                if self.node(&mut art, depth + 1) {
                    *a = Arc::new(art);
                    changed = true;
                }
            }
            changed.then(|| self.name_of(def))
        });
        self.copies.insert(key, copy.clone());
        copy
    }

    /// The name of the pattern of the document that is `def` under any name. `def` is added under a
    /// free name when there is none.
    fn name_of(&mut self, mut def: PatternDef) -> String {
        let base = def.name.clone();
        for p in &self.d.patterns {
            def.name.clone_from(&p.name);
            if *p == def {
                return def.name;
            }
        }
        def.name = unique_name(&base, |n| self.d.swatch_name_taken(n) || self.d.pattern(n).is_some());
        let name = def.name.clone();
        add_pattern(self.d, def);
        name
    }

    /// Whether `n`, inside [`MAX_TILE_DEPTH`] tiles, has a fill or stroke whose one paint is
    /// see-through or overprints ([`Self::take_looks`]).
    fn holds_stand_ins(&self, n: &Node) -> bool {
        let mut found = false;
        let overprints = |p: &Paint| self.stand_in(p).is_some_and(|s| s.overprint);
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            let type_path = match &n.kind {
                NodeKind::Text(t) => {
                    found = found || t.runs.iter().any(|r| overprints(&r.style.fill) || overprints(&r.style.stroke));
                    t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())
                }
                _ => &[],
            };
            let looks = |i: &AppearanceItem| self.stand_in(i.paint()).is_some_and(|s| s.opacity < 1.0 || s.overprint);
            found = found || n.appearance.items.iter().chain(type_path).any(looks);
        });
        found
    }

    /// Give the fills and strokes of `n` and its subtree, inside [`MAX_TILE_DEPTH`] tiles, the one
    /// paint each is drawn in, with its opacity and overprint. As on the canvas, its blending mode is
    /// left out.
    fn take_looks(&self, n: &mut Node) {
        for i in &mut n.appearance.items {
            self.take_look(i);
        }
        if let NodeKind::Text(t) = &mut n.kind {
            if let Some(ap) = t.type_path_paint.as_deref_mut() {
                ap.items.iter_mut().for_each(|i| self.take_look(i));
            }
            for r in &mut t.runs {
                r.style.overprint_fill |= self.stand_in(&r.style.fill).is_some_and(|s| s.overprint);
                r.style.overprint_stroke |= self.stand_in(&r.style.stroke).is_some_and(|s| s.overprint);
            }
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
            self.take_looks(Arc::make_mut(&mut mask.art));
        }
        for c in n.children_mut().into_iter().flatten() {
            self.take_looks(Arc::make_mut(c));
        }
    }

    /// [`Self::take_looks`] for one fill or stroke.
    fn take_look(&self, i: &mut AppearanceItem) {
        let Some(found) = self.stand_in(i.paint()) else { return };
        *i.overprint_mut() |= found.overprint;
        *i.paint_mut() = found.paint;
        match i {
            AppearanceItem::Fill(f) => f.opacity *= found.opacity,
            AppearanceItem::Stroke(s) => s.opacity *= found.opacity,
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::Affine;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::{CharStyle, TextObject};

    use super::*;

    /// A document with a pattern whose tile is half green, with a fill that overprints at 50% opacity.
    fn half_green() -> (Document, Paint) {
        let mut d = Document::new(100.0, 100.0);
        let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 10.0)), Appearance::basic(green.clone(), Paint::None, 0.0));
        for i in &mut art.appearance.items {
            *i.overprint_mut() = true;
            if let AppearanceItem::Fill(f) = i {
                f.opacity = 0.5;
            }
        }
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Half", vec![Arc::new(art)]) });
        (d, green)
    }

    /// `n` as it is drawn inside the most tiles.
    fn deepest(d: &mut Document, n: &mut Node) {
        Depths { d, stand_ins: StandIns::default(), copies: HashMap::new(), solids: HashMap::new() }.node(n, MAX_TILE_DEPTH);
    }

    #[test]
    fn a_singular_pattern_fill_needs_no_copy() {
        let (mut d, _) = half_green();
        let area = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut pattern = String::from("Half");
        for depth in 1..MAX_TILE_DEPTH {
            let art = Node::path(d.alloc_id(), area.clone(), Appearance::basic(pattern_paint(&pattern), Paint::None, 0.0));
            pattern = format!("Nested {depth}");
            d.patterns.push(PatternDef::new(&pattern, vec![Arc::new(art)]));
        }
        let paint = Paint::Pattern { pattern, xf: Affine::scale(0.0) };
        let mut tiles = [Node::path(d.alloc_id(), area, Appearance::basic(paint.clone(), Paint::None, 0.0))];
        let patterns = d.patterns.len();

        keep_depth(&mut d, &mut tiles);

        assert_eq!(tiles[0].appearance.items[0].paint(), &paint);
        assert_eq!(d.patterns.len(), patterns);
    }

    #[test]
    fn a_fill_takes_the_opacity_and_overprint_of_its_one_paint() {
        let (mut d, green) = half_green();
        let area = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let mut path = Node::path(d.alloc_id(), area, Appearance::basic(pattern_paint("Half"), Paint::None, 0.0));

        deepest(&mut d, &mut path);

        let fill = &path.appearance.items[0];
        assert_eq!((fill.paint(), fill.opacity(), fill.overprint()), (&green, 0.5, true));
        assert_eq!(d.patterns.len(), 1, "a fill needs no pattern for it");
    }

    /// Tile art that isolates its blending keeps its overprint inside, so a fill, a stroke and
    /// characters drawn in its one paint do not overprint the art below them.
    #[test]
    fn the_overprint_of_isolated_tile_art_stays_in_the_tile() {
        for isolate in [false, true] {
            let (mut d, green) = half_green();
            Arc::make_mut(&mut d.patterns[0].art[0]).isolate = isolate;
            let area = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
            let mut path = Node::path(d.alloc_id(), area, Appearance::basic(pattern_paint("Half"), pattern_paint("Half"), 2.0));
            let style = CharStyle { fill: pattern_paint("Half"), stroke: pattern_paint("Half"), ..Default::default() };
            let text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", style);
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));

            deepest(&mut d, &mut path);
            deepest(&mut d, &mut text);

            let looks: Vec<_> = path.appearance.items.iter().map(|i| (i.paint().clone(), i.opacity(), i.overprint())).collect();
            assert_eq!(looks, [(green.clone(), 0.5, !isolate), (green.clone(), 0.5, !isolate)], "isolated {isolate}");
            let NodeKind::Text(t) = &text.kind else { panic!("type") };
            let style = &t.runs[0].style;
            assert_eq!((style.overprint_fill, style.overprint_stroke), (!isolate, !isolate), "characters, isolated {isolate}");
        }
    }

    /// An opaque paint of isolated tile art changes nothing of the fill it is drawn in, so the fill needs
    /// no look of its own.
    #[test]
    fn an_opaque_isolated_overprint_is_no_look_to_take() {
        for (isolate, takes) in [(false, true), (true, false)] {
            let (mut d, _) = half_green();
            let art = Arc::make_mut(&mut d.patterns[0].art[0]);
            art.isolate = isolate;
            let AppearanceItem::Fill(fill) = &mut art.appearance.items[0] else { panic!("a fill") };
            fill.opacity = 1.0;
            let area = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
            let path = Node::path(d.alloc_id(), area, Appearance::basic(pattern_paint("Half"), Paint::None, 0.0));
            let depths = Depths { d: &mut d, stand_ins: StandIns::default(), copies: HashMap::new(), solids: HashMap::new() };
            assert_eq!(depths.holds_stand_ins(&path), takes, "isolated {isolate}");
        }
    }

    #[test]
    fn a_pattern_without_a_color_to_take_is_gray_and_nothing_on_a_plate() {
        let (mut d, _) = half_green();
        let area = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let art = Node::path(d.alloc_id(), area.clone(), Appearance::basic(pattern_paint("Half"), Paint::None, 0.0));
        d.patterns.push(PatternDef::new("Nested", vec![Arc::new(art)]));
        for (plate, paint) in [(false, Paint::solid(Color::gray(0.5))), (true, Paint::None)] {
            d.brush_plate = plate.then(|| vectorcraft_doc::BrushPlate::new(|_| {}, None));
            let mut path = Node::path(d.alloc_id(), area.clone(), Appearance::basic(pattern_paint("Nested"), Paint::None, 0.0));

            deepest(&mut d, &mut path);

            assert_eq!(path.appearance.items[0].paint(), &paint, "plate {plate}");
        }
    }

    #[test]
    fn characters_take_a_pattern_all_in_their_see_through_paint() {
        let (mut d, green) = half_green();
        let style = CharStyle { fill: pattern_paint("Half"), ..Default::default() };
        let text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", style);
        let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));

        deepest(&mut d, &mut text);

        let NodeKind::Text(t) = &text.kind else { panic!("type") };
        assert_eq!(t.runs[0].style.fill, pattern_paint("Half 2"));
        assert!(t.runs[0].style.overprint_fill);
        assert!(!t.runs[0].style.overprint_stroke);
        let solid = d.pattern("Half 2").unwrap();
        assert_eq!(solid.art[0].opacity, 0.5);
        assert_eq!(solid.art[0].appearance.items[0].paint(), &green);
        assert_eq!(solid.art[0].geometric_bounds(), Some(solid.tile), "it covers the tile");
    }
}
