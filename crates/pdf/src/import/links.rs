//! The web links of a PDF's pages (ISO 32000-1 §12.5.6.5 Link Annotations, with a URI action,
//! §12.6.4.7) as the URLs of objects (Window › Attributes), which PDF export writes as links again. A
//! link that closely fits one object gives that object its address. Any other link, such as one on a part of
//! a line of type, becomes a rectangle without paint over its area ([`LinkAreas`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{self, Array, Dict, MaybeRef, Name, Object, ObjectIdentifier};
use craft::pdf::syntax::page::Page;
use url::Url;
use vectorcraft_doc::{Appearance, DocSetup, Document, LayerColor, Node, NodeId, NodeKind};

use super::entry::Slot;
use super::state::Builder;
use super::{Affine, Rect};
use crate::export::{MAX_PDF_STRING_BYTES, opens, uri_bytes};
use crate::import_mask::contains;
use crate::import_scan::Ocgs;
use crate::{ArtPages, CropTo, ImportOptions};

/// The warning for web links past the import limits or with addresses that are unreadable or relative to no web
/// address. [`LinkAreas::add_to`] gives it: an import whose links go into no document has lost nothing.
pub(crate) const LINKS_LEFT_OUT: &str = "some web links were left out: the file has more than an import takes, \
     or their addresses are too long, can't be read or are relative without a base address in the file";

/// The layer for the rectangles of links in a file with layers.
pub(crate) const LINKS_LAYER: &str = "Hyperlinks";

/// The name of the rectangle of a link.
pub(crate) const LINK_NAME: &str = "<Hyperlink>";

/// Most annotations of a file that are looked at.
const MAX_ANNOTATIONS: usize = 200_000;

/// Most areas that the links of a file cover.
const MAX_AREAS: usize = 50_000;

/// Most bytes of the addresses of a file's links: of each one that is read, and again for each area of a link
/// after its first.
const MAX_ADDRESS_BYTES: usize = 16 << 20;

/// Limits the bytes decoded for one address. The limit has room for a UTF-16 address and its byte order mark.
const MAX_DECODED_BYTES: usize = 2 * MAX_PDF_STRING_BYTES + 4;

/// Most quadrilaterals of a link. One with more covers its rectangle.
const MAX_QUADS: usize = 64;

/// Most comparisons of a link's area with that of another link or the box of an object. A link not compared
/// by then gets a rectangle.
const MAX_COMPARISONS: usize = 50_000_000;

/// The flags (`/F`) of an annotation that viewers don't show: Hidden and NoView (ISO 32000-1 §12.5.3).
const NOT_SHOWN: i32 = (1 << 1) | (1 << 5);

/// Edges this near to each other, in points, are in the same place.
const SAME_PLACE: f64 = 0.1;

/// The most of a link's area that can open something else once links have the boxes of their objects: what the object
/// of another link takes, apart from what that link took. For a link that repeats one under it, also what the object
/// of that one does not reach, unless the link fits this object too. Lines of type that follow each other have boxes
/// that overlap a little.
const EXTRA_COVERAGE: f64 = 0.25;

/// A web link of a page.
#[derive(Clone, Debug)]
struct Link {
    address: Arc<str>,
    /// The address as an export writes it. Links with the same one open the same.
    written: Arc<str>,
    /// An area it covers, in the document.
    area: Rect,
    /// The page, by its place among those read, which is that of its artboard.
    page: usize,
}

/// The way to an object: its layer's place among those of the document, then its place, or that of an object
/// around it, among the members of each. An object is painted after those with lesser ways.
type Trail = Vec<usize>;

/// An object that fits a link and the bounds it would give that link on export.
#[derive(Clone, Debug, PartialEq)]
struct FittedObject {
    id: NodeId,
    trail: Trail,
    shown: Rect,
}

/// A lower link and the object holding its address, if it has one.
struct Below {
    link: Link,
    object: Option<FittedObject>,
    /// The areas of the links that repeat it and are left out, except those in its own place.
    repeats: Vec<Rect>,
}

/// How a link compares with lower annotations and their exported areas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lies {
    /// It repeats the lower link at this place, whose address opens on its area without it, also on export.
    Repeated(usize),
    /// Export would reverse overlapping links or cover too much of a link with another address.
    OutOfOrder,
    InOrder,
}

/// Where a page is in the document.
#[derive(Clone, Copy, Debug)]
pub(super) struct PageRects {
    /// What viewers show of it.
    shown: Rect,
    artboard: Rect,
    /// The part that the page alone is on: all that viewers show of a page without others beside it, else its
    /// artboard and the bleed.
    own: Rect,
}

impl PageRects {
    /// A page that viewers show in `shown`, on `artboard` in a document with `setup`. `alone`: the document has
    /// no other page.
    pub(super) fn new(setup: &DocSetup, shown: Rect, artboard: Rect, alone: bool) -> Self {
        Self { shown, artboard, own: if alone { shown } else { setup.bleed_rect(artboard) } }
    }
}

