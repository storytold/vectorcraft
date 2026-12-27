//! The letters of a Create Font project one by one: which of them the drawing has, and their outlines for a small picture.

use std::collections::HashMap;
use std::hash::Hasher as _;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, PathEl, Point, Rect, Shape as _, Vec2};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeKind};

use crate::font_components::built;
use crate::font_export::{OutlineSource, glyph_artboards, outline_path, outline_sources};

/// A character with an artboard of its own.
#[derive(Clone, Debug)]
pub struct Letter {
    /// The character.
    pub character: char,
    /// The id of its artboard.
    pub artboard: u32,
    /// Whether the letter is there: its artboard has artwork, or the letters are that its component recipe builds it from.
    pub drawn: bool,
    /// The outlines on the artboard; `None` where the artwork has none, as live type and strokes.
    pub art: Option<Arc<LetterArt>>,
}

/// The filled outlines of a letter, measured in heights of its artboard from the artboard's top left.
#[derive(Clone, Debug)]
pub struct LetterArt {
    outlines: Vec<(BezPath, FillRule)>,
    ink: Rect,
    key: u64,
}

/// The letters of `doc`, in the order of their code points. `sequence` maps characters to artboards as for an export, and
/// the recipes in `components` build letters from others. An export reports artwork it cannot use; here it only leaves the
/// letter without outlines, so one unfinished letter does not hide the rest.
pub fn letters(doc: &Document, sequence: &str, components: &str) -> Result<Vec<Letter>, String> {
    let doc = &*doc.without_edit_modes();
    let mapped = glyph_artboards(doc, sequence)?;
    let mut boards: Vec<_> = mapped
        .iter()
        .filter_map(|&(character, index)| {
            let board = doc.artboards.get(index)?;
            Some((Letter { character, artboard: board.id, drawn: false, art: None }, board.rect))
        })
        .collect();
    let mut found: HashMap<char, Vec<(BezPath, FillRule)>> = HashMap::new();
    for OutlineSource { bounds, rule, node, clipped, filled } in outline_sources(doc, &doc.symbol_boxes(), |_| {}, |source, _| source) {
        for (letter, board) in boards.iter_mut().filter(|(_, board)| board.contains(bounds.center())) {
            letter.drawn = true;
            let Some(rule) = rule.filter(|_| filled && !clipped && board.height() > 0.) else { continue };
            let Some(outline) = outline_path(node) else { continue };
            let outline = Affine::scale(board.height().recip()) * Affine::translate(-board.origin().to_vec2()) * outline;
            if outline.is_finite() && !outline.is_empty() {
                found.entry(letter.character).or_default().push((outline, rule));
            }
        }
    }
    let drawn = boards.iter().filter(|(letter, _)| letter.drawn).map(|(letter, _)| letter.character).collect();
    // The preview reports recipes that cannot be read.
    if let Ok(built) = built(components, &mapped, drawn) {
        for (letter, _) in &mut boards {
            letter.drawn = built.contains(&letter.character);
        }
    }
    Ok(boards
        .into_iter()
        .map(|(mut letter, _)| {
            letter.art = found.remove(&letter.character).and_then(LetterArt::new).map(Arc::new);
            letter
        })
        .collect())
}

impl LetterArt {
    /// The letter with `outlines`; `None` without any.
    pub(crate) fn new(outlines: Vec<(BezPath, FillRule)>) -> Option<Self> {
        let ink = outlines.iter().map(|(outline, _)| outline.bounding_box()).reduce(|all, bounds| all.union(bounds))?;
        let key = key(&outlines);
        Some(Self { outlines, ink, key })
    }

    /// A number that stays the same while the outlines do, for a picture kept from an earlier read of the drawing.
    pub fn key(&self) -> u64 {
        self.key
    }

