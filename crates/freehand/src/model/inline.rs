//! Shapes inside a line of text. The text holds [`MARK`] for each one, and the character style of
//! that mark names the shape.

use std::sync::Arc;

use super::{Builder, Item, Matrix, Rec, TextRun, has_drawable, path_step_size, prop_num, prop_ref, step_size};
use crate::Error;

/// The character FreeHand stores where a shape stands. No font has a letter here: the letters of
/// symbol fonts start at U+F020.
pub(super) const MARK: char = '\u{F005}';

/// The text of a run that is a shape, the object replacement character.
const SHAPE_TEXT: char = '\u{FFFC}';

/// Names the holder of the shape in a character style, and the group of the shape in the holder.
const SHAPE: u16 = 0x16C9;
const WIDTH: u16 = 0x1774;
const HEIGHT: u16 = 0x177C;

/// From FreeHand's y-up space of a shape to y-down points. The shape's own transform puts the lower
/// left corner of its art at 0, 0.
const UPRIGHT: Matrix = [1.0, 0.0, 0.0, 0.0, -1.0, 0.0];

const UNREADABLE: &str = "shapes in a line of text that are missing, empty or damaged were left out";
const HOLDS_TEXT: &str = "shapes in a line of text that hold text of their own were left out";
const TOO_MUCH_ART: &str = "shapes in a line of text past the safety limit were left out";

/// Shapes that stand in a line of text like a letter, at the size they were drawn. Points are
/// y-down. The baseline runs along y = 0, and the shapes start at x = 0. In a run of size `s` they
/// are drawn `s / height` times as large.
#[derive(Debug, Clone, PartialEq)]
pub struct TextShape {
    pub items: Vec<Item>,
    /// How far the text moves on after the shapes. It is a little more than they are wide.
    pub width: f64,
    /// The type size at which the shapes have the size they were drawn. It is a third more than they
    /// are tall in the drawings that were checked. Above 0.
    pub height: f64,
}

/// Why a shape was left out, or the shape and its art size. Runs that name the same holder share it.
pub(super) type Made = Result<(Arc<TextShape>, usize), &'static str>;

impl Builder<'_> {
    /// Add `text` in one font, size and color to `out`, each [`MARK`] in it as a run of its own with
    /// the shape that `style` names. A mark without a usable shape is left out with a warning.
    /// `false` when the text budget is spent.
    pub(super) fn push_marked(&mut self, out: &mut Vec<TextRun>, style: u32, plain: &TextRun, text: &str) -> Result<bool, Error> {
        for (i, piece) in text.split(MARK).enumerate() {
            if i > 0 {
                // The run of the shape and one after it, for the text or the line break that follows.
                if !self.spend_text(2 * (size_of::<TextRun>() + plain.font.len() + SHAPE_TEXT.len_utf8())) {
                    return Ok(false);
                }
                match self.text_shape(style)? {
                    Ok((shape, size)) if size <= self.shape_art => {
                        self.shape_art -= size;
                        out.push(TextRun { text: SHAPE_TEXT.into(), shape: Some(shape), ..plain.clone() });
                    }
                    Ok(_) => self.note(TOO_MUCH_ART),
                    Err(why) => self.note(why),
                }
            }
            if !piece.is_empty() {
                out.push(TextRun { text: piece.to_owned(), ..plain.clone() });
            }
        }
        Ok(true)
    }

    fn text_shape(&mut self, style: u32) -> Result<Made, Error> {
        if let Some(made) = self.shapes.get(&style) {
            return Ok(made.clone());
        }
        let holder = match self.raw.get(style) {
            Some(Rec::Props(props)) => prop_ref(props, SHAPE),
            _ => None,
        };
        let made = match holder {
            Some(holder) => self.holder_shape(holder)?,
            None => Err(UNREADABLE),
        };
        self.shapes.insert(style, made.clone());
        Ok(made)
    }

    fn holder_shape(&mut self, holder: u32) -> Result<Made, Error> {
        if let Some(made) = self.shape_holders.get(&holder) {
            return Ok(made.clone());
        }
        let made = self.build_shape(holder)?;
        self.shape_holders.insert(holder, made.clone());
        Ok(made)
    }

    fn build_shape(&mut self, holder: u32) -> Result<Made, Error> {
        let raw = self.raw;
        let Some(Rec::Props(holder)) = raw.get(holder) else { return Ok(Err(UNREADABLE)) };
        let Some(group) = prop_ref(holder, SHAPE) else { return Ok(Err(UNREADABLE)) };
        let side = |id| prop_num(holder, id).filter(|v| v.is_finite() && *v > 0.0);
        let (Some(width), Some(height), Some(Rec::Group { .. })) = (side(WIDTH), side(HEIGHT), raw.get(group)) else {
            return Ok(Err(UNREADABLE));
        };
        // Build the shared shape independently of what is around the text: its depth, a mask, a tile, an
        // envelope or a content fill. What the shape lacks does not count for them either.
        let stack = std::mem::take(&mut self.stack);
        let mask_only = std::mem::replace(&mut self.mask_only, false);
        let held = self.held.take();
        let corner = self.corner.take();
        let base = self.base.replace(UPRIGHT);
        let cuts = (self.deepest, self.cut_at);
        (self.deepest, self.cut_at) = (0, usize::MAX);
        let counted = (self.lost, self.blends, self.added);
        let texts = self.texts;
        self.in_shape = true;
        let items = self.one(group, UPRIGHT);
        self.in_shape = false;
        (self.lost, self.blends, self.added) = counted;
        (self.deepest, self.cut_at) = cuts;
        self.base = base;
        self.corner = corner;
        self.held = held;
        self.mask_only = mask_only;
        self.stack = stack;
        let items = items?;
        Ok(if self.texts != texts {
            Err(HOLDS_TEXT)
        } else if has_drawable(&items) {
            let size = step_size(&items, &items).unwrap_or_else(|| shape_size(&items)).max(1);
            Ok((Arc::new(TextShape { items, width, height }), size))
        } else {
            Err(UNREADABLE)
        })
    }
}