/// Where the links of a page go.
#[derive(Clone, Copy, Debug)]
struct Place {
    /// The page, where the areas of its links were read.
    page: PageRects,
    /// The layer for their rectangles: the page's own, or `None` in a file with layers.
    layer: Option<NodeId>,
}

/// What the links of a file may still take.
struct Left {
    annotations: usize,
    areas: usize,
    address_bytes: usize,
}

/// The web links of the pages read.
pub(super) struct Links {
    /// The artboards are cut to the art ([`CropTo::Bounding`]), and the links to the artboards.
    to_art: bool,
    /// The file's groups are layers.
    in_layers: bool,
    /// The address that relative ones of the file are resolved against ([`base_address`]).
    base: Option<Url>,
    found: Vec<Link>,
    places: Vec<Place>,
    left: Left,
    /// Links were left out ([`LINKS_LEFT_OUT`]).
    left_out: bool,
}

/// The web links of a PDF's pages that are not in its document ([`crate::ImportReport::links`]).
#[derive(Clone, Debug, Default)]
pub struct LinkAreas {
    /// The links of objects, by the ids of those in the document of the import.
    objects: Vec<(NodeId, Link)>,
    /// The links that cover no object of their own.
    links: Vec<Link>,
    places: Vec<Place>,
    /// More links of the pages were left out ([`LINKS_LEFT_OUT`]).
    left_out: bool,
}

impl Links {
    /// No links yet of the file `pdf` imported with `opts`, whose groups are layers when `in_layers` is set.
    pub(super) fn new(pdf: &Pdf, opts: &ImportOptions, in_layers: bool) -> Self {
        Self {
            to_art: opts.crop == CropTo::Bounding,
            in_layers,
            base: base_address(pdf),
            found: vec![],
            places: vec![],
            left: Left { annotations: MAX_ANNOTATIONS, areas: MAX_AREAS, address_bytes: MAX_ADDRESS_BYTES },
            left_out: false,
        }
    }

    /// Reads the links of the next page, `page`, whose user space `to_doc` maps to the document, where it is at
    /// `place`. `slot` is the last layer its art went to.
    pub(super) fn read_page(&mut self, page: &Page<'_>, ocgs: &Ocgs, to_doc: Affine, place: PageRects, slot: Option<&Slot>) {
        let number = self.places.len();
        let layer = match slot {
            Some(Slot::Page(layer)) if !self.in_layers => Some(layer.id),
            _ => None,
        };
        self.places.push(Place { page: place, layer });
        let within = if self.to_art { place.shown.intersect(place.artboard) } else { place.shown };
        // The part that shows of an area in the page's user space, when some of it is the page's own.
        let on_page = |area: Rect| {
            let area = Some(to_doc.transform_rect_bbox(area)).filter(Rect::is_finite)?;
            shared(area, within).filter(|area| shared(*area, place.own).is_some())
        };
        let annotations = page.raw().get::<Array<'_>>(b"Annots");
        for item in annotations.iter().flat_map(|a| a.raw_iter()) {
            if self.left.annotations == 0 || self.left.address_bytes == 0 {
                self.left_out = true;
                return;
            }
            self.left.annotations -= 1;
            let annotation = match item {
                MaybeRef::Ref(r) => page.xref().get::<Dict<'_>>(r.into()),
                MaybeRef::NotRef(Object::Dict(d)) => Some(d),
                MaybeRef::NotRef(_) => None,
            };
            let Some(link) = annotation.filter(|d| is_shown_link(d, ocgs)) else { continue };
            let Some(uri) = uri(&link) else { continue };
            // An address takes time to read, also one that gives no link.
            if !self.spend(uri.len()) {
                return;
            }
            if let Some(address) = self.web_address(&uri) {
                self.take(&address, areas(&link).into_iter().filter_map(on_page), number);
            }
        }
    }

    /// The web or mail address in the bytes `uri` of a link, where a relative one is resolved against the file's
    /// base address. `None`: it is an address of another kind, or the link is left out and counted so.
    fn web_address(&mut self, uri: &[u8]) -> Option<String> {
        let (address, valid) = address_text(uri.get(..MAX_DECODED_BYTES).unwrap_or(uri));
        let address = address.trim();
        let absolute = opens(address);
        if !absolute && (has_scheme(address) || (valid && address.is_empty() && self.base.is_none())) {
            return None;
        }
        let whole = valid && uri.len() <= MAX_DECODED_BYTES;
        let found = match (whole, absolute) {
            (false, _) => None,
            // The app opens no address with a control character in the browser, and an export writes the same bytes.
            (true, true) if address.contains(char::is_control) => Some(uri_bytes(address)),
            (true, true) => Some(address.to_string()),
            (true, false) => self.resolved(address),
        };
        let kept = found.filter(|address| uri_bytes(address).len() <= MAX_PDF_STRING_BYTES);
        self.left_out |= kept.is_none();
        kept
    }

