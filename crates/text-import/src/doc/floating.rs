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
//! - A group is an OfficeArtSpgrContainer (\[MS-ODRAW\] §2.2.16,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-odraw/e42f26e5-c0eb-4d10-a708-eef5958af44d>):
//!   the shape that stands for it, whose OfficeArtFSPGR (§2.2.38) gives the group's coordinate system,
//!   then the shapes and groups in it, each with an OfficeArtChildAnchor (§2.2.39) in those units.
//!
//! These rules are VectorCraft's own: a floating picture is placed in the text where its anchor is, at
//! the size of the SPA's rectangle, which a turned one has before its turn. The pictures of a group are
//! placed one after the other where the group's anchor is, in the file's order, each with the size, turn
//! and flip that the groups around it give it, as those of a `.docx` document are; where they are in
//! the group is not kept. One without a rectangle in its group, or in a group without a size or a
//! coordinate system, has the size of its file, as a floating picture without a rectangle has, and one
//! whose rectangle is cut short is damaged. The other shapes of a group are left out with the drawn shapes, unless they
//! have text, which is that of a text box. A drawing that is damaged is read up to the damage, and the
//! anchors whose shapes are not found are left out; so are the damaged shapes of a group.
//!
//! The pictures share the limits and the copies of files of the inline ones ([`super::pictures`]). The
//! shapes with anchors are read once, and what is in a group each time its anchor is. No more than
//! [`MAX_DRAWING_RECORDS`] records are read in all, with each full set of 256 property entries per
//! group member shape counting as one more record. That holds for each chunk of the file, and a drawing that
//! has more records than one chunk may have needs free memory for the others to be read. Shapes inside more
//! than [`MAX_GROUPS`] groups are left out.

use std::collections::HashMap;

use vectorcraft_doc::source::need_memory;

use super::super::docx::pictures::Space;
use super::boxes::{CP, PLCS, SPA, entries};
use super::pictures::{Blip, FBSE, Inline, Record, SP_CONTAINER, Shape, Size, embedded, extent, next_record};
use super::{Fib, limits, u32_at};

/// The FibRgFcLcb97 pair of the OfficeArtContent.
const DGG_INFO: usize = 50;
/// The shared record budget, for each chunk of the file, for the drawings, their BLIP store, and their shapes. Each full set of
/// 256 property entries in a group member shape counts as one more record each time it is read.
const MAX_DRAWING_RECORDS: usize = 65_536;
/// The bytes of the header that each record starts with (\[MS-ODRAW\] §2.2.1).
const RECORD_HEADER: usize = 8;
/// About the most memory that is kept for a record: an entry of the BLIP store, or a shape with its anchor.
const RECORD_MEMORY: u64 = 512;
/// The most groups around a shape that is read.
const MAX_GROUPS: usize = 32;

/// The types of the records read (\[MS-ODRAW\] §2.2).
const DGG_CONTAINER: u16 = 0xF000;
const BSTORE_CONTAINER: u16 = 0xF001;
const DG_CONTAINER: u16 = 0xF002;
const SPGR_CONTAINER: u16 = 0xF003;

/// A shape: its drawing, 0 for the main text's and 1 for the one of the headers and footers
/// (`dgglbl`), and its identifier.
type Id = (u8, u32);

/// A shape of a drawing.
#[derive(Clone, Copy)]
struct Held<'a> {
    shape: Shape<'a>,
    /// The records of the shapes and groups in the group that the shape stands for. None: it is a shape
    /// of its own.
    members: Option<&'a [u8]>,
}

/// The shapes that the anchors in the text name, and the files they show.
#[derive(Default)]
pub(super) struct Floating<'a> {
    /// The shape of the anchor at each place in the text, and its size, or None without one.
    anchors: HashMap<usize, (Id, Size)>,
    /// The shapes of the drawings that have anchors.
    shapes: HashMap<Id, Held<'a>>,
    /// The document has an OfficeArtContent, whether or not it can be read.
    drawn: bool,
    /// The BLIP store: FBSEs and BLIPs.
    store: Vec<Record<'a>>,
    /// The WordDocument stream, which FBSEs give places in.
    wd: &'a [u8],
    /// The remaining drawing record budget.
    left: usize,
    /// An anchor whose shape is not found, or a shape of a group that can't be read, was left out.
    pub(super) unread: bool,
}

