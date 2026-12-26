//! Tagged PDF: the structure tree and the marked content it names (ISO 32000-1, 14.6 to 14.8).
//!
//! The PDF writer can't tag content inside form XObjects, where text in groups, layers and
//! overprinting art is drawn. So the export draws a mark ([`mark`]) before and after each type
//! object, an empty clip whose points spell the object's index, and [`finish`] rewrites the
//! written file: a type object's content becomes a `/P` marked-content sequence and all other
//! painting becomes `/Artifact`. The marks are removed.
//!
//! The reading order is VectorCraft's own rule: the pages in order, on each page the type objects
//! from the bottom of the stack to the top, and the frames of a threaded story together, in thread
//! order, where the first of them painted stands.

use std::collections::{BTreeMap, HashMap, HashSet};

use craft::pdf::write::backend as krilla;
use craft_geom::Point;
use krilla::geom::PathBuilder;
use vectorcraft_doc::{Document, NodeId};

use crate::encrypt::{Lexer, Obj, Tok, is_white};
use crate::forms::{Object, objects, resources};
use crate::output::text_string;
use crate::patch::{Patch, Xref};
use crate::surface::{Surface, affine};
use crate::{PdfError, PdfSettings};

/// A type object the export drew between marks; its index in the list is the marks' number.
#[derive(Debug)]
pub(crate) struct Tag {
    pub node: NodeId,
    /// The characters shown, when they aren't all written as text in reading order (`/ActualText`).
    pub actual: Option<String>,
}

/// What the export does with the type objects it draws ([`crate::PdfOptions::tagged`]).
#[derive(Debug, Default)]
pub(crate) enum Tagging {
    /// They have no place in the structure tree: no tree is written, or a mask, a pattern tile,
    /// brush art, color glyph art or the printer's marks are being drawn.
    #[default]
    Off,
    /// Each one is marked.
    On,
    /// Another pass of a type object uses its existing tag.
    Again(u32),
    /// The first pass of a clipping group uses its reserved tags from this index on.
    Reserved(u32),
    /// Another pass of a group of type objects with tags from this index on.
    /// Each one uses its existing tag, or is marked as a new one when it has none there.
    AgainFrom(u32),
    /// They stand in an inline graphic of the type object being drawn, and belong to it.
    Inside(Shown),
}

impl Tagging {
    /// Brush art or pattern tiles were drawn as part of what is being drawn. Type in them is written
    /// inside the marks of the type object they paint, so its paragraph spells its own characters out.
    pub fn spell_out(&mut self) {
        if let Self::Inside(shown) = self {
            shown.written = false;
        }
    }
}

/// What a type object being drawn shows.
#[derive(Debug, Default)]
pub(crate) struct Shown {
    /// The index of its own tag; none for type in an inline graphic of another type object.
    pub tag: Option<u32>,
    /// Whether all its characters, and no others, are written as text in reading order, in one pass
    /// per run.
    /// Characters in inline graphics also require replacement text.
    pub written: bool,
    /// The characters in each inline graphic drawn so far, by the graphic's place in the text.
    pub inline: Vec<(usize, String)>,
    /// The type objects and their characters in the inline graphic being drawn.
    pub nested: Vec<(NodeId, String)>,
    /// Objects whose characters an earlier clipping paint pass records.
    pub skip_nested: Vec<NodeId>,
}

/// Refuse tags in a file whose PDF version has none.
pub fn check_tagged(set: &PdfSettings) -> Result<(), PdfError> {
    if set.pdf13() {
        return Err(PdfError::BadSetting("a tagged PDF needs PDF 1.4 or later: PDF 1.3, PDF/X-1a and PDF/X-3 files have no tags".into()));
    }
    Ok(())
}

fn bad(why: &str) -> PdfError {
    PdfError::Write(format!("can't tag the PDF: {why}"))
}

// ---------- marks ----------