    /// The relative `address` resolved against the file's base address, whose bytes count as read again. `None`: the
    /// file has no such base, the import takes no more bytes, or the two give no web address.
    fn resolved(&mut self, address: &str) -> Option<String> {
        let bytes = self.base.as_ref()?.as_str().len();
        if !self.spend(bytes) {
            return None;
        }
        // `Url` drops tabs and line breaks that are not percent-encoded.
        let whole = self.base.as_ref()?.join(&uri_bytes(address)).ok()?;
        Some(String::from(whole)).filter(|whole| opens(whole))
    }

    /// Counts `bytes` more of addresses. `false`: the import does not take so many.
    fn spend(&mut self, bytes: usize) -> bool {
        let rest = self.left.address_bytes.checked_sub(bytes);
        self.left.address_bytes = rest.unwrap_or_default();
        self.left_out |= rest.is_none();
        rest.is_some()
    }

    /// Adds a link to `address` for each of `areas` of page `page` in the document.
    fn take(&mut self, address: &str, areas: impl Iterator<Item = Rect>, page: usize) {
        let written = uri_bytes(address);
        let address: Arc<str> = address.into();
        let written = if *written == *address { Arc::clone(&address) } else { written.into() };
        for (i, area) in areas.enumerate() {
            // The address was counted for the first area when it was read.
            if self.left.areas == 0 || (i > 0 && !self.spend(address.len())) {
                self.left_out = true;
                return;
            }
            self.left.areas -= 1;
            self.found.push(Link { address: Arc::clone(&address), written: Arc::clone(&written), area, page });
        }
    }

    /// Finds the object of its page (`pages`) that each link covers in `doc`, which `b` made of the pages read. The
    /// links go into `doc`, with the warning for those left out into `b`, or back when `into_doc` is off.
    pub(super) fn add_to(self, doc: &mut Document, b: &mut Builder<'_>, pages: &ArtPages, into_doc: bool) -> LinkAreas {
        let mut left = MAX_COMPARISONS;
        let fitted = covered(&self.found, &doc.layers, pages, &mut left);
        let (objects, mut links) = give(self.found, fitted, left);
        let room = b.take_objects(links.len());
        let left_out = self.left_out || room < links.len();
        links.truncate(room);
        let mut links = LinkAreas { objects, links, places: self.places, left_out };
        if into_doc {
            std::mem::take(&mut links).add_to(doc, &mut b.warnings);
        }
        links
    }
}

/// Gives links to their `fitted` objects → the links with the ids of those, and the links that need a rectangle to
/// keep their area or order. Drops repeated annotations and makes at most `left` comparisons.
fn give(links: Vec<Link>, fitted: Vec<Option<FittedObject>>, mut left: usize) -> (Vec<(NodeId, Link)>, Vec<Link>) {
    let (mut given, mut others) = (vec![], vec![]);
    let mut taken = HashSet::new();
    let mut below: Vec<Below> = vec![];
    for (link, fitted) in links.into_iter().zip(fitted) {
        if below.last().is_some_and(|last| last.link.page != link.page) {
            below.clear();
        }
        let lies = link.lies_on(&below, fitted.as_ref(), &mut left);
        if let Lies::Repeated(at) = lies {
            // No object of a later link may take much of its area, which can be smaller than that of the lower link.
            if let Some(lower) = below.get_mut(at).filter(|lower| !lies_in(lower.link.area, link.area)) {
                lower.repeats.push(link.area);
            }
            continue;
        }
        let object = fitted.filter(|o| lies == Lies::InOrder && taken.insert(o.id));
        match &object {
            Some(o) => given.push((o.id, link.clone())),
            None => others.push(link.clone()),
        }
        below.push(Below { link, object, repeats: vec![] });
    }
    (given, others)
}

impl LinkAreas {
    /// Gives the objects of `doc` that links cover their addresses as URLs. Each other link gets a rectangle without
    /// paint over its area, with the address as its URL: on top of the page's own layer, or in a file with layers on
    /// one above them all. It does not reach over the artboards of other pages. A link whose object `doc` does not
    /// have gets one too, and so do the later links of its page, to stay above it. `doc` is the document of the
    /// import, or one made of it with an artboard for each page in the same order, where the rectangles move with
    /// the artboards. Its `warnings` get one when the pages have links that were left out.
    pub fn add_to(self, doc: &mut Document, warnings: &mut Vec<String>) {
        if self.left_out && !warnings.iter().any(|w| w == LINKS_LEFT_OUT) {
            warnings.push(LINKS_LEFT_OUT.into());
        }
        let ways = doc.index_paths(self.objects.iter().map(|(id, _)| *id));
        let mut links: Vec<Link> = vec![];
        for (id, link) in self.objects {
            // A rectangle lies over all objects.
            let above_one = links.last().is_some_and(|lower| lower.page == link.page);
            match ways.get(&id).filter(|_| !above_one).and_then(|way| doc.node_mut_at(way)) {
                Some(n) => n.edit_attrs(|a| a.url = link.address.to_string()),
                None => links.push(link),
            }
        }
        // The other links were over those of the objects, as their rectangles lie over all objects.
        links.extend(self.links);
        let layers: HashMap<NodeId, usize> = doc.layers.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
        for link in links {
            let Some(place) = self.places.get(link.page) else { continue };
            let Some(area) = shared(link.area, place.page.own) else { continue };
            let artboard = place.page.artboard;
            let moved = doc.artboards.get(link.page).map_or(artboard, |a| a.rect).origin() - artboard.origin();
            let layer = match place.layer.and_then(|id| layers.get(&id)) {
                Some(layer) => *layer,
                None => links_layer(doc),
            };
            let mut rectangle = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(area + moved), Appearance::default());
            rectangle.name = Some(LINK_NAME.into());
            rectangle.edit_attrs(|a| a.url = link.address.to_string());
            if let Some(children) = doc.layers.get_mut(layer).and_then(|l| Arc::make_mut(l).children_mut()) {
                children.push(Arc::new(rectangle));
            }
        }
    }
}

