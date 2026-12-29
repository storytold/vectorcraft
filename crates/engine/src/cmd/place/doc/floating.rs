//! The floating pictures of a Word 97-2003 document's main text, headers and footers: the character
//! U+0008, whose shape is in one of the document's drawings (\[MS-DOC\] §1.3.5,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/85d6d318-0afc-4e6f-83f9-54d8444e3c35>).
//!
//! - A PlcfSpa (§2.8.27) of the main text and one of the headers and footers give each anchor an SPA
//!   (§2.9.253): the identifier of its shape, and the rectangle the shape has, in twips.
//! - The drawings are in an OfficeArtContent (§2.9.171): an OfficeArtDggContainer, whose BLIP store (\[MS-ODRAW\]
//!   §2.2.20) lists the files the document's shapes show, then a drawing of the main text and one of
//!   the headers and footers (§2.9.172), each an OfficeArtDgContainer (\[MS-ODRAW\] §2.2.13).
//! - A shape's `pib` is the number of its file in the store, from 1 on. The store holds the file, or an
//!   FBSE (\[MS-ODRAW\] §2.2.32) that holds it or gives its place in the WordDocument stream (`foDelay`).
//!
//! These rules are VectorCraft's own: a floating picture is placed in the text where its anchor is, at
//! the size of the SPA's rectangle, which a turned one has before its turn. A picture in a group and
//! one that fills a shape are left out with the drawn shapes. A drawing that is damaged is read up to
//! the damage, and the anchors whose shapes are not found are left out.
//!
//! The pictures share the limits and the copies of files of the inline ones ([`super::pictures`]). The
//! drawings are read once, to a fixed depth, and no more than [`MAX_DRAWING_RECORDS`] records of them.

use std::collections::HashMap;

use super::boxes::{CP, PLCS, SPA, entries};
use super::pictures::{Blip, FBSE, Inline, Record, SP_CONTAINER, Shape, embedded, next_record};
use super::{Fib, u32_at};

/// The FibRgFcLcb97 pair of the OfficeArtContent.
const DGG_INFO: usize = 50;
/// The most records read of the drawings, those of their BLIP store and of their shapes together.
const MAX_DRAWING_RECORDS: usize = 65_536;

/// The types of the records read (\[MS-ODRAW\] §2.2).
const DGG_CONTAINER: u16 = 0xF000;
const BSTORE_CONTAINER: u16 = 0xF001;
const DG_CONTAINER: u16 = 0xF002;
const SPGR_CONTAINER: u16 = 0xF003;

/// The width and height in points of an anchor's rectangle. None: it has none, and the picture has
/// the size of its file.
type Size = Option<(f64, f64)>;

/// A shape: its drawing, 0 for the main text's and 1 for the one of the headers and footers
/// (`dgglbl`), and its identifier.
type Id = (u8, u32);

/// The shapes that the anchors in the text name, and the files they show.
#[derive(Default)]
pub(super) struct Floating<'a> {
    /// The shape of the anchor at each place in the text, and its size.
    anchors: HashMap<usize, (Id, Size)>,
    /// The shapes of the drawings that have anchors.
    shapes: HashMap<Id, Shape<'a>>,
    /// The BLIP store: FBSEs and BLIPs.
    store: Vec<Record<'a>>,
    /// The WordDocument stream, which FBSEs give places in.
    wd: &'a [u8],
    /// An anchor whose shape could not be found was left out.
    pub(super) unread: bool,
}

impl<'a> Floating<'a> {
    /// The floating shapes of the WordDocument stream `wd`, whose tables are in the stream `table`.
    /// `places` are the anchors of the main text, and of the headers and footers, by character position:
    /// their places in the text, or None for one that is not placed. What is damaged has no shapes.
    pub(super) fn read(places: [&[(u32, Option<usize>)]; 2], wd: &'a [u8], table: &'a [u8], fib: &Fib, cmd: &str) -> Self {
        let part = |index| fib.part(table, index, cmd).ok().flatten();
        let mut floating = Self { wd, ..Self::default() };
        for ((drawing, places), (index, _)) in (0u8..).zip(places).zip(PLCS) {
            if !places.is_empty()
                && let Some(plc) = part(index)
            {
                floating.anchors.extend(anchors(plc, places).into_iter().map(|(at, (shape, size))| (at, ((drawing, shape), size))));
            }
        }
        if !floating.anchors.is_empty()
            && let Some(content) = part(DGG_INFO)
        {
            let mut left = MAX_DRAWING_RECORDS;
            floating.read_content(content, &mut left);
        }
        floating
    }