/// The two points a mark goes between, far off the page: each segment to the first writes a 0,
/// each to the second a 1. Only whether two points are equal is read back, so it doesn't matter
/// how the page's transform writes them.
const POINTS: [(f32, f32); 2] = [(-32100.0, 0.0), (-32099.0, 1.0)];
/// The bits every mark starts with.
const MAGIC: u8 = 0b1011_0100;
/// The bits of a mark: [`MAGIC`], whether it ends the object, and the object's index.
const BITS: usize = 8 + 1 + 32;

/// Draw the mark that starts (or, with `end`, ends) the type object `index`. `false`, with nothing
/// drawn, under a transform that flattens the art or can't hold the mark's points apart.
pub(crate) fn mark(s: &mut Surface, end: bool, index: u32) -> bool {
    let Some(back) = s.page_transform().invert() else { return false };
    s.push_transform(&back);
    let drawn = affine(s.page_transform());
    let near = |(x, y): (f32, f32)| {
        let p = Point::new(x.into(), y.into());
        // `false` for a transform with values that aren't finite.
        (drawn * p).distance(p) < 0.25
    };
    let fits = POINTS.into_iter().all(near);
    if fits {
        let [zero, one] = POINTS;
        let mut pb = PathBuilder::new();
        pb.move_to(zero.0, zero.1);
        pb.line_to(one.0, one.1);
        let bits = (u64::from(MAGIC) << 33) | (u64::from(end) << 32) | u64::from(index);
        for i in (0..BITS).rev() {
            let (x, y) = if bits >> i & 1 == 1 { one } else { zero };
            pb.line_to(x, y);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            s.push_clip_path(&path, &krilla::paint::FillRule::NonZero);
            s.pop();
        }
    }
    s.pop();
    fits
}

/// The mark whose `q` is at `pos` of `content`: whether it ends an object, the object's index and
/// where the mark's `Q` ends.
fn read_mark(content: &[u8], pos: usize) -> Option<(bool, u32, usize)> {
    let mut lx = Lexer::at(content, pos);
    let mut word = || match lx.next()? {
        (Tok::Word(w), _, end) => Some((w, end)),
        _ => None,
    };
    (word()?.0 == b"q").then_some(())?;
    let mut point = |operator: &[u8]| {
        let (x, y) = (word()?.0, word()?.0);
        (word()?.0 == operator).then_some((x, y))
    };
    let zero = point(b"m")?;
    let one = point(b"l")?;
    (zero != one).then_some(())?;
    let mut bits = 0u64;
    for _ in 0..BITS {
        let p = point(b"l")?;
        (p == zero || p == one).then_some(())?;
        bits = bits << 1 | u64::from(p == one);
    }
    (bits >> 33 == u64::from(MAGIC)).then_some(())?;
    let mut end = 0;
    for operator in [&b"h"[..], b"W", b"n", b"Q"] {
        let (w, at) = word()?;
        (w == operator).then_some(())?;
        end = at;
    }
    Some((bits >> 32 & 1 == 1, u32::try_from(bits & u64::from(u32::MAX)).ok()?, end))
}

// ---------- content streams ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A type object: its index, where its content between the marks starts and ends, and whether
    /// that content paints.
    Text { index: u32, body: (usize, usize), painted: bool },
    /// The start or the end of marked content outside text objects (a PDF layer's `/OC`).
    Marked,
    /// The use of a form XObject outside type objects.
    Form(u32),
    /// Any other painting outside type objects.
    Paint,
}

/// A part of a content stream, from its first operand (or its first mark) on.
#[derive(Debug)]
struct Part {
    kind: Kind,
    start: usize,
    end: usize,
}