impl Link {
    /// How the link lies on `below`, the links under it on its page, when `object` is to have its address (`None`:
    /// a rectangle has it). It is [`Lies::OutOfOrder`] also where more than the `left` comparisons would tell.
    fn lies_on(&self, below: &[Below], object: Option<&FittedObject>, left: &mut usize) -> Lies {
        // None of the links looked at so far has another address and overlaps this one.
        let mut topmost = true;
        let mut lies = Lies::InOrder;
        for (at, lower) in below.iter().enumerate().rev() {
            let Some(rest) = left.checked_sub(1) else { return Lies::OutOfOrder };
            *left = rest;
            let other = &lower.link;
            let overlaps = overlap(self.area, other.area);
            if other.written == self.written {
                if topmost && overlaps && lies_in(self.area, other.area) && self.opens_without(lower, below, object, left) {
                    return Lies::Repeated(at);
                }
                continue;
            }
            topmost &= !overlaps;
            if object.is_some_and(|o| self.out_of_order(o, lower, overlaps, left)) {
                lies = Lies::OutOfOrder;
            }
            if !topmost && (object.is_none() || lies == Lies::OutOfOrder) {
                break;
            }
        }
        lies
    }

    /// Would the boxes of two links with different addresses change their precedence on export, or that of a link that
    /// repeats `lower`? They do also where the box of `object` leaves a part of this link to the lower one. `true` also
    /// where more than the `left` comparisons would tell.
    fn out_of_order(&self, object: &FittedObject, lower: &Below, overlaps: bool, left: &mut usize) -> bool {
        let other = lower.link.area;
        match &lower.object {
            None => overlaps,
            Some(below) if below.trail >= object.trail => overlaps || takes_too_much(below.shown, other, self.area),
            Some(below) if overlaps && uncovers(object.shown, self.area, below.shown) => true,
            Some(_) => {
                let Some(rest) = left.checked_sub(lower.repeats.len()) else { return true };
                *left = rest;
                lower.repeats.iter().chain([&other]).any(|area| takes_too_much(object.shown, self.area, *area))
            }
        }
    }

    /// Does the link's address still open on most of its area on export when the link is left out? `lower`, one of
    /// the links `below`, has the same address and covers it, but on export it has the box of its object, which can
    /// be smaller and lie under the objects of other links. `object` is the one that this link fits. Where that is the
    /// object of `lower`, the link would have the same box, so only what lies over it counts. `false` also where more
    /// than the `left` comparisons would tell.
    fn opens_without(&self, lower: &Below, below: &[Below], object: Option<&FittedObject>, left: &mut usize) -> bool {
        // A rectangle has the area of its link and lies over all objects.
        let Some(own) = &lower.object else { return true };
        let Some(rest) = left.checked_sub(below.len().saturating_sub(1)) else { return false };
        *left = rest;
        let others = below.iter().filter(|b| b.link.written != self.written).filter_map(|b| b.object.as_ref());
        // A part that two of these objects cover counts twice, which can only keep a link.
        let over: f64 = others.filter(|o| o.trail > own.trail).map(|o| shared_area(o.shown, self.area)).sum();
        let area = self.area.area();
        let same_box = object.is_some_and(|o| o.id == own.id);
        let missed = if same_box { 0.0 } else { area - shared_area(own.shown, self.area) };
        missed + over <= EXTRA_COVERAGE * area
    }
}

/// Does the box `shown` of an object take much more of `other`, the area of another link, than `own`, the area of
/// the object's link, did?
fn takes_too_much(shown: Rect, own: Rect, other: Rect) -> bool {
    shared_area(shown, other) - shared_area(own, other) > EXTRA_COVERAGE * other.area()
}

/// Does the box `shown` of an object leave open a part of `lower`, the area where another link opens on export, that
/// `own`, the area of the object's link, covers? Edges in the same place leave nothing open.
fn uncovers(shown: Rect, own: Rect, lower: Rect) -> bool {
    overlap(own, lower) && shared(own, lower).is_some_and(|both| !lies_in(both, shown))
}

