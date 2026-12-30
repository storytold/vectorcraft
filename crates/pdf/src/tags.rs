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
//!
//! The PDF writer makes the structure tree of the links (`crate::export`), a paragraph with a
//! `/Link` element for each link annotation, and [`finish`] adds the type objects to it. A type
//! object in a linked object, or linked itself, is a `/Span` in the element of the innermost of its
//! links. Such a link stands where the first of its type objects does, and the others follow it. A
//! link over no type stands where its object is painted. These are VectorCraft's own rules.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft::pdf::write::backend as krilla;
use craft_geom::Point;
use krilla::geom::PathBuilder;
use vectorcraft_doc::{Document, Node, NodeId};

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
    /// The first pass of a clipping group of type objects uses the tags reserved for them, by object.
    Reserved(Arc<HashMap<NodeId, u32>>),
    /// Another pass of such a group uses the same tags.
    AgainFrom(Arc<HashMap<NodeId, u32>>),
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

/// A link annotation in the structure tree.
#[derive(Debug, Default)]
pub(crate) struct LinkTag {
    /// How many type objects had been marked when the drawing of its object started: a link over no
    /// type stands before the next one.
    pub at: usize,
    /// The type objects it is over (indices of the [`Tag`]s).
    pub texts: Vec<u32>,
    /// What stands in for the link when it is over no type that paints. One over type is read by its
    /// characters, which an alternate text would replace (ISO 32000-1, 14.8.2.4.2).
    pub alternate: String,
}

/// The key that matches an object in the link search with the object the export draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Drawn {
    /// The object at this address.
    Object(usize),
    /// A member by its ID in the place that contains it.
    Copied(usize, NodeId),
}

impl Drawn {
    /// Keys `node` by its address or by its ID in `place`.
    pub fn new(node: &Node, place: Option<usize>) -> Self {
        place.map_or_else(|| Self::Object(std::ptr::from_ref(node).addr()), |place| Self::Copied(place, node.id))
    }
}

/// The places whose members are drawn as copies.
#[derive(Debug, Default)]
pub(crate) struct CopiedPlaces {
    /// The object IDs in each place.
    pub(crate) known: HashSet<(usize, NodeId)>,
    /// The root place by copy source address.
    sources: HashMap<usize, usize>,
    /// The nested place by parent place and container ID.
    within: HashMap<(usize, NodeId), usize>,
    /// The parent of each place.
    parents: Vec<Option<usize>>,
    /// The root of each place.
    roots: Vec<usize>,
}

impl CopiedPlaces {
    /// Adds or finds the root place for a copy source.
    pub fn source(&mut self, node: &Node) -> usize {
        *self.sources.entry(std::ptr::from_ref(node).addr()).or_insert_with(|| {
            let place = self.parents.len();
            self.parents.push(None);
            self.roots.push(place);
            place
        })
    }

    /// Adds or finds the place whose members are inside a copied container.
    pub fn container(&mut self, parent: usize, id: NodeId) -> usize {
        *self.within.entry((parent, id)).or_insert_with(|| {
            let place = self.parents.len();
            self.parents.push(Some(parent));
            self.roots.push(self.roots[parent]);
            place
        })
    }

    /// The root place of the copy source that contains `place`.
    pub fn root(&self, place: usize) -> usize {
        self.roots[place]
    }
}

/// What is around the art being drawn.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Around {
    /// The innermost link.
    link: Option<usize>,
    /// The art is that of a symbol, a placed document, a brush or a pattern: none of the linked
    /// objects, whatever its ids are.
    apart: bool,
    /// The place that contains the art.
    place: Option<usize>,
}

/// The links of the page being drawn, and the one that what is being drawn is in.
#[derive(Debug, Default)]
pub(crate) struct PageLinks {
    /// Each drawn object's own link.
    of: HashMap<Drawn, usize>,
    /// The innermost link around members that can be drawn without their group
    /// ([`Node::passes_knockout_through`]).
    members: HashMap<Drawn, usize>,
    places: CopiedPlaces,
    /// The first link by copy source and member ID when drawing omits the source container.
    first: HashMap<(usize, NodeId), usize>,
    tags: Vec<LinkTag>,
    /// The innermost link around each link.
    outer: Vec<Option<usize>>,
    around: Around,
}

impl PageLinks {
    /// Indexes the objects' own links in search order, then adds fallback links around members.
    pub fn new(
        objects: impl Iterator<Item = (Drawn, Option<usize>)>,
        members: HashMap<Drawn, usize>,
        places: CopiedPlaces,
        first_members: HashMap<(usize, NodeId), usize>,
    ) -> Self {
        let mut links = Self { members, places, ..Self::default() };
        for (object, outer) in objects {
            let link = links.tags.len();
            links.of.entry(object).or_insert(link);
            if let Drawn::Copied(place, id) = object {
                links.first.entry((links.places.root(place), id)).or_insert(link);
            }
            links.tags.push(LinkTag { at: usize::MAX, ..Default::default() });
            links.outer.push(outer);
        }
        for (key, link) in first_members {
            links.first.entry(key).or_insert(link);
        }
        links
    }

    fn link_for(&self, drawn: Drawn) -> Option<usize> {
        self.of.get(&drawn).or_else(|| self.members.get(&drawn)).copied()
    }

    /// Looks for a link in the current place and its parents, stopping where the object stands.
    /// Uses the first link in the source if none of those places knows the ID.
    fn copied_link(&self, place: usize, id: NodeId) -> Option<usize> {
        let first = *self.first.get(&(self.places.root(place), id))?;
        let mut next = Some(place);
        while let Some(current) = next {
            if let Some(link) = self.link_for(Drawn::Copied(current, id)) {
                return Some(link);
            }
            if self.places.known.contains(&(current, id)) {
                return None;
            }
            next = self.places.parents[current];
        }
        Some(first)
    }