/// The parts of `content` in order, `forms` being the form XObjects its resources name. `None`
/// when it can't be read to its end or its marks don't pair up.
fn parts(content: &[u8], forms: &HashMap<&[u8], u32>) -> Option<Vec<Part>> {
    let mut out: Vec<Part> = vec![];
    // The type object being read: its index, where its mark starts and ends, and whether it paints.
    let mut text: Option<(u32, usize, usize, bool)> = None;
    let mut lx = Lexer::at(content, 0);
    let (mut depth, mut in_text) = (0usize, false);
    // The first operand and the last name since the last operator.
    let (mut operands, mut name) = (None, None);
    let mut read = 0;
    while let Some((tok, start, end)) = lx.next() {
        read = end;
        let first = *operands.get_or_insert(start);
        let word = match tok {
            Tok::DictOpen | Tok::ArrayOpen => {
                depth += 1;
                continue;
            }
            Tok::DictClose | Tok::ArrayClose => {
                depth = depth.checked_sub(1)?;
                continue;
            }
            Tok::Name(n) => {
                name = Some(n);
                continue;
            }
            Tok::Word(w) if depth == 0 && !w.first().is_some_and(|b| b.is_ascii_digit() || b"+-.".contains(b)) => w,
            Tok::Str(_) | Tok::Word(_) => continue,
        };
        operands = None;
        let name = name.take();
        let kind = match word {
            b"q" => {
                let Some((ends, index, after)) = read_mark(content, start) else { continue };
                lx = Lexer::at(content, after);
                read = after;
                match (ends, text.take()) {
                    (false, None) => text = Some((index, start, after, false)),
                    (true, Some((open, from, body, painted))) if open == index => {
                        out.push(Part { kind: Kind::Text { index, body: (body, start), painted }, start: from, end: after });
                    }
                    _ => return None,
                }
                continue;
            }
            b"BT" | b"ET" => {
                in_text = word == b"BT";
                continue;
            }
            b"BDC" | b"BMC" | b"EMC" if !in_text => Kind::Marked,
            b"Do" => name.and_then(|n| forms.get(n)).map_or(Kind::Paint, |form| Kind::Form(*form)),
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"sh" | b"Tj" | b"TJ" | b"'" | b"\"" => Kind::Paint,
            // Inline image data isn't PDF syntax (the writer writes none).
            b"BI" | b"ID" => return None,
            _ => continue,
        };
        match (&mut text, kind) {
            (Some((.., painted)), Kind::Paint | Kind::Form(_)) => *painted = true,
            (Some(_), _) => {}
            // One part says that this stretch paints.
            (None, Kind::Paint) if out.last().is_some_and(|p| p.kind == Kind::Paint) => {}
            (None, _) => out.push(Part { kind, start: first, end }),
        }
    }
    let whole = text.is_none() && depth == 0 && content.get(read..)?.iter().all(|b| is_white(*b));
    whole.then_some(out)
}

/// `content` without its marks. With `tag`, each type object that paints is a `/P` marked-content
/// sequence and all other painting is an artifact, except the uses of the forms `tag` names, which
/// hold tagged content themselves. Also the type objects by marked-content identifier.
fn rewrite(content: &[u8], parts: &[Part], tag: Option<&HashSet<u32>>) -> Option<(Vec<u8>, Vec<u32>)> {
    let mut out = Vec::with_capacity(content.len() + parts.len() * 32);
    let mut ids = vec![];
    let (mut from, mut painted) = (0, false);
    // A sequence starts on a line of its own, whatever the operator before it ends with.
    let start_line = |out: &mut Vec<u8>| {
        if out.last().is_some_and(|b| !is_white(*b)) {
            out.push(b'\n');
        }
    };
    let other = |out: &mut Vec<u8>, bytes: &[u8], painted: bool| {
        if painted && tag.is_some() {
            start_line(out);
            out.extend_from_slice(b"/Artifact BMC\n");
            out.extend_from_slice(bytes);
            out.extend_from_slice(b"\nEMC\n");
        } else {
            out.extend_from_slice(bytes);
        }
    };
    for p in parts {
        let apart = match p.kind {
            Kind::Paint => false,
            Kind::Form(form) => tag.is_some_and(|tagged| tagged.contains(&form)),
            Kind::Text { .. } | Kind::Marked => true,
        };
        if !apart {
            painted = true;
            continue;
        }
        other(&mut out, content.get(from..p.start)?, std::mem::take(&mut painted));
        match p.kind {
            Kind::Text { index, body: (start, end), painted } => {
                let body = content.get(start..end)?;
                if painted && tag.is_some() {
                    start_line(&mut out);
                    out.extend_from_slice(format!("/P <</MCID {}>> BDC\n", ids.len()).as_bytes());
                    out.extend_from_slice(body);
                    out.extend_from_slice(b"\nEMC\n");
                    ids.push(index);
                } else {
                    out.extend_from_slice(body);
                }
            }
            _ => out.extend_from_slice(content.get(p.start..p.end)?),
        }
        from = p.end;
    }
    other(&mut out, content.get(from..)?, painted);
    Some((out, ids))
}