/// The address that the relative addresses of `pdf` are resolved against: the `/Base` of the catalog's `/URI`
/// dictionary (ISO 32000-1 §12.6.4.7), when it is a web address.
fn base_address(pdf: &Pdf) -> Option<Url> {
    let xref = pdf.xref();
    let catalog = xref.get::<Dict<'_>>(xref.root_id())?;
    let base = catalog.get::<Dict<'_>>(b"URI")?.get::<object::String<'_>>(b"Base")?;
    if base.len() > MAX_DECODED_BYTES {
        return None;
    }
    let (base, valid) = address_text(&base);
    let base = Url::parse(&uri_bytes(&base)).ok().filter(|_| valid)?;
    matches!(base.scheme(), "http" | "https").then_some(base)
}

/// Does `address` start with a scheme (RFC 3986 §3.1), so that it is not relative?
fn has_scheme(address: &str) -> bool {
    address.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// Is annotation `d` a link that viewers show when the file, whose groups are `ocgs`, opens?
fn is_shown_link(d: &Dict<'_>, ocgs: &Ocgs) -> bool {
    d.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Link")
        && (d.get::<i32>(b"F").unwrap_or_default() & NOT_SHOWN) == 0
        && d.get::<Dict<'_>>(b"OC").is_none_or(|group| ocgs.shows(&group, d.get_ref(b"OC").map(ObjectIdentifier::from)))
}

/// The address that the link annotation `link` opens, as the file has it.
fn uri<'a>(link: &Dict<'a>) -> Option<object::String<'a>> {
    let action = link.get::<Dict<'_>>(b"A")?;
    if action.get::<Name<'_>>(b"S").as_deref() != Some(b"URI") {
        return None;
    }
    action.get(b"URI")
}

/// Decodes an address and tells whether it is valid in the encoding marked by its byte order mark.
/// Without a mark, accepts UTF-8 or percent-encodes the bytes past ASCII (RFC 3986 §2.1).
fn address_text(bytes: &[u8]) -> (String, bool) {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (pairs, tail) = rest.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|c| u16::from_be_bytes(*c)).collect();
        return match String::from_utf16(&units) {
            Ok(text) => (text, tail.is_empty()),
            Err(_) => (String::from_utf16_lossy(&units), false),
        };
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return match std::str::from_utf8(rest) {
            Ok(text) => (text.to_string(), true),
            Err(_) => (String::from_utf8_lossy(rest).into_owned(), false),
        };
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_string(), true);
    }
    let mut text = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii() {
            text.push(char::from(b));
        } else {
            text.push_str(&format!("%{b:02X}"));
        }
    }
    (text, true)
}

/// The areas that the annotation `link` covers in the page's user space: the boxes of its quadrilaterals, without
/// those that have no area. A box can reach 1 pt out of the link's rectangle, for rounding. The link covers the
/// rectangle when it has no such box, when one is farther out, and when the list of quadrilaterals is cut short,
/// is too long or has anything but numbers in it.
fn areas(link: &Dict<'_>) -> Vec<Rect> {
    let Some(r) = link.get::<object::Rect>(b"Rect") else { return vec![] };
    let rect = Rect::new(r.x0, r.y0, r.x1, r.y1);
    let Some(quads) = link.get::<Array<'_>>(b"QuadPoints") else { return vec![rect] };
    let limit = 8 * MAX_QUADS + 1;
    let numbers: Vec<f64> = quads.iter::<f32>().take(limit).map(f64::from).collect();
    if numbers.len() != quads.raw_iter().take(limit).count() {
        return vec![rect];
    }
    let (quads, rest) = numbers.as_chunks::<8>();
    let boxes: Vec<Rect> = quads
        .iter()
        .map(|&[x0, y0, x1, y1, x2, y2, x3, y3]| Rect::from_points((x0, y0), (x1, y1)).union(Rect::from_points((x2, y2), (x3, y3))))
        .filter(|b| b.area() > 0.0)
        .collect();
    let around = rect.inflate(1.0, 1.0);
    if rest.is_empty() && !boxes.is_empty() && boxes.iter().all(|b| contains(around, *b)) { boxes } else { vec![rect] }
}

/// The area that `a` and `b` both cover.
fn shared(a: Rect, b: Rect) -> Option<Rect> {
    let both = a.intersect(b);
    (both.width() > 0.0 && both.height() > 0.0).then_some(both)
}

/// The size of the area that `a` and `b` both cover.
fn shared_area(a: Rect, b: Rect) -> f64 {
    shared(a, b).map_or(0.0, |both| both.area())
}

/// Does `inner` lie in `outer`, or stick out of it by at most [`SAME_PLACE`]?
fn lies_in(inner: Rect, outer: Rect) -> bool {
    contains(outer.inflate(SAME_PLACE, SAME_PLACE), inner)
}