    /// Opens the link for `node` after `marked` type objects, with `None` for art whose type has no
    /// tags. Returns the enclosing state for [`Self::enter`].
    pub fn open(&mut self, node: &Node, marked: Option<usize>) -> Around {
        let outer = self.around;
        let Some(marked) = marked.filter(|_| !outer.apart) else {
            return outer;
        };
        let link = if let Some(place) = outer.place {
            let link = self.copied_link(place, node.id);
            self.around.place = self.places.within.get(&(place, node.id)).copied().or(Some(place));
            link
        } else {
            let address = std::ptr::from_ref(node).addr();
            self.around.place = self.places.sources.get(&address).copied();
            self.link_for(Drawn::Object(address))
        };
        // Links apply to the object's members. Other art it draws keeps its enclosing link.
        self.around.apart = node.children().is_none();
        if let Some(link) = link {
            self.around.link = Some(link);
            // Enclosing links that have no start yet start here.
            let mut next = Some(link);
            while let Some(i) = next {
                let Some(tag) = self.tags.get_mut(i).filter(|tag| tag.at > marked) else { break };
                tag.at = marked;
                next = self.outer.get(i).copied().flatten();
            }
        }
        outer
    }

    /// What is drawn next is in `around`. Returns what was around the art drawn before it.
    pub fn enter(&mut self, around: Around) -> Around {
        std::mem::replace(&mut self.around, around)
    }

    /// The type object `index` is being drawn.
    pub fn add_text(&mut self, index: u32) {
        if let Some(tag) = self.around.link.and_then(|link| self.tags.get_mut(link)) {
            tag.texts.push(index);
        }
    }

    /// The links in the order given, once the page is drawn with `marked` type objects up to its end.
    pub fn finish(mut self, marked: usize) -> Vec<LinkTag> {
        for tag in &mut self.tags {
            tag.at = tag.at.min(marked);
        }
        self.tags
    }
}