// ---------- the written file ----------

/// A content stream a page draws.
struct Stream {
    /// The object with its resources, which its marked content is numbered in: the page or the form.
    holder: u32,
    /// The (first) page that draws it.
    page: u32,
    parts: Vec<Part>,
}

/// Where a type object's marked content is.
struct Place {
    page: u32,
    /// The form XObject that holds it, for content that isn't the page's own.
    form: Option<u32>,
    id: usize,
}

/// The form XObjects the content of `o` (a page or a form) can draw, by resource name.
fn forms_of<'o>(objects: &'o HashMap<u32, Object<'_>>, o: &'o Object<'_>) -> HashMap<&'o [u8], u32> {
    let table = match resources(objects, o).and_then(|r| r.get(b"XObject")) {
        Some(Obj::Ref(n, _)) => objects.get(n).map(|t| &t.dict),
        table => table,
    };
    let Some(Obj::Dict { entries, .. }) = table else { return HashMap::new() };
    entries
        .iter()
        .filter_map(|(name, x)| match x {
            Obj::Ref(n, _) if objects.get(n).is_some_and(|o| o.dict.name(b"Subtype") == Some(b"Form")) => Some((*name, *n)),
            _ => None,
        })
        .collect()
}

/// The content streams the pages draw, by object number, and the forms among them that hold tagged
/// content, or draw a form that does.
fn drawn(pdf: &[u8], objects: &HashMap<u32, Object<'_>>) -> Result<(BTreeMap<u32, Stream>, HashSet<u32>), PdfError> {
    let mut pages: Vec<u32> = objects.iter().filter(|(_, o)| o.dict.name(b"Type") == Some(b"Page")).map(|(n, _)| *n).collect();
    pages.sort_unstable();
    let mut streams = BTreeMap::new();
    // The streams that draw each form.
    let mut users: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut tagged = vec![];
    for page in pages {
        let contents = objects.get(&page).and_then(|o| o.dict.get(b"Contents"));
        let Some(Obj::Ref(contents, _)) = contents else { return Err(bad("a page's content isn't one stream")) };
        let mut left = vec![(*contents, page)];
        while let Some((number, holder)) = left.pop() {
            if streams.contains_key(&number) {
                continue;
            }
            vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
            let (Some(o), Some(holds)) = (objects.get(&number), objects.get(&holder)) else { return Err(bad("a content stream is missing")) };
            let content = o.data(pdf, u64::MAX).ok_or_else(|| bad("a content stream can't be read"))?;
            let parts = parts(&content, &forms_of(objects, holds)).ok_or_else(|| bad("a content stream can't be read"))?;
            for p in &parts {
                if let Kind::Form(form) = p.kind {
                    users.entry(form).or_default().push(number);
                    left.push((form, form));
                }
            }
            if parts.iter().any(|p| matches!(p.kind, Kind::Text { painted: true, .. })) {
                tagged.push(number);
            }
            streams.insert(number, Stream { holder, page, parts });
        }
    }
    let mut holding = HashSet::new();
    while let Some(number) = tagged.pop() {
        if holding.insert(number) {
            tagged.extend(users.get(&number).into_iter().flatten());
        }
    }
    Ok((streams, holding))
}