/// Do `a` and `b` overlap, and not only meet at an edge? They meet where they share at most [`SAME_PLACE`] across
/// or down, or half of the side of the smaller one where that is less.
fn overlap(a: Rect, b: Rect) -> bool {
    let edge = |a: f64, b: f64| SAME_PLACE.min(a.min(b) / 2.0);
    shared(a, b).is_some_and(|both| both.width() > edge(a.width(), b.width()) && both.height() > edge(a.height(), b.height()))
}

/// Does `n` show and print, apart from what it is in?
fn draws(n: &Node) -> bool {
    n.visible && !matches!(n.kind, NodeKind::Layer { template: true, .. } | NodeKind::Layer { printable: false, .. })
}

/// The index of the layer for the rectangles of links in a file with layers: the top layer, when an import
/// named it so and the file kept it, else a new one.
fn links_layer(doc: &mut Document) -> usize {
    let takes = |l: &Arc<Node>| l.name.as_deref() == Some(LINKS_LAYER) && draws(l) && !l.locked && !l.clips();
    if !doc.layers.last().is_some_and(takes) {
        let color = LayerColor::Preset((doc.layers.len() % 27) as u8);
        let layer = Node::layer(doc.alloc_id(), LINKS_LAYER, color);
        doc.layers.push(Arc::new(layer));
    }
    doc.layers.len().saturating_sub(1)
}

/// Finds each link's object and its visible bounds in at most `left` comparisons.
/// Skips objects that are hidden, non-printing, or known to come from another page.
fn covered(links: &[Link], layers: &[Arc<Node>], pages: &ArtPages, left: &mut usize) -> Vec<Option<FittedObject>> {
    let mut areas: Vec<(usize, &Link)> = links.iter().enumerate().collect();
    areas.sort_by(|(_, a), (_, b)| a.area.x0.total_cmp(&b.area.x0));
    let mut search = Search { areas, pages, nearest: vec![None; links.len()], trail: vec![], left: *left };
    if !search.areas.is_empty() {
        let everywhere = Rect::new(f64::MIN, f64::MIN, f64::MAX, f64::MAX);
        for (i, layer) in layers.iter().enumerate() {
            search.look_at(i, layer, everywhere);
        }
    }
    *left = search.left;
    search.nearest.into_iter().map(|nearest| nearest.map(|n| n.object)).collect()
}

/// The object found for a link so far.
#[derive(Clone)]
struct Nearest {
    /// The least distance, in points, by which the edges of an object's box missed those of the link's area.
    apart: f64,
    object: FittedObject,
}

/// The search for the objects that links cover.
struct Search<'l> {
    /// The links by the left edges of their areas, each with its place among the links.
    areas: Vec<(usize, &'l Link)>,
    /// The page that drew each object.
    pages: &'l ArtPages,
    /// What was found so far for each link.
    nearest: Vec<Option<Nearest>>,
    /// The way to the object looked at.
    trail: Trail,
    /// The comparisons left.
    left: usize,
}

impl Search<'_> {
    /// Looks at `n`, member `i` of the object looked at, and at its members → the box of what shows of it
    /// in the part `within` of the document.
    fn look_at(&mut self, i: usize, n: &Node, within: Rect) -> Option<Rect> {
        if !draws(n) {
            return None;
        }
        self.trail.push(i);
        let shown = self.shown(n, within);
        if let Some(shown) = shown.filter(|_| !n.is_layer()) {
            self.compare(n, &Fit::of(n, shown));
        }
        self.trail.pop();
        shown
    }

    /// The box of what shows of `n` in the part `within` of the document, with the members of a layer or
    /// group looked at.
    fn shown(&mut self, n: &Node, within: Rect) -> Option<Rect> {
        let holds = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
        let own = if n.clips() || !holds { Some(shared(n.visual_bounds()?, within)?) } else { None };
        if !holds {
            return own;
        }
        let clipping_path = n.clipping_path_index();
        let mut members = None;
        for (i, c) in n.children().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clipping_path) {
            members = craft_geom::union_opt(members, self.look_at(i, c, own.unwrap_or(within)));
        }
        own.or(members)
    }

    /// Compares the object `n` looked at with the links whose areas can have its `fit`. Of objects as near as
    /// each other, the last one counts: the topmost or outermost one.
    fn compare(&mut self, n: &Node, fit: &Fit) {
        let (left, right) = (fit.shown.x0 - fit.reach, fit.shown.x0 + fit.reach);
        let first = self.areas.partition_point(|(_, link)| link.area.x0 < left);
        let mut page = None;
        for &(i, link) in self.areas.iter().skip(first).take_while(|(_, link)| link.area.x0 <= right) {
            let Some(rest) = self.left.checked_sub(1) else { return };
            self.left = rest;
            let Some(apart) = fit.apart(link.area) else { continue };
            if page.get_or_insert_with(|| self.pages.page_of(n)).is_some_and(|page| page != link.page) {
                continue;
            }
            let Some(nearest) = self.nearest.get_mut(i) else { continue };
            let least = nearest.as_ref().map_or(apart, |n| n.apart);
            if apart <= least + SAME_PLACE {
                let object = FittedObject { id: n.id, trail: self.trail.clone(), shown: fit.shown };
                *nearest = Some(Nearest { apart: apart.min(least), object });
            }
        }
    }
}