    /// The letter as a drawing `side` points wide and high, filled with `ink`. The artboard is `size` points high in it, in
    /// the middle, so letters on artboards of one height share a baseline. The letter is centered from left to right. One
    /// that does not fit at this size is made smaller and centered both ways. A drawing without room is empty.
    pub fn fit(&self, side: f64, size: f64, ink: Color) -> Result<Document, String> {
        let mut doc = Document::new(side.max(1.), side.max(1.));
        if !(side > 0. && size > 0.) {
            return Ok(doc);
        }
        let top = (side - size) / 2.;
        let middle = self.ink.center();
        let fits = self.ink.width() * size <= side && top + self.ink.y0 * size >= 0. && top + self.ink.y1 * size <= side;
        let (scale, at) = if fits {
            (size, Vec2::new(side / 2. - middle.x * size, top))
        } else {
            let scale = size.min(side / self.ink.width().max(self.ink.height()));
            (scale, Vec2::new(side / 2. - middle.x * scale, side / 2. - middle.y * scale))
        };
        let place = Affine::translate(at) * Affine::scale(scale);
        let nodes: Vec<_> = self
            .outlines
            .iter()
            .map(|(outline, filled)| {
                let fill = Appearance::basic(Paint::solid(ink), Paint::None, 0.);
                let mut node = Node::path(doc.alloc_id(), PathData::from_bezpath(&(place * outline.clone())), fill);
                if let NodeKind::Path { rule, .. } = &mut node.kind {
                    *rule = *filled;
                }
                Arc::new(node)
            })
            .collect();
        let group = Node::group(doc.alloc_id(), nodes);
        let layer = doc.layers.first().map(|layer| layer.id);
        doc.insert(layer, 0, group).map_err(|error| error.to_string())?;
        Ok(doc)
    }
}