/// How many records of the OfficeArtContent `content` are read in all. When it can have more than one chunk
/// may, there must be free memory for what is kept of them, or no more than one chunk's are read.
fn budget(content: &[u8]) -> usize {
    let most = limits::count(MAX_DRAWING_RECORDS);
    let held = (content.len() / RECORD_HEADER).min(most);
    let fits = held <= MAX_DRAWING_RECORDS || need_memory((held as u64).saturating_mul(RECORD_MEMORY)).is_ok();
    if fits { most } else { MAX_DRAWING_RECORDS }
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
        if !floating.anchors.is_empty() {
            let content = fib.part(table, DGG_INFO, cmd);
            floating.drawn = !matches!(content, Ok(None));
            if let Ok(Some(content)) = content {
                floating.left = budget(content);
                floating.read_content(content);
            }
        }
        floating
    }

    /// Reads the BLIP store and the shapes of the OfficeArtContent `content`. A drawing whose text has no
    /// anchors is passed over.
    fn read_content(&mut self, mut content: &'a [u8]) {
        let left = &mut self.left;
        let Some(mut group) = next_record(&mut content, left).filter(|r| r.kind == DGG_CONTAINER) else { return };
        let store = std::iter::from_fn(|| next_record(&mut group.body, left)).find(|r| r.kind == BSTORE_CONTAINER);
        if let Some(mut store) = store {
            self.store = std::iter::from_fn(|| next_record(&mut store.body, left)).collect();
        }
        // The two drawings, each after the byte that says whose it is.
        for _ in 0..2 {
            let Some((&drawing, rest)) = content.split_first() else { return };
            content = rest;
            let Some(container) = next_record(&mut content, &mut self.left).filter(|r| r.kind == DG_CONTAINER) else { return };
            if self.anchors.values().any(|((of, _), _)| *of == drawing) {
                self.read_drawing(drawing, container.body);
            }
        }
    }

    /// Reads the shapes of the OfficeArtDgContainer with `body`, that of `drawing`: those in it, and
    /// those of the group of all shapes. Of a group among them, only the shape that stands for it is
    /// read.
    fn read_drawing(&mut self, drawing: u8, mut body: &'a [u8]) {
        while let Some(mut r) = next_record(&mut body, &mut self.left) {
            match r.kind {
                SP_CONTAINER => self.add(drawing, r),
                SPGR_CONTAINER => {
                    while let Some(shape) = next_record(&mut r.body, &mut self.left) {
                        self.add(drawing, shape);
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds the shape or group `container`, in `drawing`, unless it is deleted or damaged.
    fn add(&mut self, drawing: u8, container: Record<'a>) {
        if let Some(held) = self.held(container, false).filter(|held| !held.shape.deleted)
            && let Some(id) = held.shape.id
        {
            self.shapes.entry((drawing, id)).or_insert(held);
        }
    }

    /// The shape or group `container`. None: it is neither, or the shape is damaged or has no identifier.
    fn held(&mut self, mut container: Record<'a>, charge_properties: bool) -> Option<Held<'a>> {
        let group = container.kind == SPGR_CONTAINER;
        let first = if group { next_record(&mut container.body, &mut self.left)? } else { container };
        let shape = Shape::of(Some(first).filter(|r| r.kind == SP_CONTAINER)?.body, &mut self.left, charge_properties)?;
        shape.id?;
        Some(Held { shape: shape.with_store(), members: group.then_some(container.body) })
    }

    /// The numbers among `pictures` of the pictures whose anchor is at `at` of the text: none for one
    /// that is left out, and any number for a group. The anchor of a text box (`boxed`) needs no shape in
    /// a document without drawings.
    pub(super) fn show(&mut self, at: usize, boxed: bool, pictures: &mut Inline<'_>) -> Vec<usize> {
        let Some((held, size)) = self.anchors.get(&at).and_then(|(id, size)| Some((*self.shapes.get(id)?, *size))) else {
            self.unread |= !boxed || self.drawn;
            return vec![];
        };
        let sides = held.shape.sides(Space::DRAWING);
        let Some(members) = held.members else {
            return self.picture(&held.shape, (sides, size), boxed, pictures).into_iter().collect();
        };
        if held.shape.hidden {
            return vec![];
        }
        self.group(members, sides.of_group(size, held.shape.units), pictures)
    }

    /// Whether the box's visible shape was left out when its anchor was read as a text box.
    pub(super) fn omits_box_shape(&self, at: usize, shape: u32) -> bool {
        let Some((id, size)) = self.anchors.get(&at).filter(|(id, _)| id.1 == shape) else { return false };
        self.shapes
            .get(id)
            .is_some_and(|held| held.members.is_none() && !held.shape.hidden && held.shape.shows(held.shape.sides(Space::DRAWING), *size).is_none())
    }

    /// The numbers among `pictures` of the pictures in the group whose shapes and groups are the records
    /// `members`, in `space`. What can't be read of it is left out.
    fn group(&mut self, members: &'a [u8], space: Space, pictures: &mut Inline<'_>) -> Vec<usize> {
        let mut shown = vec![];
        // What is left to read of each group around the one being read, the innermost last.
        let mut groups = vec![(members, space)];
        while let Some((mut body, mut space)) = groups.pop() {
            while let Some(member) = next_record(&mut body, &mut self.left) {
                if !matches!(member.kind, SP_CONTAINER | SPGR_CONTAINER) {
                    continue;
                }
                let Some(Held { shape, members }) = self.held(member, true) else {
                    self.unread = true;
                    continue;
                };
                if shape.deleted || shape.hidden {
                    continue;
                }
                let sides = shape.sides(space);
                let size = shape.anchor.and_then(|size| sides.scaled(size));
                match members {
                    None => shown.extend(self.picture(&shape, (sides, size), shape.text, pictures)),
                    // The group being read is one of those around it too.
                    Some(_) if groups.len() + 1 >= MAX_GROUPS => self.unread = true,
                    Some(members) => {
                        groups.push((body, space));
                        (body, space) = (members, sides.of_group(size, shape.units));
                    }
                }
            }
            // The next record is damaged, or past the most that are read.
            self.unread |= !body.is_empty();
        }
        shown
    }

    /// The number among `pictures` of the picture that `shape` shows, with its sides in `sides`, at
    /// `size`. None: it is left out, or it is a drawn shape, which is missed unless it is a text box
    /// (`boxed`).
    fn picture(&self, shape: &Shape<'a>, (sides, size): (Space, Size), boxed: bool, pictures: &mut Inline<'_>) -> Option<usize> {
        if shape.hidden {
            return None;
        }
        let Some(shows) = shape.shows(sides, size) else {
            pictures.shapes |= !boxed;
            return None;
        };
        let file = match shows.blip {
            Blip::Store(number) => self.file(number),
            Blip::Held(mut bytes) => next_record(&mut bytes, &mut 1).and_then(embedded),
        };
        pictures.floating(shows, file)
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
        let spa = CP * (n + 1) + SPA * i;
        if let Some(shape) = u32_at(plc, spa) {
            // The rectangle, in twips, is after the identifier.
            let size = || plc.get(spa + CP..).and_then(extent).map(|(w, h)| (w / 20.0, h / 20.0));
            out.entry(at).or_insert_with(|| (shape, size()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{PIB, drawing, group, member, png, png_blip, record, shape, with_record};

    /// The shapes and the store of the OfficeArtContent `content`, for an anchor of the shape 1025 at
    /// the start of the main text.
    fn read(content: &[u8]) -> Floating<'_> {
        let anchors = HashMap::from([(0, ((0, 1025), None))]);
        let mut floating = Floating { anchors, left: MAX_DRAWING_RECORDS, ..Floating::default() };
        floating.read_content(content);
        floating
    }

    /// A drawing in a file of two chunks has the records of two, when there is the memory for them.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn more_records_than_one_chunk_has_need_free_memory() {
        use vectorcraft_doc::source::with_free;

        use crate::text::MAX_TEXT;

        let records = |n: usize| record(0, 0xF011, &[]).repeat(n);
        let [short, long] = [records(MAX_DRAWING_RECORDS), records(MAX_DRAWING_RECORDS + 1)];
        let read = |content: &[u8], bytes: usize, free: u64| {
            with_free(Some(free), None, || limits::reading(bytes as u64, || Ok(budget(content)))).map_err(|e| e.to_string())
        };
        assert_eq!(read(&short, MAX_TEXT + 1, 0), Ok(2 * MAX_DRAWING_RECORDS), "one chunk's records ask for none");
        assert_eq!(read(&long, MAX_TEXT + 1, 0), Ok(MAX_DRAWING_RECORDS), "the document still opens");
        assert_eq!(read(&long, MAX_TEXT + 1, 1 << 40), Ok(2 * MAX_DRAWING_RECORDS));
        assert_eq!(read(&long, MAX_TEXT, 1 << 40), Ok(MAX_DRAWING_RECORDS));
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
        let mut inline = Inline::reading();
        assert_eq!(read(&of(most)).shapes.len(), 1);
        let past = of(most + 1);
        let mut past = read(&past);
        assert_eq!((past.shapes.len(), past.store.len()), (0, 1));
        assert_eq!((past.show(0, false, &mut inline), past.unread), (vec![], true));
    }

    /// The records of a group count towards [`MAX_DRAWING_RECORDS`] each time it is shown, and the shapes
    /// after those are left out.
    #[test]
    fn the_shapes_past_the_most_records_of_a_group_are_left_out() {
        let store = record(1, BSTORE_CONTAINER, &png_blip(&png(4, 4, [9, 9, 9])));
        let rect = [0, 0, 100, 100];
        let of = |fillers: usize| {
            let members = [record(0, 0xF011, &[]).repeat(fillers), member(&shape(1026, 2, &[PIB], &[]), rect)];
            let all = record(0, SPGR_CONTAINER, &group(&shape(1025, 1, &[], &[]), rect, &members));
            [record(0, DGG_CONTAINER, &store), vec![0], record(0, DG_CONTAINER, &all)].concat()
        };
        // The two containers, the store and its file; the group of all shapes, the group and the shape that
        // stands for it with its three records; then the picture and its three.
        let most = MAX_DRAWING_RECORDS - 14;
        let mut inline = Inline::reading();
        let fits = of(most);
        let mut fits = read(&fits);
        assert_eq!((fits.show(0, false, &mut inline), fits.unread), (vec![0], false));
        assert_eq!((fits.show(0, false, &mut inline), fits.unread), (vec![], true), "none are left the second time");
        let past = of(most + 1);
        let mut past = read(&past);
        assert_eq!((past.show(0, false, &mut inline), past.unread), (vec![], true));
    }

    #[test]
    fn the_properties_of_a_group_member_count_each_time_it_is_shown() {
        let rect = [0, 0, 100, 100];
        let mut props = [(0x3FFF, 0); 128];
        props[0] = PIB;
        let tertiary = record(129, 0xF122, &[[0xFF, 0x3F, 0, 0, 0, 0]; 129].concat());
        let picture = with_record(&shape(1026, 2, &props, &[]), &tertiary);
        let group = group(&shape(1025, 1, &[], &[]), rect, &[member(&picture, rect)]);
        let content = drawing(&[png_blip(&png(4, 4, [9, 9, 9]))], &[group]);
        let mut floating = read(&content);
        floating.anchors.insert(1, ((0, 1025), None));
        // Each anchor reads the member container and its four records, plus one charge for 257 properties.
        floating.left = 11;
        let mut inline = Inline::reading();
        assert_eq!((floating.show(0, false, &mut inline), floating.unread, floating.left), (vec![0], false, 5));
        assert_eq!((floating.show(1, false, &mut inline), floating.unread), (vec![], true));
    }

    /// A picture in no more than [`MAX_GROUPS`] groups is read.
    #[test]
    fn a_picture_in_too_many_groups_is_left_out() {
        let rect = [0, 0, 100, 100];
        // A picture inside `depth` groups, the outermost of them with the anchor.
        let of = |depth: usize| {
            let nested = (1..depth)
                .fold(member(&shape(1027, 2, &[PIB], &[]), rect), |inside, _| group(&member(&shape(1026, 3, &[], &[]), rect), rect, &[inside]));
            drawing(&[png_blip(&png(4, 4, [9, 9, 9]))], &[group(&shape(1025, 1, &[], &[]), rect, &[nested])])
        };
        let mut inline = Inline::reading();
        for (depth, expected) in [(1, (vec![0], false)), (MAX_GROUPS, (vec![0], false)), (MAX_GROUPS + 1, (vec![], true))] {
            let content = of(depth);
            let mut floating = read(&content);
            assert_eq!((floating.show(0, false, &mut inline), floating.unread), expected, "{depth}");
        }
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