    /// Reads the BLIP store and the shapes of the OfficeArtContent `content`, at most `left` records of
    /// it. A drawing whose text has no anchors is passed over.
    fn read_content(&mut self, mut content: &'a [u8], left: &mut usize) {
        let Some(mut group) = next_record(&mut content, left).filter(|r| r.kind == DGG_CONTAINER) else { return };
        let store = std::iter::from_fn(|| next_record(&mut group.body, left)).find(|r| r.kind == BSTORE_CONTAINER);
        if let Some(mut store) = store {
            self.store = std::iter::from_fn(|| next_record(&mut store.body, left)).collect();
        }
        // The two drawings, each after the byte that says whose it is.
        for _ in 0..2 {
            let Some((&drawing, rest)) = content.split_first() else { return };
            content = rest;
            let Some(container) = next_record(&mut content, left).filter(|r| r.kind == DG_CONTAINER) else { return };
            if self.anchors.values().any(|((of, _), _)| *of == drawing) {
                self.read_drawing(drawing, container.body, left);
            }
        }
    }

    /// Reads the shapes of the OfficeArtDgContainer with `body`, that of `drawing`: those in it, and
    /// those of the group of all shapes. Of a group among them, only the shape that stands for it is
    /// read.
    fn read_drawing(&mut self, drawing: u8, mut body: &'a [u8], left: &mut usize) {
        while let Some(mut r) = next_record(&mut body, left) {
            match r.kind {
                SP_CONTAINER => self.add(drawing, r, false, left),
                SPGR_CONTAINER => {
                    while let Some(mut shape) = next_record(&mut r.body, left) {
                        let group = shape.kind == SPGR_CONTAINER;
                        let first = if group { next_record(&mut shape.body, left) } else { Some(shape) };
                        if let Some(shape) = first.filter(|r| r.kind == SP_CONTAINER) {
                            self.add(drawing, shape, group, left);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds the shape of `container`, in `drawing`, unless it is deleted or damaged. The pictures of a
    /// `group` are not its own.
    fn add(&mut self, drawing: u8, container: Record<'a>, group: bool, left: &mut usize) {
        let Some(mut shape) = Shape::of(container.body, left).filter(|shape| !shape.deleted) else { return };
        shape.blip = match shape.blip {
            _ if group => None,
            // 0 is no file's number. The picture of a shape that names one outside the document isn't in
            // the store.
            None | Some(Blip::Store(0)) => shape.linked.then_some(Blip::Store(0)),
            blip => blip,
        };
        self.shapes.entry((drawing, shape.id)).or_insert(shape);
    }

    /// The number among `pictures` of the picture whose anchor is at `at` of the text. None: it is left
    /// out.
    pub(super) fn show(&mut self, at: usize, pictures: &mut Inline<'_>) -> Option<usize> {
        let Some((drawing, shape, size)) = self.anchors.get(&at).and_then(|(id, size)| Some((id.0, self.shapes.get(id)?, *size))) else {
            self.unread = true;
            return None;
        };
        let file = match shape.blip {
            Some(Blip::Store(number)) => self.file(number),
            Some(Blip::Held(mut bytes)) => next_record(&mut bytes, &mut 1).and_then(embedded),
            None => None,
        };
        pictures.floating(drawing, shape.sized(size), file)
    }

    /// The BLIP with the number `number`, from 1 on, in the store.
    fn file(&self, number: u32) -> Option<Record<'a>> {
        let entry = *self.store.get((number as usize).checked_sub(1)?)?;
        if let Some(blip) = embedded(entry) {
            return Some(blip);
        }
        // A place of 0xFFFFFFFF, which no stream has, says that the file isn't in the stream.
        let place = u32_at(entry.body, 28).filter(|_| entry.kind == FBSE)? as usize;
        next_record(&mut self.wd.get(place..)?, &mut 1).and_then(embedded)
    }
}

/// The shape and the size of each anchor of `places` that the PlcfSpa `plc` lists: its first entry
/// for the anchor's character position.
fn anchors(plc: &[u8], places: &[(u32, Option<usize>)]) -> HashMap<usize, (u32, Size)> {
    let mut out = HashMap::new();
    let n = entries(plc, SPA).unwrap_or(0);
    for i in 0..n {
        let place = u32_at(plc, CP * i).and_then(|cp| places.binary_search_by_key(&cp, |p| p.0).ok());
        let Some(&(_, Some(at))) = place.and_then(|place| places.get(place)) else { continue };
        let field = |offset: usize| u32_at(plc, CP * (n + 1) + SPA * i + offset);
        // The rectangle's left, top, right and bottom are after the identifier.
        let side = |from: usize, to: usize| {
            let twips = f64::from(field(to)? as i32) - f64::from(field(from)? as i32);
            (twips > 0.0).then_some(twips / 20.0)
        };
        if let Some(shape) = field(0) {
            out.entry(at).or_insert_with(|| (shape, side(4, 12).zip(side(8, 16))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_links::png;
    use crate::tests_textimport::doc_pictures::{PIB, drawing, png_blip, record, shape};

    /// The shapes and the store of the OfficeArtContent `content`, for an anchor of the shape 1025 at
    /// the start of the main text.
    fn read(content: &[u8]) -> Floating<'_> {
        let mut floating = Floating { anchors: HashMap::from([(0, ((0, 1025), None))]), ..Floating::default() };
        let mut left = MAX_DRAWING_RECORDS;
        floating.read_content(content, &mut left);
        floating
    }

    /// No more than [`MAX_DRAWING_RECORDS`] records of a drawing are read, and the shapes after those
    /// are left out.
    #[test]
    fn the_shapes_past_the_most_records_of_a_drawing_are_left_out() {
        let store = record(1, BSTORE_CONTAINER, &png_blip(&png(4, 4, [9, 9, 9])));
        let of = |fillers: usize| {
            let inside = [record(0, 0xF011, &[]).repeat(fillers), shape(1025, 0, &[PIB], &[])].concat();
            [record(0, DGG_CONTAINER, &store), vec![0], record(0, DG_CONTAINER, &inside)].concat()
        };
        // The two containers, the store and its file, then the shape and its two records.
        let most = MAX_DRAWING_RECORDS - 7;
        let mut inline = Inline::default();
        assert_eq!(read(&of(most)).shapes.len(), 1);
        let past = of(most + 1);
        let mut past = read(&past);
        assert_eq!((past.shapes.len(), past.store.len()), (0, 1));
        assert_eq!((past.show(0, &mut inline), past.unread), (None, true));
    }

    /// A drawing cut short anywhere has no shapes: the main text's is the last of it.
    #[test]
    fn a_drawing_that_is_cut_short_has_no_shapes() {
        let whole = drawing(&[png_blip(&png(4, 4, [9, 9, 9]))], &[shape(1025, 0, &[PIB], &[])]);
        assert!(read(&whole).shapes.contains_key(&(0, 1025)));
        for len in 0..whole.len() {
            assert_eq!(read(&whole[..len]).shapes.len(), 0, "{len} of {}", whole.len());
        }
    }

    /// The first entry of a list of anchors for a place counts, and one for a character that is no anchor
    /// has none.
    #[test]
    fn an_anchor_has_the_shape_of_the_first_entry_for_its_place() {
        let (cps, shapes) = ([3u32, 3, 4, 9, 12], [1025u32, 1026, 1027, 1028]);
        // The anchor at 11 is in a header that is not placed.
        let places = [(3, Some(2)), (9, Some(7)), (11, None)];
        let mut plc: Vec<u8> = cps.iter().flat_map(|cp| cp.to_le_bytes()).collect();
        for shape in shapes {
            // Its left side is past its right one.
            let rect = if shape == 1028 { [400i32, 0, 0, 200] } else { [-200, 0, 200, 100] };
            plc.extend([&shape.to_le_bytes()[..], &rect.map(i32::to_le_bytes).concat(), &[0; 6]].concat());
        }
        let expected = HashMap::from([(2, (1025, Some((20.0, 5.0)))), (7, (1028, None))]);
        assert_eq!(anchors(&plc, &places), expected);
        // A list with a wrong size has no anchors.
        plc.push(0);
        assert_eq!(anchors(&plc, &places), HashMap::new());
    }
}