/// The type objects `painted` (indices of `tags` and the page of each, in paint order) in reading
/// order: page by page, the frames a page holds of a threaded story together, where the first of
/// them painted stands.
fn reading_order(doc: &Document, tags: &[Tag], painted: impl Iterator<Item = (u32, u32)>) -> Vec<u32> {
    let frames: HashMap<NodeId, (usize, usize)> =
        doc.text_threads.iter().enumerate().flat_map(|(thread, frames)| frames.iter().enumerate().map(move |(at, f)| (*f, (thread, at)))).collect();
    let mut groups: Vec<Vec<(usize, u32)>> = vec![];
    // The group of each thread on a page, and of each repeat of it there (the copies in other
    // instances of a symbol).
    let mut group_of: HashMap<(u32, usize, usize), usize> = HashMap::new();
    let mut seen: HashMap<(u32, NodeId), usize> = HashMap::new();
    for (index, page) in painted {
        let node = usize::try_from(index).ok().and_then(|i| tags.get(i)).map(|t| t.node);
        let Some((node, (thread, at))) = node.and_then(|n| Some((n, *frames.get(&n)?))) else {
            groups.push(vec![(0, index)]);
            continue;
        };
        let repeat = seen.entry((page, node)).or_default();
        let group = *group_of.entry((page, thread, *repeat)).or_insert(groups.len());
        *repeat += 1;
        match groups.get_mut(group) {
            Some(frames) => frames.push((at, index)),
            None => groups.push(vec![(at, index)]),
        }
    }
    for g in &mut groups {
        g.sort_unstable();
    }
    groups.into_iter().flatten().map(|(_, index)| index).collect()
}