/// Count art that includes items outside the blend step measure.
fn shape_size(items: &[Item]) -> usize {
    items.iter().fold(items.len(), |sum, item| {
        let size = match item {
            Item::Group(children) => shape_size(children),
            Item::ClipGroup { clip, children } => path_step_size(clip, clip).saturating_add(shape_size(children)),
            Item::Blend { ends, steps } => {
                let [first, last] = ends.as_ref();
                let ends_size = shape_size(&ends[..]);
                let step = step_size(std::slice::from_ref(first), std::slice::from_ref(last)).unwrap_or(ends_size);
                ends_size.saturating_add(step.saturating_mul(*steps as usize))
            }
            Item::Path(path) | Item::Compound(path) => path_step_size(path, path),
            Item::Image(_) | Item::Text(_) => 0,
        };
        sum.saturating_add(size)
    })
}

/// Add the line breaks `breaks` at the end of `runs`.
pub(super) fn end_with(runs: &mut Vec<TextRun>, breaks: &str) {
    match runs.last_mut() {
        Some(last) if last.shape.is_none() => last.text.push_str(breaks),
        Some(last) => {
            let next = TextRun { text: breaks.to_owned(), shape: None, ..last.clone() };
            runs.push(next);
        }
        None => {}
    }
}

/// Put the line breaks `breaks` before the first of `runs`.
pub(super) fn start_with(runs: &mut Vec<TextRun>, breaks: &str) {
    match runs.first_mut() {
        Some(first) if first.shape.is_none() => first.text.insert_str(0, breaks),
        Some(first) => {
            let before = TextRun { text: breaks.to_owned(), shape: None, ..first.clone() };
            runs.insert(0, before);
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Fill, join_lines};
    use super::*;
    use crate::container::Limits;
    use crate::records::{ColorRec, FillRec, Node3, ParaRec, Prop, RawFile, TextRec, TileRec};

    /// Record 9 is a story of an empty paragraph and two paragraphs with one shape each, both in the
    /// character style 5. The shape is a closed path of three segments.
    fn story() -> RawFile {
        let id = |id, num| Prop { kind: 2, id, num };
        let number = |id, value: u32| Prop { kind: 0, id, num: value << 16 };
        let nodes = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]].map(|a| Node3 { a, cin: a, cout: a }).to_vec();
        let recs = vec![
            Rec::Path { style: 10, closed: true, even_odd: false, nodes },
            Rec::List { ids: vec![1] },
            Rec::Group { style: 0, elements: 2, xform: 0, clip: false },
            Rec::Props(vec![id(SHAPE, 3), number(WIDTH, 11), number(HEIGHT, 13)]),
            Rec::Props(vec![id(SHAPE, 4), number(0x1734, 26)]),
            Rec::Str(MARK.into()),
            Rec::Paragraph(ParaRec { block: 6, runs: vec![(0, 5)] }),
            Rec::Paragraph(ParaRec { block: 0, runs: vec![] }),
            Rec::Story { paras: vec![8, 7, 7] },
            Rec::Pairs { parent: 0, pairs: vec![(11, 12)] },
            Rec::Str("fill".into()),
            Rec::Fill(FillRec::Solid(13)),
            Rec::Color(ColorRec::Rgb(1.0, 0.0, 0.0)),
        ];
        let names = (1..=11).map(|id| if id == 11 { "MName" } else { "" }.into()).collect();
        RawFile { version: 11, names, block_id: 0, props_id: 0, fallback: None, recs }
    }

    fn texts(runs: &[TextRun]) -> Vec<&str> {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn line_breaks_stand_next_to_shapes_and_one_style_builds_its_shape_once() {
        let file = story();
        let limits = Limits { max_geometry: 20, ..Limits::default() };
        let mut builder = Builder::new(&file, &limits);
        let runs = builder.runs(9, 0).unwrap();
        assert_eq!(texts(&runs), ["\n", "\u{FFFC}", "\n", "\u{FFFC}"]);
        let shapes: Vec<_> = runs.iter().filter_map(|run| run.shape.as_ref()).collect();
        let [first, second] = shapes.as_slice() else { panic!("{shapes:?}") };
        assert!(Arc::ptr_eq(first, second));
        assert_eq!((first.width, first.height), (11.0, 13.0));
        let sizes: Vec<_> = runs.iter().map(|run| run.size).collect();
        assert_eq!(sizes, [26.0; 4]);
    }

    #[test]
    fn runs_of_two_styles_that_name_one_holder_share_the_shape() {
        let mut file = story();
        file.recs.push(Rec::Props(vec![Prop { kind: 2, id: SHAPE, num: 4 }]));
        file.recs.push(Rec::Paragraph(ParaRec { block: 6, runs: vec![(0, 14)] }));
        file.recs[8] = Rec::Story { paras: vec![7, 15] };
        let mut builder = Builder::new(&file, &Limits::default());
        let runs = builder.runs(9, 0).unwrap();
        let shapes: Vec<_> = runs.iter().filter_map(|run| run.shape.as_ref()).collect();
        let [first, second] = shapes.as_slice() else { panic!("{shapes:?}") };
        assert!(Arc::ptr_eq(first, second));
    }

    #[test]
    fn each_mark_spends_the_shape_art_budget() {
        let file = story();
        let limits = Limits { max_geometry: 10, ..Limits::default() };
        let mut builder = Builder::new(&file, &limits);
        let runs = builder.runs(9, 0).unwrap();
        assert_eq!(texts(&runs), ["\n", "\u{FFFC}", "\n"]);
        assert!(runs[1].shape.is_some());
        assert_eq!(builder.notes.get(TOO_MUCH_ART), Some(&1));
    }

    #[test]
    fn shapes_on_two_lines_are_joined_with_a_space() {
        let file = story();
        let mut builder = Builder::new(&file, &Limits::default());
        let mut runs = builder.runs(9, 0).unwrap();
        assert!(join_lines(&mut runs));
        assert_eq!(texts(&runs), ["\u{FFFC}", " ", "\u{FFFC}"]);
        assert_eq!(runs.iter().map(|run| run.shape.is_some()).collect::<Vec<_>>(), [true, false, true]);
    }

    /// A mask is built without its content fills, and a text can stand as deep as the depth limit.
    #[test]
    fn a_shape_does_not_depend_on_where_its_text_stands() {
        let file = story();
        let mut builder = Builder::new(&file, &Limits::default());
        builder.mask_only = true;
        // Record 14 and up do not exist, so none of these is part of the shape.
        builder.stack = (14..14 + u32::from(builder.depth_cap)).collect();
        (builder.deepest, builder.cut_at) = (5, 4);
        builder.corner = Some([300.0, 50.0]);
        let shapes = builder.runs(9, 0).unwrap().iter().filter(|run| run.shape.is_some()).count();
        assert_eq!(shapes, 2);
        assert!(builder.mask_only && builder.stack.len() == usize::from(builder.depth_cap) && !builder.in_shape);
        assert_eq!((builder.deepest, builder.cut_at, builder.corner), (5, 4, Some([300.0, 50.0])));
    }

    fn story_with_text_tile() -> (RawFile, TileRec) {
        let size = |id, value: u32| Prop { kind: 0, id, num: value << 16 };
        let tile = TileRec { xform: 0, art: 19, unknown: false, scale: [1.0; 2], offset: [0.0; 2], turn: 0.0 };
        let mut file = story();
        file.recs[11] = Rec::Fill(FillRec::Tile(tile));
        file.recs.extend([
            Rec::Str("Ink".into()),
            Rec::Paragraph(ParaRec { block: 14, runs: vec![] }),
            Rec::Story { paras: vec![15] },
            Rec::Text(TextRec { xform: 0, text: 16, attrs: 0, props: vec![size(0x140C, 60), size(0x131C, 20)] }),
            Rec::List { ids: vec![17, 20] },
            Rec::Group { style: 0, elements: 18, xform: 0, clip: false },
            Rec::Path {
                style: 22,
                closed: true,
                even_odd: false,
                nodes: [[0.0, 0.0], [9.0, 0.0], [9.0, 9.0]].map(|a| Node3 { a, cin: a, cout: a }).to_vec(),
            },
            Rec::Props(vec![Prop { kind: 2, id: SHAPE, num: 3 }, size(WIDTH, 11), size(HEIGHT, 13)]),
            Rec::Pairs { parent: 0, pairs: vec![(11, 23)] },
            Rec::Fill(FillRec::Solid(13)),
        ]);
        (file, tile)
    }

    /// The text in the tile is not read for the shape, which is left out, but the shapes on the page
    /// that share the tile show it.
    #[test]
    fn a_shape_filled_with_a_tile_that_has_text_is_left_out_and_the_tile_keeps_the_text() {
        let (file, tile) = story_with_text_tile();
        for tile_first in [true, false] {
            let mut builder = Builder::new(&file, &Limits::default());
            let fill = |builder: &mut Builder<'_>| match builder.tile_fill(tile, UPRIGHT, false).unwrap() {
                Fill::Tile { tile, .. } => tile,
                other => panic!("{tile_first}: {other:?}"),
            };
            if tile_first {
                fill(&mut builder);
            }
            let shapes = builder.runs(9, 0).unwrap().iter().filter(|run| run.shape.is_some()).count();
            assert_eq!((shapes, builder.notes.get(HOLDS_TEXT)), (0, Some(&2)), "{tile_first}");
            let art = format!("{:?}", fill(&mut builder).items);
            assert!(art.contains("Ink"), "{tile_first}: {art}");
        }

        // Another shape with the tile does not read the art of the tile again.
        let mut builder = Builder::new(&file, &Limits::default());
        let spent = [4, 21].map(|holder| {
            let left = builder.geometry;
            assert_eq!(builder.holder_shape(holder).unwrap().err(), Some(HOLDS_TEXT));
            left - builder.geometry
        });
        assert!(spent[1] > 0 && spent[1] < spent[0], "{spent:?}");
        let unfilled = "tile fills were left unfilled";
        assert!(!builder.notes.contains_key(unfilled), "{:?}", builder.notes);

        let Fill::Tile { tile: page_tile, .. } = builder.tile_fill(tile, UPRIGHT, false).unwrap() else {
            panic!("expected a page tile");
        };

        // Deeper in a shape, the text is past the depth limit and is not met.
        builder.in_shape = true;
        builder.stack = (30..29 + u32::from(builder.depth_cap)).collect();
        let met = builder.texts;
        let deeper = builder.tile_fill(tile, UPRIGHT, false).unwrap();
        assert_eq!((deeper, builder.texts), (Fill::None, met), "all of it is past the limit");
        assert!(builder.notes.contains_key(unfilled), "{:?}", builder.notes);

        // Inside an object of the tile, that object is left out of the tile: here its text (17).
        builder.stack = vec![17];
        let inside = builder.tile_fill(tile, UPRIGHT, false).unwrap();
        assert!(matches!(inside, Fill::Tile { .. }) && builder.texts == met, "{inside:?}");

        // A fill that cannot be placed is lost without a look at the text.
        builder.notes.clear();
        builder.stack.clear();
        assert_eq!(builder.tile_fill(TileRec { scale: [0.0; 2], ..tile }, UPRIGHT, false).unwrap(), Fill::None);
        assert!(builder.notes.contains_key(unfilled), "{:?}", builder.notes);

        builder.in_shape = false;
        assert!(matches!(builder.tile_fill(tile, UPRIGHT, false).unwrap(), Fill::Tile { tile, .. } if Arc::ptr_eq(&page_tile, &tile)));
    }

    #[test]
    fn a_shape_meets_tile_text_within_the_depth_limit_even_when_the_tile_was_kept() {
        let (mut file, _) = story_with_text_tile();
        let list = |ids| Rec::List { ids };
        let group = |elements| Rec::Group { style: 0, elements, xform: 0, clip: false };
        file.recs[17] = list(vec![17, 27]);
        file.recs.extend([list(vec![20]), group(24), list(vec![25]), group(26), list(vec![3]), group(28)]);
        let Rec::Props(holder) = &mut file.recs[20] else { panic!("record 21 holds no properties") };
        holder[0].num = 29;

        // The extra group around holder 21's art puts the tile's path past the limit.
        let limits = Limits { max_depth: 6, ..Limits::default() };
        for tile_first in [false, true] {
            let mut builder = Builder::new(&file, &limits);
            if tile_first {
                assert_eq!(builder.holder_shape(4).unwrap().err(), Some(HOLDS_TEXT));
            }
            assert_eq!(builder.holder_shape(21).unwrap().err(), Some(HOLDS_TEXT), "{tile_first}");
        }
    }
}