/// The hash of `outlines` with their fill rules.
fn key(outlines: &[(BezPath, FillRule)]) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    for (outline, rule) in outlines {
        hasher.write_u8(u8::from(*rule == FillRule::EvenOdd));
        let mut put = |kind: u8, points: &[Point]| {
            hasher.write_u8(kind);
            for point in points {
                hasher.write_u64(point.x.to_bits());
                hasher.write_u64(point.y.to_bits());
            }
        };
        for element in outline.elements() {
            match *element {
                PathEl::MoveTo(to) => put(0, &[to]),
                PathEl::LineTo(to) => put(1, &[to]),
                PathEl::QuadTo(by, to) => put(2, &[by, to]),
                PathEl::CurveTo(first, second, to) => put(3, &[first, second, to]),
                PathEl::ClosePath => put(4, &[]),
            }
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Color = Color::WHITE;

    /// A drawing with an artboard 600 by 1000 points for each of `names`, side by side with a gap between them.
    fn drawing(names: &[&str]) -> Document {
        let mut doc = Document::new(600., 1000.);
        let first = doc.artboards[0].clone();
        doc.artboards.clear();
        for (index, name) in names.iter().enumerate() {
            let x = 700. * index as f64;
            let id = if index == 0 { first.id } else { doc.next_artboard_id() };
            doc.artboards.push(vectorcraft_doc::Artboard { id, name: (*name).into(), rect: Rect::new(x, 0., x + 600., 1000.), ..first.clone() });
        }
        doc
    }

    fn add(doc: &mut Document, rect: Rect, appearance: Appearance) -> Result<(), String> {
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&rect.to_path(0.1)), appearance);
        doc.insert(Some(layer), 0, node).map(|_| ()).map_err(|error| error.to_string())
    }

    fn filled() -> Appearance {
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.)
    }

    fn found(doc: &Document, sequence: &str, components: &str) -> Result<Vec<(char, bool, bool)>, String> {
        Ok(letters(doc, sequence, components)?.into_iter().map(|letter| (letter.character, letter.drawn, letter.art.is_some())).collect())
    }

    /// The bounds of the paths of a drawing.
    fn bounds(doc: &Document) -> Option<Rect> {
        let mut all = None;
        doc.walk(|node| {
            if node.path_data().is_some() {
                all = craft_geom::union_opt(all, node.geometric_bounds());
            }
        });
        all
    }

    /// A letter is drawn once its artboard has artwork, and only filled paths give it an outline. Artwork beside the
    /// artboards belongs to no letter.
    #[test]
    fn a_letter_is_drawn_once_its_artboard_has_artwork() -> Result<(), String> {
        let mut doc = drawing(&["A", "B", "C", "Notes"]);
        add(&mut doc, Rect::new(100., 100., 500., 800.), filled())?;
        add(&mut doc, Rect::new(1500., 100., 1900., 800.), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.))?;
        add(&mut doc, Rect::new(2200., 100., 2600., 800.), filled())?;
        add(&mut doc, Rect::new(700., 1200., 1300., 1900.), filled())?;
        assert_eq!(found(&doc, "", "")?, [('A', true, true), ('B', false, false), ('C', true, false)]);
        Ok(())
    }

    /// A recipe builds its letter from letters that are drawn or built, so the letter is not missing. A part without artwork
    /// or without an artboard leaves it missing, as does a recipe that cannot be read.
    #[test]
    fn a_composed_letter_needs_its_parts_drawn() -> Result<(), String> {
        let mut doc = drawing(&["A", "\u{C1}", "\u{1EA4}"]);
        let composed =
            |doc: &Document, components| Ok::<_, String>(letters(doc, "", components)?.iter().map(|letter| letter.drawn).collect::<Vec<_>>());
        assert_eq!(composed(&doc, "\u{C1}=A")?, [false, false, false], "A has no artwork");
        add(&mut doc, Rect::new(100., 100., 500., 800.), filled())?;
        assert_eq!(composed(&doc, "\u{C1}=A")?, [true, true, false]);
        assert_eq!(composed(&doc, "\u{1EA4}=\u{C1}@0:20, \u{C1}=A")?, [true, true, true], "a recipe on a recipe");
        assert_eq!(composed(&doc, "\u{C1}=A+z")?, [true, false, false], "z has no artboard");
        assert_eq!(composed(&doc, "z=A, \u{C1}=z")?, [true, false, false], "neither does a recipe for z give it one");
        assert_eq!(composed(&doc, "no recipe")?, [true, false, false]);
        Ok(())
    }

    /// Artwork on the artboard of a composed letter does not stand in for a part that is missing.
    #[test]
    fn artwork_on_a_composed_letter_does_not_replace_its_parts() -> Result<(), String> {
        let mut doc = drawing(&["A", "B", "C"]);
        add(&mut doc, Rect::new(100., 100., 500., 800.), filled())?;
        let drawn = |doc: &Document| Ok::<_, String>(found(doc, "", "A=B, C=A")?.into_iter().map(|(_, drawn, _)| drawn).collect::<Vec<_>>());
        assert_eq!(drawn(&doc)?, [false, false, false], "B has no artwork");
        add(&mut doc, Rect::new(800., 100., 1200., 800.), filled())?;
        assert_eq!(drawn(&doc)?, [true, true, true]);
        Ok(())
    }

    /// The character sequence maps the artboards in place of their names, and one of another length is reported.
    #[test]
    fn the_character_sequence_maps_the_artboards() -> Result<(), String> {
        let mut doc = drawing(&["A", "B"]);
        add(&mut doc, Rect::new(100., 100., 500., 800.), filled())?;
        let ids: Vec<_> = letters(&doc, "zy", "")?.into_iter().map(|letter| (letter.character, letter.artboard, letter.drawn)).collect();
        assert_eq!(ids, [('y', doc.artboards[1].id, false), ('z', doc.artboards[0].id, true)]);
        assert!(letters(&doc, "xyz", "").is_err());
        Ok(())
    }

    /// Letters keep their place on the artboard from top to bottom at one scale, and are centered from left to right.
    #[test]
    fn letters_share_a_baseline() -> Result<(), String> {
        let mut doc = drawing(&["b", "o"]);
        add(&mut doc, Rect::new(100., 100., 500., 800.), filled())?;
        add(&mut doc, Rect::new(750., 400., 1050., 800.), filled())?;
        let mut shown = Vec::new();
        for letter in letters(&doc, "", "")? {
            let art = letter.art.ok_or("no outline")?;
            shown.push(bounds(&art.fit(44., 28., INK)?).ok_or("no ink")?);
        }
        let (tall, low) = (shown[0], shown[1]);
        assert!((tall.y1 - low.y1).abs() < 0.01, "one baseline: {tall:?}, {low:?}");
        assert!((tall.height() - 28. * 0.7).abs() < 0.01 && (low.height() - 28. * 0.4).abs() < 0.01, "one scale: {tall:?}, {low:?}");
        for letter in shown {
            assert!((letter.center().x - 22.).abs() < 0.01, "{letter:?} is centered");
        }
        Ok(())
    }

    /// A letter wider than the picture, or one that reaches past its artboard, is made smaller until it is whole.
    #[test]
    fn a_letter_that_does_not_fit_is_smaller() -> Result<(), String> {
        for rect in [Rect::new(-1500., 100., 2100., 800.), Rect::new(100., -900., 500., 1800.)] {
            let mut doc = drawing(&["W"]);
            add(&mut doc, rect, filled())?;
            let art = letters(&doc, "", "")?.remove(0).art.ok_or("no outline")?;
            let shown = bounds(&art.fit(44., 28., INK)?).ok_or("no ink")?;
            assert!(shown.x0 > -0.01 && shown.y0 > -0.01 && shown.x1 < 44.01 && shown.y1 < 44.01, "{shown:?}");
            assert!((shown.width() / shown.height() - rect.width() / rect.height()).abs() < 0.01, "{shown:?} keeps its proportions");
            assert!((shown.center().x - 22.).abs() < 0.01 && (shown.center().y - 22.).abs() < 0.01, "{shown:?} is centered");
        }
        Ok(())
    }

    /// Each outline keeps its fill rule, which decides whether the inside of a letter is open, and takes the ink.
    #[test]
    fn the_outlines_keep_their_fill_rule() -> Result<(), String> {
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let art = LetterArt::new(vec![(Rect::new(0.1, 0.1, 0.5, 0.8).to_path(0.1), rule)]).ok_or("no outline")?;
            let mut shown = Vec::new();
            art.fit(44., 28., INK)?.walk(|node| {
                if let NodeKind::Path { rule, .. } = &node.kind {
                    shown.push((*rule, node.appearance.fill().and_then(|fill| fill.paint.color())));
                }
            });
            assert_eq!(shown, [(rule, Some(INK))]);
        }
        Ok(())
    }

    /// The key of a letter changes with its outlines or a fill rule, and stays when another letter is drawn.
    #[test]
    fn the_key_follows_the_outlines() -> Result<(), String> {
        let mut doc = drawing(&["A", "B"]);
        let keys = |doc: &Document| -> Result<Vec<_>, String> {
            Ok(letters(doc, "", "")?.into_iter().map(|letter| letter.art.map(|art| art.key())).collect())
        };
        add(&mut doc, Rect::new(100., 100., 500., 800.), filled())?;
        let first = keys(&doc)?;
        assert_eq!(first[1], None);
        add(&mut doc, Rect::new(800., 100., 1200., 800.), filled())?;
        let second = keys(&doc)?;
        assert_eq!(second[0], first[0], "a new B leaves the key of A");
        add(&mut doc, Rect::new(200., 200., 300., 300.), filled())?;
        let third = keys(&doc)?;
        assert_ne!(third[0], second[0], "a changed A has another key");
        assert_eq!(third[1], second[1]);
        let outline = Rect::new(0.1, 0.1, 0.5, 0.8).to_path(0.1);
        assert_ne!(key(&[(outline.clone(), FillRule::NonZero)]), key(&[(outline, FillRule::EvenOdd)]));
        Ok(())
    }

    /// A picture without room is empty.
    #[test]
    fn a_picture_without_room_is_empty() -> Result<(), String> {
        let art = LetterArt::new(vec![(Rect::new(0.1, 0.1, 0.5, 0.8).to_path(0.1), FillRule::NonZero)]).ok_or("no outline")?;
        for (side, size) in [(0., 28.), (44., 0.), (f64::NAN, 28.)] {
            assert_eq!(bounds(&art.fit(side, size, INK)?), None, "{side} by {size}");
        }
        Ok(())
    }
}