/// Tag `pdf` (as [`crate::export`] writes `doc` with `set`, its type objects between the marks of
/// `tags`): a structure tree of one `/P` element per type object that paints, everything else an
/// artifact.
pub(crate) fn finish(pdf: Vec<u8>, doc: &Document, set: &PdfSettings, tags: &[Tag]) -> Result<Vec<u8>, PdfError> {
    let xref = Xref::read(&pdf).ok_or_else(|| bad("the written PDF has no cross-reference table"))?;
    let objects = objects(&pdf, &xref);
    let (streams, holding) = drawn(&pdf, &objects)?;
    let mut patch = Patch::new(&xref);
    let mut places: BTreeMap<u32, Vec<Place>> = BTreeMap::new();
    // The type objects of each page or form that holds some, by marked-content identifier.
    let mut parents: Vec<Vec<u32>> = vec![];
    for (number, stream) in &streams {
        // A page holds its content in another object, a form in its own.
        let is_page = stream.holder != *number;
        if !is_page && !holding.contains(number) && stream.parts.iter().all(|p| !matches!(p.kind, Kind::Text { .. })) {
            continue;
        }
        vectorcraft_doc::cancel::check().map_err(|_| PdfError::Cancelled)?;
        let (Some(o), Some(holder)) = (objects.get(number), objects.get(&stream.holder)) else { return Err(bad("a content stream is missing")) };
        let content = o.data(&pdf, u64::MAX).ok_or_else(|| bad("a content stream can't be read"))?;
        // A form without tagged content is an artifact, or a type object's, where it is drawn.
        let tag = (is_page || holding.contains(number)).then_some(&holding);
        let (new, ids) = rewrite(&content, &stream.parts, tag).ok_or_else(|| bad("a content stream can't be read"))?;
        o.rewrite(&mut patch, &new)?;
        if ids.is_empty() {
            continue;
        }
        let Obj::Dict { start, .. } = holder.dict else { return Err(bad("a page has no dictionary")) };
        patch.replace(start + 2, start + 2, format!("/StructParents {}", parents.len()).into_bytes());
        for (id, index) in ids.iter().enumerate() {
            places.entry(*index).or_default().push(Place { page: stream.page, form: (!is_page).then_some(*number), id });
        }
        parents.push(ids);
    }
    // Masks and pattern tiles aren't drawn by a page's content: the marks in them are only removed.
    for (number, o) in objects.iter().filter(|(n, _)| !streams.contains_key(n)) {
        if o.dict.name(b"Subtype") != Some(b"Form") && o.dict.int(b"PatternType") != Some(1) {
            continue;
        }
        let content = o.data(&pdf, u64::MAX).ok_or_else(|| bad(&format!("the content of object {number} can't be read")))?;
        let parts = parts(&content, &HashMap::new()).ok_or_else(|| bad(&format!("the content of object {number} can't be read")))?;
        if parts.iter().any(|p| matches!(p.kind, Kind::Text { .. })) {
            let (new, _) = rewrite(&content, &parts, None).ok_or_else(|| bad("a content stream can't be read"))?;
            o.rewrite(&mut patch, &new)?;
        }
    }

    // The root, the document element and one element per type object are numbered in this order.
    let root = u32::try_from(xref.count()).map_err(|_| bad("too many objects"))?;
    let document = root + 1;
    let order = reading_order(doc, tags, places.iter().filter_map(|(index, places)| Some((*index, places.first()?.page))));
    let elements: HashMap<u32, u32> = order.iter().zip(document + 1..).map(|(index, number)| (*index, number)).collect();
    let element = |index: &u32| elements.get(index).map(|n| format!("{n} 0 R")).ok_or_else(|| bad("a type object has no element"));
    let list = |indices: &[u32]| Ok::<_, PdfError>(indices.iter().map(element).collect::<Result<Vec<_>, _>>()?.join(" "));
    let mut nums = String::new();
    for (key, indices) in parents.iter().enumerate() {
        nums.push_str(&format!("{key}[{}]", list(indices)?));
    }
    patch.add_object(
        format!("<</Type/StructTreeRoot/K {document} 0 R/ParentTree<</Nums[{nums}]>>/ParentTreeNextKey {}>>", parents.len()).into_bytes(),
    );
    patch.add_object(format!("<</Type/StructElem/S/Document/P {root} 0 R/K[{}]>>", list(&order)?).into_bytes());
    for index in &order {
        let tag = usize::try_from(*index).ok().and_then(|i| tags.get(i)).ok_or_else(|| bad("a mark names no type object"))?;
        let places = places.get(index).map(Vec::as_slice).unwrap_or_default();
        let Some(Place { page, .. }) = places.first() else { return Err(bad("a type object has no content")) };
        let kids: Vec<String> = places
            .iter()
            .map(|p| match p.form {
                Some(form) => format!("<</Type/MCR/Pg {} 0 R/Stm {form} 0 R/MCID {}>>", p.page, p.id),
                None => format!("<</Type/MCR/Pg {} 0 R/MCID {}>>", p.page, p.id),
            })
            .collect();
        let actual = tag.actual.as_deref().map(|t| format!("/ActualText{}", text_string(t))).unwrap_or_default();
        patch.add_object(format!("<</Type/StructElem/S/P/P {document} 0 R/Pg {page} 0 R/K[{}]{actual}>>", kids.join("")).into_bytes());
    }
    let catalog = xref.trailer_ref(&pdf, b"/Root").and_then(|n| objects.get(&n));
    let Some(Object { dict: Obj::Dict { start, .. }, .. }) = catalog else { return Err(bad("the written PDF has no catalog")) };
    patch.replace(start + 2, start + 2, format!("/MarkInfo<</Marked true>>/StructTreeRoot {root} 0 R").into_bytes());
    let pdf = patch.apply(&pdf, &xref)?;
    // The file still is what its standard says.
    crate::pdfx::verify(&pdf, set.standard)?;
    Ok(pdf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mark as the writer writes it, between the points `a` and `b`.
    fn written(end: bool, index: u32, a: &str, b: &str) -> String {
        let bits = (u64::from(MAGIC) << 33) | (u64::from(end) << 32) | u64::from(index);
        let segments: String = (0..BITS).rev().map(|i| format!("{} l\n", if bits >> i & 1 == 1 { b } else { a })).collect();
        format!("q\n{a} m\n{b} l\n{segments}h\nW\nn\nQ\n")
    }

    fn tagged(content: &str, forms: &[(&[u8], u32)], holding: &[u32]) -> Option<(String, Vec<u32>)> {
        let forms = forms.iter().copied().collect();
        let parts = parts(content.as_bytes(), &forms)?;
        let (new, ids) = rewrite(content.as_bytes(), &parts, Some(&holding.iter().copied().collect()))?;
        Some((String::from_utf8(new).unwrap(), ids))
    }

    #[test]
    fn a_mark_is_read_back_whatever_its_points_are_written_as() {
        for (a, b) in [("-32100 0", "-32099 1"), ("-32099.998 792.001", "-32099 791")] {
            let mark = written(true, 0x8000_0305, a, b);
            assert_eq!(read_mark(mark.as_bytes(), 0), Some((true, 0x8000_0305, mark.trim_end().len())));
        }
        // One point only, a clip that spells other bits and a clip of another shape.
        assert_eq!(read_mark(written(false, 1, "1 1", "1 1").as_bytes(), 0), None);
        let other = written(false, 1, "0 0", "1 1").replacen("1 1 l\n1 1 l\n", "1 1 l\n0 0 l\n", 1);
        assert_eq!(read_mark(other.as_bytes(), 0), None);
        assert_eq!(read_mark(b"q\n0 0 m\n9 0 l\n9 9 l\nh\nW\nn\nQ\n", 0), None);
    }

    #[test]
    fn text_is_a_paragraph_and_the_rest_an_artifact() {
        let (start, end) = (written(false, 7, "0 0", "1 1"), written(true, 7, "0 0", "1 1"));
        let content = format!("q 1 0 0 1 5 5 cm\n0 0 9 9 re f\n{start}BT (a) Tj ET\n{end}0 0 m 9 9 l S\nQ\n");
        let (new, ids) = tagged(&content, &[], &[]).unwrap();
        assert_eq!(ids, [7]);
        let words: Vec<&str> = new.split_ascii_whitespace().collect();
        assert_eq!(
            words.join(" "),
            "/Artifact BMC q 1 0 0 1 5 5 cm 0 0 9 9 re f EMC /P <</MCID 0>> BDC BT (a) Tj ET EMC /Artifact BMC 0 0 m 9 9 l S Q EMC"
        );
    }

    #[test]
    fn a_form_with_tags_and_a_layer_stay_outside_artifacts() {
        let content = "0 0 9 9 re f /x0 Do /OC /VCoc0 BDC /x1 Do EMC /OC /VCoc1 BDC /x0 Do EMC";
        let (new, ids) = tagged(content, &[(b"x0", 3), (b"x1", 4)], &[3]).unwrap();
        assert!(ids.is_empty());
        let words: Vec<&str> = new.split_ascii_whitespace().collect();
        assert_eq!(words.join(" "), "/Artifact BMC 0 0 9 9 re f EMC /x0 Do /OC /VCoc0 BDC /Artifact BMC /x1 Do EMC EMC /OC /VCoc1 BDC /x0 Do EMC");
    }

    #[test]
    fn a_text_object_that_paints_nothing_has_no_tag() {
        let content = format!("{}q Q\n{}", written(false, 0, "0 0", "1 1"), written(true, 0, "0 0", "1 1"));
        let (new, ids) = tagged(&content, &[], &[]).unwrap();
        assert!(ids.is_empty() && new.split_ascii_whitespace().eq(["q", "Q"]), "{new}");
    }

    #[test]
    fn marks_that_do_not_pair_up_and_unreadable_content_are_refused() {
        let (start, end) = (written(false, 1, "0 0", "1 1"), written(true, 1, "0 0", "1 1"));
        let other = written(true, 2, "0 0", "1 1");
        for content in [start.clone(), end.clone(), format!("{start}{other}"), format!("{start}{start}{end}"), "(open".into(), "BI ID x EI".into()] {
            assert_eq!(tagged(&content, &[], &[]), None, "{content}");
        }
    }

    #[test]
    fn threaded_frames_are_read_together_where_the_first_painted_stands() {
        let mut d = Document::new(100.0, 100.0);
        let [a, b, c, lone] = [(); 4].map(|()| d.alloc_id());
        d.text_threads = vec![vec![a, b, c]];
        let tags: Vec<Tag> = [lone, c, lone, a, b, a].map(|node| Tag { node, actual: None }).into();
        assert_eq!(reading_order(&d, &tags, (0..6).map(|i| (i, 1))), [0, 3, 4, 1, 2, 5]);
        // The part of the story on another page stays on it.
        assert_eq!(reading_order(&d, &tags, (0..5).map(|i| (i, 1 + i / 3))), [0, 1, 2, 3, 4]);
    }
}