/// How the area of a link has to fit an object for the link to be on the whole object. Programs measure lines
/// of type in different ways, so they fit less closely.
struct Fit {
    /// The box of what shows of the object.
    shown: Rect,
    /// How far the edges of the two can be from each other, in points.
    reach: f64,
    /// The least that both cover of the box round the two.
    share: f64,
}

impl Fit {
    /// The fit to `n`, which shows in the box `shown`.
    fn of(n: &Node, shown: Rect) -> Self {
        let short = shown.width().min(shown.height());
        let (reach, share) = if matches!(n.kind, NodeKind::Text(_)) { ((0.3 * short).max(1.0), 0.5) } else { ((0.25 * short).clamp(1.0, 4.0), 0.75) };
        Self { shown, reach, share }
    }

    /// The largest distance between the edges of `area` and those of the object. `None`: they do not fit.
    fn apart(&self, area: Rect) -> Option<f64> {
        let shown = self.shown;
        let edges = [area.x0 - shown.x0, area.y0 - shown.y0, area.x1 - shown.x1, area.y1 - shown.y1];
        let apart = edges.into_iter().map(f64::abs).fold(0.0, f64::max);
        let both = area.intersect(shown).area();
        (apart <= self.reach && both >= self.share * area.union(shown).area()).then_some(apart)
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with_catalog};

    use super::*;

    const PAGE: Rect = Rect::new(0.0, 0.0, 200.0, 100.0);

    /// An address of 11 bytes.
    const ADDRESS: &str = "https://a.b";

    /// A link to [`ADDRESS`] over `rect`.
    fn link(rect: &str) -> String {
        format!("<< /Subtype /Link /Rect [{rect}] /A << /S /URI /URI ({ADDRESS}) >> >> ")
    }

    /// The links read from a page with the link annotations `annotations`, with `left` for them.
    fn read(annotations: &str, left: Left) -> Links {
        read_with_catalog("", annotations, left)
    }

    /// [`read`] of a file with the entries `catalog` in its catalog.
    fn read_with_catalog(catalog: &str, annotations: &str, left: Left) -> Links {
        let page = PdfPage { entries: format!("/Annots [{annotations}]"), ..PdfPage::new(200.0, 100.0, "") };
        let pdf = Pdf::new(pdf_with_catalog(&[page], &[], catalog, None)).unwrap();
        let mut links = Links { left, ..Links::new(&pdf, &ImportOptions::default(), false) };
        let place = PageRects { shown: PAGE, artboard: PAGE, own: PAGE };
        links.read_page(&pdf.pages()[0], &Ocgs::default(), Affine::IDENTITY, place, None);
        links
    }

    fn enough() -> Left {
        Left { annotations: 3, areas: 3, address_bytes: 33 }
    }

    #[test]
    fn links_past_a_limit_are_left_out() {
        let three: String = ["10 10 20 20", "30 10 40 20", "50 10 60 20"].map(link).concat();
        let lines = "/QuadPoints [10 30 90 30 10 20 90 20 10 20 90 20 10 10 90 10] /Rect [10 10 90 30]";
        let two_areas = format!("<< /Subtype /Link {lines} /A << /S /URI /URI ({ADDRESS}) >> >> ");
        for (what, annotations, left, read_of_them, left_out) in [
            ("enough", &three, enough(), 3, false),
            ("annotations", &three, Left { annotations: 2, ..enough() }, 2, true),
            ("areas", &three, Left { areas: 2, ..enough() }, 2, true),
            ("bytes of addresses", &three, Left { address_bytes: 32, ..enough() }, 2, true),
            ("bytes for both areas of a link", &two_areas, Left { address_bytes: 22, ..enough() }, 2, false),
            ("bytes for one area of two", &two_areas, Left { address_bytes: 21, ..enough() }, 1, true),
        ] {
            let links = read(annotations, left);
            assert_eq!((links.found.len(), links.left_out), (read_of_them, left_out), "{what}");
        }
    }

    /// An address that gives no link takes time to read too, each time that a link has it.
    #[test]
    fn addresses_count_to_the_limit_when_they_give_no_link() {
        let long = "x".repeat(3 * MAX_PDF_STRING_BYTES);
        for (address, left_out) in [(format!("{ADDRESS}/{long}"), true), (format!("javascript:{long}"), false)] {
            let none = format!("<< /Subtype /Link /Rect [10 10 20 20] /A << /S /URI /URI ({address}) >> >> ");
            let after = |address_bytes: usize| read(&[none.as_str(), &link("30 10 40 20")].concat(), Left { address_bytes, ..enough() });
            let links = after(address.len() + ADDRESS.len());
            assert_eq!((links.found.len(), links.left_out), (1, left_out));
            let links = after(address.len() + ADDRESS.len() - 1);
            assert_eq!((links.found.len(), links.left_out), (0, true));
        }
    }