/// Warns when a page or form exceeds the PDF 1.4 limit for tagged type.
const TOO_MUCH_TAGGED_TYPE: &str = "a page, or a group of art stored as its own form, has more than the 8,191 tagged type objects that PDF 1.4 allows: the rest of its type is written as artifacts";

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
/// hold tagged content themselves. The type past the first `most` type objects is an artifact. Also the
/// type objects by marked-content identifier, and whether there are more.
fn rewrite(content: &[u8], parts: &[Part], tag: Option<&HashSet<u32>>, most: usize) -> Option<(Vec<u8>, Vec<u32>, bool)> {
    let mut out = Vec::with_capacity(content.len() + parts.len() * 32);
    let (mut ids, mut more) = (vec![], false);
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
                if painted && tag.is_some() && ids.len() == most {
                    more = true;
                    other(&mut out, body, true);
                } else if painted && tag.is_some() {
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
    Some((out, ids, more))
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

/// What stands in the document element of the structure tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Item {
    /// A type object, by its index in the [`Tag`]s.
    Text(u32),
    /// A link, by its index in the [`LinkTag`]s.
    Link(usize),
}

/// The type objects in `places` and the links over none of them, each with the page of a type
/// object, in paint order.
fn painted(places: &BTreeMap<u32, Vec<Place>>, links: &[LinkTag]) -> Vec<(Item, u32)> {
    // A link stands before the type object marked after it.
    let texts = places.iter().filter_map(|(index, p)| Some(((usize::try_from(*index).ok()?, true), Item::Text(*index), p.first()?.page)));
    let alone = links.iter().enumerate().filter(|(_, l)| !l.texts.iter().any(|t| places.contains_key(t)));
    let mut all: Vec<((usize, bool), Item, u32)> = texts.chain(alone.map(|(i, l)| ((l.at, false), Item::Link(i), 0))).collect();
    all.sort_by_key(|(at, ..)| *at);
    all.into_iter().map(|(_, item, page)| (item, page)).collect()
}

/// The items `painted` (with the page of each, in paint order) in reading order: page by page, the
/// frames a page holds of a threaded story together, where the first of them painted stands.
fn reading_order(doc: &Document, tags: &[Tag], painted: impl IntoIterator<Item = (Item, u32)>) -> Vec<Item> {
    let frames: HashMap<NodeId, (usize, usize)> =
        doc.text_threads.iter().enumerate().flat_map(|(thread, frames)| frames.iter().enumerate().map(move |(at, f)| (*f, (thread, at)))).collect();
    let mut groups: Vec<Vec<(usize, Item)>> = vec![];
    // The group of each thread on a page, and of each repeat of it there (the copies in other
    // instances of a symbol).
    let mut group_of: HashMap<(u32, usize, usize), usize> = HashMap::new();
    let mut seen: HashMap<(u32, NodeId), usize> = HashMap::new();
    for (item, page) in painted {
        let node = match item {
            Item::Text(index) => usize::try_from(index).ok().and_then(|i| tags.get(i)).map(|t| t.node),
            Item::Link(_) => None,
        };
        let Some((node, (thread, at))) = node.and_then(|n| Some((n, *frames.get(&n)?))) else {
            groups.push(vec![(0, item)]);
            continue;
        };
        let repeat = seen.entry((page, node)).or_default();
        let group = *group_of.entry((page, thread, *repeat)).or_insert(groups.len());
        *repeat += 1;
        match groups.get_mut(group) {
            Some(frames) => frames.push((at, item)),
            None => groups.push(vec![(at, item)]),
        }
    }
    for g in &mut groups {
        g.sort_unstable();
    }
    groups.into_iter().flatten().map(|(_, item)| item).collect()
}

/// `order` with the type objects that `links` are over taken out: each such link stands where the
/// first of its type objects did. Also the type objects of each link, in order.
fn put_in_links(order: Vec<Item>, links: &[LinkTag]) -> (Vec<Item>, Vec<Vec<u32>>) {
    let link_of: HashMap<u32, usize> = links.iter().enumerate().flat_map(|(i, l)| l.texts.iter().map(move |t| (*t, i))).collect();
    let mut held = vec![vec![]; links.len()];
    let mut out = Vec::with_capacity(order.len());
    for item in order {
        let Item::Text(index) = item else {
            out.push(item);
            continue;
        };
        let Some((link, texts)) = link_of.get(&index).and_then(|&link| Some((link, held.get_mut(link)?))) else {
            out.push(item);
            continue;
        };
        if texts.is_empty() {
            out.push(Item::Link(link));
        }
        texts.push(index);
    }
    (out, held)
}

/// The object number and the dictionary that `o` refers to.
fn referred<'o, 'p>(objects: &'o HashMap<u32, Object<'p>>, o: &Obj<'_>) -> Option<(u32, &'o Obj<'p>)> {
    match o {
        Obj::Ref(n, _) => Some((*n, &objects.get(n)?.dict)),
        _ => None,
    }
}

/// A lexer that reads on after `key` in the dictionary `dict`.
fn after_key<'p>(pdf: &'p [u8], dict: &Obj<'_>, key: &[u8]) -> Option<Lexer<'p>> {
    let Obj::Dict { start, .. } = dict else { return None };
    let mut lx = Lexer::at(pdf, start + 2);
    loop {
        let (Tok::Name(k), ..) = lx.next()? else { return None };
        if k == key {
            return Some(lx);
        }
        lx.object(0)?;
    }
}

/// Where the value at `key` of the dictionary `dict` starts, right after the key, and ends.
fn value_at(pdf: &[u8], dict: &Obj<'_>, key: &[u8]) -> Option<(usize, usize)> {
    let mut lx = after_key(pdf, dict, key)?;
    let start = lx.pos();
    lx.object(0)?;
    Some((start, lx.pos()))
}

/// Where the items of the array at `key` of the dictionary `dict` start and end.
fn array_items(pdf: &[u8], dict: &Obj<'_>, key: &[u8]) -> Option<(usize, usize)> {
    let mut lx = after_key(pdf, dict, key)?;
    let (Tok::ArrayOpen, _, start) = lx.next()? else { return None };
    let mut depth = 0usize;
    loop {
        match lx.next()? {
            (Tok::ArrayClose, end, _) if depth == 0 => return Some((start, end)),
            (Tok::ArrayOpen | Tok::DictOpen, ..) => depth += 1,
            (Tok::ArrayClose | Tok::DictClose, ..) => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
}

/// The structure tree the PDF writer made of the file's links: a document element with a paragraph
/// for each, which holds its `/Link` element.
struct LinkTree {
    /// Where the parent tree's dictionary starts and ends, and the items of its `/Nums`.
    parent_tree: (usize, usize),
    nums: Vec<u8>,
    /// The first key free in the parent tree, and where the tree root gives it.
    next_key: usize,
    next_key_at: (usize, usize),
    document: u32,
    /// Where the document element's kids start and end.
    kids: (usize, usize),
    links: Vec<LinkElement>,
}

struct LinkElement {
    paragraph: u32,
    /// Where the paragraph names its parent.
    parent: (usize, usize),
    link: u32,
    /// Where the entries of the `/Link` element and its kids start.
    entries: usize,
    kids: usize,
}

impl LinkTree {
    /// The tree the file's `catalog` names, with an element for each of `links` in this order.
    fn read(pdf: &[u8], objects: &HashMap<u32, Object<'_>>, catalog: &Obj<'_>, links: &[LinkTag]) -> Option<Self> {
        let kids = |element: &Obj<'_>| match element.get(b"K")? {
            Obj::Array(kids) => Some(kids.iter().map(|k| referred(objects, k)).collect::<Vec<_>>()),
            _ => None,
        };
        let (_, root) = referred(objects, catalog.get(b"StructTreeRoot")?)?;
        let Obj::Int { value, start, end } = root.get(b"ParentTreeNextKey")? else { return None };
        let (document, element) = (*kids(root)?.first()?)?;
        let link = |paragraph: Option<(u32, &Obj<'_>)>| {
            let (paragraph, element) = paragraph?;
            let parent = value_at(pdf, element, b"P")?;
            let (link, element) = (*kids(element)?.first()?)?;
            let Obj::Dict { start, .. } = element else { return None };
            Some(LinkElement { paragraph, parent, link, entries: start + 2, kids: array_items(pdf, element, b"K")?.0 })
        };
        let parent_tree = root.get(b"ParentTree")?;
        let Obj::Dict { start: tree_start, end: tree_end, .. } = parent_tree else { return None };
        let nums = array_items(pdf, parent_tree, b"Nums")?;
        let elements = kids(element)?.into_iter().map(link).collect::<Option<Vec<_>>>()?;
        (elements.len() == links.len()).then_some(Self {
            parent_tree: (*tree_start, *tree_end),
            nums: pdf.get(nums.0..nums.1)?.to_vec(),
            next_key: usize::try_from(*value).ok()?,
            next_key_at: (*start, *end),
            document,
            kids: array_items(pdf, element, b"K")?,
            links: elements,
        })
    }
}

/// What the structure tree names.
struct Content<'a> {
    tags: &'a [Tag],
    links: &'a [LinkTag],
    /// Where the marked content of each type object that paints is, by its index in `tags`.
    places: BTreeMap<u32, Vec<Place>>,
    /// The type objects of each page or form that holds some, by marked-content identifier.
    parents: Vec<Vec<u32>>,
}

/// The structure element of the type object `index` of `content`, of `role` in the element `parent`.
fn text_element(content: &Content, index: u32, (role, parent): (&str, u32)) -> Result<Vec<u8>, PdfError> {
    let tag = usize::try_from(index).ok().and_then(|i| content.tags.get(i)).ok_or_else(|| bad("a mark names no type object"))?;
    let places = content.places.get(&index).map(Vec::as_slice).unwrap_or_default();
    let Some(Place { page, .. }) = places.first() else { return Err(bad("a type object has no content")) };
    let kids: Vec<String> = places
        .iter()
        .map(|p| match p.form {
            Some(form) => format!("<</Type/MCR/Pg {} 0 R/Stm {form} 0 R/MCID {}>>", p.page, p.id),
            None => format!("<</Type/MCR/Pg {} 0 R/MCID {}>>", p.page, p.id),
        })
        .collect();
    let actual = tag.actual.as_deref().map(|t| format!("/ActualText{}", text_string(t))).unwrap_or_default();
    Ok(format!("<</Type/StructElem/S/{role}/P {parent} 0 R/Pg {page} 0 R/K[{}]{actual}>>", kids.join("")).into_bytes())
}

/// The most items in an array of a PDF 1.4 file (PDF Reference 1.4, Appendix C). A structure element with
/// more kids holds them in groups, in a file of any version.
const MAX_KIDS: usize = 8_191;

/// The elements that hold the kids of another one in its place when it has too many: how many there are,
/// 0 when it holds its kids itself, and the object number of the first.
#[derive(Clone, Copy, Default)]
struct Groups {
    count: u32,
    first: u32,
}

impl Groups {
    /// The groups of `kids` kids, numbered from `next` on, for an element that has room for `most`.
    /// Moves `next` past them.
    fn of(kids: usize, most: usize, next: &mut u32) -> Self {
        let count = if kids <= most { 0 } else { u32::try_from(kids.div_ceil(MAX_KIDS)).unwrap_or(u32::MAX) };
        let first = *next;
        *next = next.saturating_add(count);
        Self { count, first }
    }

    /// The parent of the kid at `at` of element `whole`.
    fn parent(self, whole: u32, at: usize) -> u32 {
        if self.count == 0 { whole } else { self.first.saturating_add(u32::try_from(at / MAX_KIDS).unwrap_or(u32::MAX)) }
    }

    /// What the element lists as its kids, for the kids `numbers`: the groups when there are some.
    fn list(self, numbers: &[u32]) -> String {
        if self.count == 0 { refer(numbers) } else { refer(&(self.first..self.first.saturating_add(self.count)).collect::<Vec<_>>()) }
    }

    /// Adds the groups that hold the kids `numbers` of element `whole` to `patch`, as elements of `role`.
    fn write(self, patch: &mut Patch, numbers: &[u32], (role, whole): (&str, u32)) {
        if self.count == 0 {
            return;
        }
        for kids in numbers.chunks(MAX_KIDS) {
            patch.add_object(format!("<</Type/StructElem/S/{role}/P {whole} 0 R/K[{}]>>", refer(kids)).into_bytes());
        }
    }
}

/// References to the objects `numbers`.
fn refer(numbers: &[u32]) -> String {
    numbers.iter().map(|n| format!("{n} 0 R")).collect::<Vec<_>>().join(" ")
}

/// Write the structure tree of `content` to `patch`, or add the type objects to `tree`, the one the
/// file has for its links. New objects are numbered from `first` on. Returns the number of the tree
/// root when it is new.
fn write_tree(patch: &mut Patch, first: u32, doc: &Document, content: &Content, tree: Option<&LinkTree>) -> Result<Option<u32>, PdfError> {
    let order = reading_order(doc, content.tags, painted(&content.places, content.links));
    let (order, held) = put_in_links(order, content.links);
    // A new root and a new document element, the groups of the document element's kids and of each
    // link's, one element per type object and the nodes of the parent tree are numbered in this order.
    let (document, mut next) = tree.map_or((first + 1, first + 2), |t| (t.document, first));
    let divisions = Groups::of(order.len(), MAX_KIDS, &mut next);
    // A link also holds the reference to its annotation.
    let spans: Vec<Groups> = held.iter().map(|texts| Groups::of(texts.len(), MAX_KIDS - 1, &mut next)).collect();
    // Each type object, and the role and the parent of its element.
    let mut texts: Vec<(u32, (&str, u32))> = vec![];
    for (at, item) in order.iter().enumerate() {
        let parent = divisions.parent(document, at);
        match item {
            Item::Text(index) => texts.push((*index, ("P", parent))),
            Item::Link(link) => {
                let element = tree.and_then(|t| t.links.get(*link)).ok_or_else(|| bad("a link has no element"))?;
                if parent != document {
                    patch.replace(element.parent.0, element.parent.1, format!(" {parent} 0 R").into_bytes());
                }
                let groups = spans.get(*link).copied().unwrap_or_default();
                let inside = held.get(*link).into_iter().flatten().enumerate();
                texts.extend(inside.map(|(at, index)| (*index, ("Span", groups.parent(element.link, at)))));
            }
        }
    }
    let elements: HashMap<u32, u32> = texts.iter().zip(next..).map(|((index, _), number)| (*index, number)).collect();
    let number = |index: &u32| elements.get(index).copied().ok_or_else(|| bad("a type object has no element"));
    let numbers = |indices: &[u32]| indices.iter().map(number).collect::<Result<Vec<_>, _>>();
    let kid = |item: &Item| match item {
        Item::Text(index) => number(index),
        Item::Link(link) => tree.and_then(|t| t.links.get(*link)).map(|l| l.paragraph).ok_or_else(|| bad("a link has no element")),
    };
    let kids = order.iter().map(kid).collect::<Result<Vec<_>, _>>()?;
    let first_key = tree.map_or(0, |t| t.next_key);
    let next_key = first_key + content.parents.len();
    let mut nums: Vec<String> = Vec::with_capacity(content.parents.len());
    for (key, indices) in (first_key..).zip(&content.parents) {
        nums.push(format!("{key}[{}]", refer(&numbers(indices)?)));
    }
    let links = tree.map(|t| (String::from_utf8_lossy(&t.nums), t.next_key));
    let first_node = next.saturating_add(u32::try_from(texts.len()).unwrap_or(u32::MAX));
    let (parents, nodes) = parent_tree(first_node, links.as_ref().map(|(links, keys)| (&**links, *keys)), &nums);
    if let Some(t) = tree {
        patch.replace(t.parent_tree.0, t.parent_tree.1, format!("<<{parents}>>").into_bytes());
        patch.replace(t.next_key_at.0, t.next_key_at.1, next_key.to_string().into_bytes());
        patch.replace(t.kids.0, t.kids.1, divisions.list(&kids).into_bytes());
        divisions.write(patch, &kids, ("Div", document));
        for (((link, texts), groups), tag) in t.links.iter().zip(&held).zip(spans).zip(content.links) {
            if texts.is_empty() {
                patch.replace(link.entries, link.entries, format!("/Alt{}", text_string(&tag.alternate)).into_bytes());
            } else {
                let kids = numbers(texts)?;
                patch.replace(link.kids, link.kids, format!("{} ", groups.list(&kids)).into_bytes());
                groups.write(patch, &kids, ("Span", link.link));
            }
        }
    } else {
        patch.add_object(format!("<</Type/StructTreeRoot/K {document} 0 R/ParentTree<<{parents}>>/ParentTreeNextKey {next_key}>>").into_bytes());
        patch.add_object(format!("<</Type/StructElem/S/Document/P {first} 0 R/K[{}]>>", divisions.list(&kids)).into_bytes());
        divisions.write(patch, &kids, ("Div", document));
    }
    for (index, place) in texts {
        patch.add_object(text_element(content, index, place)?);
    }
    for node in nodes {
        patch.add_object(node.into_bytes());
    }
    Ok(tree.is_none().then_some(first))
}

/// The most keys in one node of a parent tree: each is two items of an array ([`MAX_KIDS`]).
const MAX_NODE_KEYS: usize = 4_095;

/// The entries of a parent tree's dictionary, for the entries `nums` of its last keys. `links` is what
/// its array has for the links, and how many keys that is. With too many keys for one array, the tree has
/// nodes (ISO 32000-1, 7.9.7): these are given too, as objects to number from `first` on.
fn parent_tree(first: u32, links: Option<(&str, usize)>, nums: &[String]) -> (String, Vec<String>) {
    let (links, next_key) = links.unwrap_or_default();
    if next_key + nums.len() <= MAX_NODE_KEYS {
        let space = if links.is_empty() { "" } else { " " };
        return (format!("/Nums[{links}{space}{}]", nums.concat()), vec![]);
    }
    let node = |first: usize, keys: usize, nums: &str| format!("<</Limits[{first} {}]/Nums[{nums}]>>", (first + keys).saturating_sub(1));
    let own = (next_key > 0).then(|| node(0, next_key, links));
    let added = nums.chunks(MAX_NODE_KEYS).zip((next_key..).step_by(MAX_NODE_KEYS)).map(|(nums, first)| node(first, nums.len(), &nums.concat()));
    let nodes: Vec<String> = own.into_iter().chain(added).collect();
    let numbers: Vec<u32> = nodes.iter().zip(first..).map(|(_, number)| number).collect();
    (format!("/Kids[{}]", refer(&numbers)), nodes)
}

/// Tag `pdf` (as [`crate::export`] writes `doc` with `set`, its type objects between the marks of
/// `tags`, with the structure tree of `links` when there are some): a structure tree of one element
/// per type object that paints, a `/P` or a `/Span` in its link, and everything else an artifact. A page
/// or form of a PDF 1.4 file has at most [`MAX_KIDS`] of them, with a warning in `warnings` for the rest:
/// the parent tree has one array for each page and form.
pub(crate) fn finish(
    pdf: Vec<u8>,
    doc: &Document,
    set: &PdfSettings,
    (tags, links): (&[Tag], &[LinkTag]),
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, PdfError> {
    let most = if set.compatibility == crate::Compatibility::Pdf14 { MAX_KIDS } else { usize::MAX };
    let xref = Xref::read(&pdf).ok_or_else(|| bad("the written PDF has no cross-reference table"))?;
    let objects = objects(&pdf, &xref);
    let catalog = xref.trailer_ref(&pdf, b"/Root").and_then(|n| objects.get(&n)).ok_or_else(|| bad("the written PDF has no catalog"))?;
    let tree = if links.is_empty() {
        None
    } else {
        Some(LinkTree::read(&pdf, &objects, &catalog.dict, links).ok_or_else(|| bad("the structure tree of the links can't be read"))?)
    };
    let first_key = tree.as_ref().map_or(0, |t| t.next_key);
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
        let (new, ids, more) = rewrite(&content, &stream.parts, tag, most).ok_or_else(|| bad("a content stream can't be read"))?;
        if more && !warnings.iter().any(|w| w == TOO_MUCH_TAGGED_TYPE) {
            warnings.push(TOO_MUCH_TAGGED_TYPE.into());
        }
        o.rewrite(&mut patch, &new)?;
        if ids.is_empty() {
            continue;
        }
        let Obj::Dict { start, .. } = holder.dict else { return Err(bad("a page has no dictionary")) };
        patch.replace(start + 2, start + 2, format!("/StructParents {}", first_key + parents.len()).into_bytes());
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
            let (new, ..) = rewrite(&content, &parts, None, most).ok_or_else(|| bad("a content stream can't be read"))?;
            o.rewrite(&mut patch, &new)?;
        }
    }

    let first = u32::try_from(xref.count()).map_err(|_| bad("too many objects"))?;
    if let Some(root) = write_tree(&mut patch, first, doc, &Content { tags, links, places, parents }, tree.as_ref())? {
        let Obj::Dict { start, .. } = catalog.dict else { return Err(bad("the written PDF has no catalog")) };
        patch.replace(start + 2, start + 2, format!("/MarkInfo<</Marked true>>/StructTreeRoot {root} 0 R").into_bytes());
    }
    let pdf = patch.apply(&pdf, &xref)?;
    // The file still is what its standard says.
    crate::pdfx::verify(&pdf, set.standard)?;
    Ok(pdf)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::NodeKind;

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
        let (new, ids, _) = rewrite(content.as_bytes(), &parts, Some(&holding.iter().copied().collect()), usize::MAX)?;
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

    /// Type past what the array of a page holds is an artifact.
    #[test]
    fn type_past_the_most_on_a_page_is_an_artifact() {
        let content: String =
            [7, 8, 9].map(|i| format!("{}BT (a) Tj ET\n{}", written(false, i, "0 0", "1 1"), written(true, i, "0 0", "1 1"))).concat();
        let parts = parts(content.as_bytes(), &HashMap::new()).unwrap();
        let cut = |most: usize| {
            let (new, ids, more) = rewrite(content.as_bytes(), &parts, Some(&HashSet::new()), most).unwrap();
            let words = String::from_utf8(new).unwrap().split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            (words, ids, more)
        };
        let paragraph = |id: usize| format!("/P <</MCID {id}>> BDC BT (a) Tj ET EMC");
        let two = format!("{} {}", paragraph(0), paragraph(1));
        assert_eq!(cut(3), (format!("{two} {}", paragraph(2)), vec![7, 8, 9], false));
        assert_eq!(cut(2), (format!("{two} /Artifact BMC BT (a) Tj ET EMC"), vec![7, 8], true));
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
        let text = |i| (Item::Text(i), 1);
        assert_eq!(reading_order(&d, &tags, (0..6).map(text)), [0, 3, 4, 1, 2, 5].map(Item::Text));
        // The part of the story on another page stays on it.
        assert_eq!(reading_order(&d, &tags, (0..5).map(|i| (Item::Text(i), 1 + i / 3))), [0, 1, 2, 3, 4].map(Item::Text));
        // A link over no type stands where it is painted, between the frames of the story.
        let painted = [text(0), text(1), (Item::Link(0), 0), text(2), text(3)];
        assert_eq!(reading_order(&d, &tags, painted), [Item::Text(0), Item::Text(3), Item::Text(1), Item::Link(0), Item::Text(2)]);
    }

    #[test]
    fn links_stand_where_they_are_painted_or_where_their_first_type_does() {
        let link = |at, texts: &[u32]| LinkTag { at, texts: texts.to_vec(), alternate: String::new() };
        let places = |indices: &[u32]| indices.iter().map(|i| (*i, vec![Place { page: 9, form: None, id: 0 }])).collect::<BTreeMap<_, _>>();
        // The type object 2 draws nothing: the link over it stands by itself.
        let links = [link(0, &[]), link(1, &[1, 3]), link(2, &[2]), link(5, &[])];
        let items: Vec<Item> = painted(&places(&[0, 1, 3, 4]), &links).into_iter().map(|(item, _)| item).collect();
        assert_eq!(items, [Item::Link(0), Item::Text(0), Item::Text(1), Item::Link(2), Item::Text(3), Item::Text(4), Item::Link(3)]);
        let (order, held) = put_in_links(items, &links);
        assert_eq!(order, [Item::Link(0), Item::Text(0), Item::Link(1), Item::Link(2), Item::Text(4), Item::Link(3)]);
        assert_eq!(held, [vec![], vec![1, 3], vec![], vec![]]);
    }

    #[test]
    fn type_goes_to_the_innermost_link_around_it() {
        let group = |id| Node::group(NodeId(id), vec![]);
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY });
        let (around, within, plain) = (group(1), group(2), group(4));
        let objects = [(Drawn::new(&around, None), None), (Drawn::new(&within, None), Some(0))];
        let mut links = PageLinks::new(objects.into_iter(), HashMap::new(), CopiedPlaces::default(), HashMap::new());
        // The mask draws the inner object before the page draws it.
        let outside = links.open(&within, None);
        links.enter(outside);
        let page = links.open(&around, Some(4));
        links.add_text(4);
        // The page and a symbol both draw the inner object.
        for (own, index) in [(true, 5), (false, 6)] {
            let outside = links.open(if own { &plain } else { &instance }, Some(5));
            let before = links.open(&within, Some(5));
            links.add_text(index);
            links.enter(before);
            links.enter(outside);
        }
        links.enter(page);
        links.add_text(7);
        let links: Vec<(usize, Vec<u32>)> = links.finish(8).into_iter().map(|l| (l.at, l.texts)).collect();
        assert_eq!(links, [(4, vec![4, 6]), (5, vec![5])]);
    }

    #[test]
    fn objects_with_one_id_have_links_of_their_own() {
        let group = |id| Node::group(NodeId(id), vec![]);
        // Two objects of the page with the id 2, and one in each of two live objects.
        let (first, second, member) = (group(2), group(2), group(2));
        let intertwine = |id, children| Node::new(NodeId(id), NodeKind::Intertwine { children });
        let instances = [8, 9, 11].map(|id| Node::group(NodeId(id), vec![std::sync::Arc::new(member.clone())]));
        let live = [
            intertwine(5, vec![std::sync::Arc::new(member.clone())]),
            intertwine(6, vec![std::sync::Arc::new(member.clone())]),
            intertwine(10, instances.iter().cloned().map(std::sync::Arc::new).collect()),
        ];
        let mut places = CopiedPlaces::default();
        let [left, right, shared] = live.each_ref().map(|n| places.source(n));
        let [first_instance, second_instance, third_instance] = instances.each_ref().map(|n| {
            places.known.insert((shared, n.id));
            places.container(shared, n.id)
        });
        places.known.extend([left, right, first_instance, second_instance, third_instance].map(|place| (place, member.id)));
        places.container(second_instance, member.id);
        let objects = [
            (Drawn::new(&first, None), None),
            (Drawn::new(&second, None), None),
            (Drawn::Copied(left, member.id), None),
            (Drawn::Copied(right, member.id), None),
            (Drawn::Copied(first_instance, member.id), None),
            (Drawn::Copied(second_instance, member.id), None),
        ];
        let mut links = PageLinks::new(objects.into_iter(), HashMap::new(), places, HashMap::new());
        for (index, n) in [(0, &first), (1, &second)] {
            let outside = links.open(n, Some(0));
            links.add_text(index);
            links.enter(outside);
        }
        // A live object draws copies of its members, in groups of its own.
        for (index, n) in [(2, &live[0]), (3, &live[1])] {
            let outside = links.open(n, Some(0));
            links.open(&group(7), Some(0));
            links.open(&group(2), Some(0));
            links.add_text(index);
            links.enter(outside);
        }
        let outside = links.open(&live[2], Some(4));
        let live_only = links.open(&instances[1].clone(), Some(4));
        let second_instance = links.enter(live_only);
        links.open(&instances[0].clone(), Some(4));
        links.open(&member.clone(), Some(4));
        links.add_text(4);
        // The saved instance supplies the link through an added group and a group with the member's ID.
        links.enter(second_instance);
        links.open(&group(7), Some(5));
        links.open(&group(2), Some(5));
        links.open(&member.clone(), Some(5));
        links.add_text(5);
        links.enter(live_only);
        // Drawing without the instance group uses the first link.
        links.open(&member.clone(), Some(6));
        links.add_text(6);
        links.enter(live_only);
        // The third instance has no link for its member.
        links.open(&instances[2].clone(), Some(7));
        links.open(&member.clone(), Some(7));
        links.add_text(7);
        links.enter(outside);
        let texts: Vec<Vec<u32>> = links.finish(8).into_iter().map(|l| l.texts).collect();
        assert_eq!(texts, [vec![0], vec![1], vec![2], vec![3], vec![4, 6], vec![5]]);
    }

    #[test]
    fn the_items_of_an_array_are_found_by_key() {
        let pdf = b"<</A[1 2]/K [<</K[3]>> [4] 5 0 R]/Z 1>>";
        let dict = Lexer::at(pdf, 0).object(0).unwrap();
        let items = |key: &[u8]| array_items(pdf, &dict, key).map(|(start, end)| &pdf[start..end]);
        assert_eq!(items(b"K"), Some(&b"<</K[3]>> [4] 5 0 R"[..]));
        assert_eq!((items(b"Z"), items(b"X")), (None, None));
    }

    /// A file of `objects`, numbered from 1; the first is its catalog.
    fn file(objects: &[&str]) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut entries = String::from("0000000000 65535 f\r\n");
        for (i, object) in objects.iter().enumerate() {
            entries.push_str(&format!("{:010} 00000 n\r\n", pdf.len()));
            pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
        }
        let (at, size) = (pdf.len(), objects.len() + 1);
        pdf.extend(format!("xref\n0 {size}\n{entries}trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF").bytes());
        pdf
    }

    /// Two pages with 8,192 type objects each. PDF 1.4 has room for one less on a page, and one warning tells of
    /// both pages.
    #[test]
    fn only_a_pdf_14_file_limits_the_tagged_type_on_a_page() {
        let mut doc = Document::new(100.0, 100.0);
        let node = doc.alloc_id();
        let on_page = 8_192;
        let tags: Vec<Tag> = (0..2 * on_page).map(|_| Tag { node, actual: None }).collect();
        let content = |first: u32| {
            let marked = |i: u32| format!("{}BT (a) Tj ET\n{}", written(false, i, "0 0", "1 1"), written(true, i, "0 0", "1 1"));
            let content: String = (first..first + on_page).map(marked).collect();
            format!("<</Length {}>>\nstream\n{content}\nendstream", content.len())
        };
        let pdf = file(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>",
            "<</Type/Page/Parent 2 0 R/Contents 5 0 R>>",
            "<</Type/Page/Parent 2 0 R/Contents 6 0 R>>",
            &content(0),
            &content(on_page),
        ]);
        let cases = [(crate::Compatibility::Pdf14, 8_191, vec![TOO_MUCH_TAGGED_TYPE.to_string()]), (crate::Compatibility::Pdf17, 8_192, vec![])];
        for (compatibility, paragraphs, expected) in cases {
            let set = PdfSettings { compatibility, ..Default::default() };
            let mut warnings = vec![];
            let tagged = finish(pdf.clone(), &doc, &set, (&tags, &[]), &mut warnings).unwrap();
            let objects = objects(&tagged, &Xref::read(&tagged).unwrap());
            let found = [5, 6].map(|page| {
                let content = String::from_utf8(objects[&page].data(&tagged, u64::MAX).unwrap()).unwrap();
                (content.matches("/P <</MCID").count(), content.matches("/Artifact BMC").count())
            });
            assert_eq!(found, [(paragraphs, 8_192 - paragraphs); 2], "{compatibility:?}");
            assert_eq!(warnings, expected, "{compatibility:?}");
        }
    }

    /// The roles of the elements in element `number`, down to the type, with how many times each repeats in
    /// a row. Every element names its parent, and no array of the element is too long for PDF 1.4.
    fn roles(objects: &HashMap<u32, Object<'_>>, number: u32) -> Vec<(String, usize)> {
        let element = &objects[&number].dict;
        let Some(Obj::Array(kids)) = element.get(b"K") else { panic!("no kids") };
        assert!(kids.len() <= 8_191, "{} kids", kids.len());
        let mut found: Vec<(String, usize)> = vec![];
        for kid in kids {
            let Obj::Ref(kid, _) = kid else { continue };
            let dict = &objects[kid].dict;
            assert!(matches!(dict.get(b"P"), Some(Obj::Ref(parent, _)) if *parent == number), "element {kid}");
            let role = String::from_utf8_lossy(dict.name(b"S").unwrap()).into_owned();
            let inside = roles(objects, *kid);
            let shown = if inside.is_empty() { role } else { format!("{role}{inside:?}") };
            match found.last_mut() {
                Some((last, count)) if *last == shown => *count += 1,
                _ => found.push((shown, 1)),
            }
        }
        found
    }

    /// The keys of a parent tree in order, from its array or its nodes.
    fn keys(objects: &HashMap<u32, Object<'_>>, tree: &Obj<'_>) -> Vec<i64> {
        let of = |node: &Obj<'_>| {
            let Some(Obj::Array(nums)) = node.get(b"Nums") else { panic!("no entries") };
            assert!(nums.len() <= 8_191, "{} items", nums.len());
            nums.iter().step_by(2).map(|key| if let Obj::Int { value, .. } = key { *value } else { panic!("{key:?}") }).collect::<Vec<_>>()
        };
        match tree.get(b"Kids") {
            Some(Obj::Array(nodes)) => nodes.iter().flat_map(|node| of(referred(objects, node).unwrap().1)).collect(),
            _ => of(tree),
        }
    }

    /// `count` type objects, two on each page, and the pages.
    fn many(count: u32) -> (BTreeMap<u32, Vec<Place>>, Vec<Vec<u32>>) {
        let places = (0..count).map(|i| (i, vec![Place { page: 9, form: None, id: usize::from(i % 2 == 1) }])).collect();
        (places, (0..count).step_by(2).map(|i| (i..count.min(i + 2)).collect()).collect())
    }

    #[test]
    fn a_long_document_has_no_array_too_long_for_pdf_14() {
        let mut doc = Document::new(100.0, 100.0);
        let node = doc.alloc_id();
        let paragraphs = |count: usize| (String::from("P"), count);
        let cases = [
            (3, vec![paragraphs(3)]),
            (8_191, vec![paragraphs(8_191)]),
            (8_193, vec![(format!("Div{:?}", [paragraphs(8_191)]), 1), (format!("Div{:?}", [paragraphs(2)]), 1)]),
        ];
        for (count, expected) in cases {
            let pdf = file(&["<</Type/Catalog>>"]);
            let xref = Xref::read(&pdf).unwrap();
            let mut patch = Patch::new(&xref);
            let tags: Vec<Tag> = (0..count).map(|_| Tag { node, actual: None }).collect();
            let (places, parents) = many(count);
            let pages = i64::try_from(parents.len()).unwrap();
            let content = Content { tags: &tags, links: &[], places, parents };
            let root = write_tree(&mut patch, 2, &doc, &content, None).unwrap().unwrap();
            let pdf = patch.apply(&pdf, &xref).unwrap();
            let objects = objects(&pdf, &Xref::read(&pdf).unwrap());
            let root = &objects[&root].dict;
            let (document, _) = referred(&objects, root.get(b"K").unwrap()).unwrap();
            assert_eq!(roles(&objects, document), expected, "{count} type objects");
            assert_eq!(keys(&objects, root.get(b"ParentTree").unwrap()), (0..pages).collect::<Vec<_>>(), "{count} type objects");
        }
    }

    /// The type of a link stands in groups in it, and the link's paragraph in the group it is moved to.
    #[test]
    fn links_in_a_long_document_have_no_array_too_long_for_pdf_14() {
        let mut doc = Document::new(100.0, 100.0);
        let node = doc.alloc_id();
        let (spans, paragraphs) = ((String::from("Span"), 8_191), (String::from("P"), 8_190));
        let long = format!("Span{:?}", [spans]);
        let short = format!("Span{:?}", [(String::from("Span"), 1)]);
        let link = |inside: &[(String, usize)]| format!("P{:?}", [(format!("Link{inside:?}"), 1)]);
        // 8,192 type objects in the first link, 8,190 beside it, and a link over no type after them.
        let expected = [
            (format!("Div{:?}", [(link(&[(long, 1), (short, 1)]), 1), paragraphs]), 1),
            (format!("Div{:?}", [(format!("P{:?}", [(String::from("Link"), 1)]), 1)]), 1),
        ];
        let pdf = file(&[
            "<</Type/Catalog/StructTreeRoot 2 0 R>>",
            "<</Type/StructTreeRoot/K[3 0 R]/ParentTree<</Nums[0 5 0 R 1 7 0 R]>>/ParentTreeNextKey 2>>",
            "<</Type/StructElem/S/Document/P 2 0 R/K[4 0 R 6 0 R]>>",
            "<</Type/StructElem/S/P/P 3 0 R/K[5 0 R]>>",
            "<</Type/StructElem/S/Link/P 4 0 R/K[<</Type/OBJR/Obj 8 0 R>>]>>",
            "<</Type/StructElem/S/P/P 3 0 R/K[7 0 R]>>",
            "<</Type/StructElem/S/Link/P 6 0 R/K[<</Type/OBJR/Obj 8 0 R>>]>>",
            "<</Type/Annot>>",
        ]);
        let xref = Xref::read(&pdf).unwrap();
        let read = objects(&pdf, &xref);
        let count = 8_192 + 8_190;
        let links = [LinkTag { texts: (0..8_192).collect(), ..LinkTag::default() }, LinkTag { at: 100_000, ..LinkTag::default() }];
        let tree = LinkTree::read(&pdf, &read, &read[&1].dict, &links).unwrap();
        let mut patch = Patch::new(&xref);
        let tags: Vec<Tag> = (0..count).map(|_| Tag { node, actual: None }).collect();
        let (places, parents) = many(count);
        let pages = i64::try_from(parents.len()).unwrap();
        let content = Content { tags: &tags, links: &links, places, parents };
        assert_eq!(write_tree(&mut patch, 9, &doc, &content, Some(&tree)).unwrap(), None);
        let pdf = patch.apply(&pdf, &xref).unwrap();
        let written = objects(&pdf, &Xref::read(&pdf).unwrap());
        assert_eq!(roles(&written, 3), expected);
        assert_eq!(keys(&written, written[&2].dict.get(b"ParentTree").unwrap()), (0..pages + 2).collect::<Vec<_>>());
    }
}