    /// The base address counts to the limit each time that a relative address is resolved against it.
    #[test]
    fn the_base_address_counts_to_the_limit_for_each_relative_address() {
        let base = "http://a/";
        let relative = "<< /Subtype /Link /Rect [10 10 20 20] /A << /S /URI /URI (b) >> >> ";
        let each = base.len() + 1;
        for (address_bytes, read_of_them, left_out) in [(2 * each, 2, false), (2 * each - 1, 1, true), (each, 1, true), (each - 1, 0, true)] {
            let links = read_with_catalog(&format!("/URI << /Base ({base}) >> "), &relative.repeat(2), Left { address_bytes, ..enough() });
            let found: Vec<&str> = links.found.iter().map(|link| &*link.address).collect();
            assert_eq!((found, links.left_out), (vec!["http://a/b"; read_of_them], left_out), "{address_bytes} bytes");
        }
    }

    /// Without comparisons left, a link is not known to repeat another one, and no object is known to be under it.
    #[test]
    fn links_are_compared_as_often_as_the_limit_allows() {
        let shown = Rect::new(10.0, 10.0, 39.0, 30.0);
        let square = Node::path(NodeId(2), craft_geom::shapes::rectangle(shown), Appearance::default());
        let mut layer = Node::layer(NodeId(1), "Art", LayerColor::Preset(0));
        layer.children_mut().unwrap().push(Arc::new(square));
        let layers = [Arc::new(layer)];
        let links = read(&[link("10 10 40 30"), link("10 10 40 30")].concat(), enough()).found;
        let object = Some(FittedObject { id: NodeId(2), trail: vec![0, 0], shown });
        for (mut comparisons, objects) in [(2, vec![object.clone(); 2]), (1, vec![object.clone(), None]), (0, vec![None; 2])] {
            assert_eq!(covered(&links, &layers, &ArtPages::default(), &mut comparisons), objects);
            assert_eq!(comparisons, 0);
        }
        for (comparisons, rectangles) in [(1, 1), (0, 2)] {
            let (_, others) = give(links.clone(), vec![None; 2], comparisons);
            assert_eq!(others.len(), rectangles, "{comparisons} comparisons");
        }
        let (given, others) = give(links.clone(), vec![object.clone(); 2], 1);
        assert_eq!((given.len(), others.len()), (1, 0), "the annotation repeats even when the object's box is smaller");
        // The link that repeats the one of an object is compared with the other links too.
        let apart = Link { address: "https://c.d".into(), written: "https://c.d".into(), area: Rect::new(100.0, 10.0, 130.0, 30.0), page: 0 };
        let three = [vec![apart], links].concat();
        for (comparisons, rectangles) in [(3, 1), (2, 2)] {
            let (given, others) = give(three.clone(), vec![None, object.clone(), None], comparisons);
            assert_eq!((given.len(), others.len()), (1, rectangles), "{comparisons} comparisons");
        }
    }

    /// Links that are left out as they repeat another one are compared with that one, and not with each other. A later
    /// link to another address is compared with those that its object could cover too much of, except where they are in
    /// the place of that one.
    #[test]
    fn links_that_are_left_out_take_few_comparisons() {
        let to = |address: &str, area: Rect| Link { address: address.into(), written: address.into(), area, page: 0 };
        let whole = to(ADDRESS, Rect::new(10.0, 10.0, 40.0, 30.0));
        let parts = [10.0, 20.0, 30.0].map(|x| to(ADDRESS, Rect::new(x, 10.0, x + 10.0, 30.0)));
        let next = to("https://c.d", Rect::new(40.0, 10.0, 70.0, 30.0));
        let first = Some(FittedObject { id: NodeId(1), trail: vec![0, 0], shown: whole.area });
        let second = Some(FittedObject { id: NodeId(2), trail: vec![0, 1], shown: next.area });
        let same = [whole.clone(), whole.clone(), whole.clone()];
        for (what, object, repeats, needed) in [
            ("parts of the link of an object", first.clone(), parts.clone(), 3 + 4),
            ("the link of an object again", first, same, 3 + 1),
            ("parts of the link of a rectangle", None, parts, 3 + 1),
        ] {
            let links = [vec![whole.clone()], repeats.to_vec(), vec![next.clone()]].concat();
            let fitted = [vec![object], vec![None; 3], vec![second.clone()]].concat();
            for (comparisons, is_given) in [(needed, true), (needed - 1, false)] {
                let (given, others) = give(links.clone(), fitted.clone(), comparisons);
                assert_eq!(given.len() + others.len(), 2, "{what}: {comparisons} comparisons");
                assert_eq!(given.iter().any(|(id, _)| *id == NodeId(2)), is_given, "{what}: {comparisons} comparisons");
            }
        }
    }
}
