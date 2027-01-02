//! The art of a file's page (a `.ai`'s PDF part, or what the program of an EPS or of a `.ai` in the
//! legacy format draws) put on the layers of its editing data, for a file whose layers can be read but
//! aren't used.
//!
//! The PDF part of a file saved for version 11 or earlier doesn't mark which layer its art is on, so it
//! comes in on one layer named for the page, and a PostScript page always comes in on one layer. The page
//! paints the objects of the layers in their order. Each object of the page is matched with an object of the layers by its box, or by its text, in
//! that order, and goes to that object's layer. The order of the page's art stays as it is, so it looks
//! the same.

mod pages;

use std::collections::{HashMap, HashSet};

use pages::{put_pages_on_layers, scattered};
use vectorcraft_pdf::ArtPages;

use super::ai::slot_frame;
use super::build::undrawn;
use super::compare::non_printing_in;
use super::slots::MAX_TEXT;
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, Rect, Story, Structure, Texts, slot_of};

/// Most pairs of an object of the page and an object of the layers that are matched.
const MAX_PAIRS: usize = 16_000_000;

/// How far past the box of an object of the layers the page's art for it may reach, in points.
const REACH: f64 = 2.0;

/// The cost of leaving an object of the layers without art of the page.
const LEFT_OUT: f64 = 0.1;

/// The cost of type of the page on an object of the layers that has its text, and what is added where that
/// text lies somewhere else.
const TEXT: f64 = 0.05;
const TEXT_ELSEWHERE: f64 = 0.5;

/// The cost of type of the page on an object of the layers that holds type, when the text of either
/// can't be read.
const TYPE: f64 = 0.25;

/// The cost of art of the page on an object of the layers that doesn't hold it.
const ELSEWHERE: f64 = 2.0;

/// Maximum combined text-search bytes and outlined-type region checks, counting repeated work.
const MAX_SEARCHED: usize = 256 << 20;

/// The longest name, in bytes, that each piece of the page's art on an object takes a copy of.
const MAX_REPEATED_NAME: usize = 1024;

/// An object to match: its box in the page's coordinates, and the type it holds.
#[derive(Default)]
struct Object {
    bounds: Option<Rect>,
    /// It holds artwork besides type and its clipping paths.
    other_art: bool,
    /// The texts whose characters can be read.
    texts: Vec<Text>,
    /// It holds type whose characters can't be read, such as glyphs kept as outlines.
    unread_type: bool,
}

/// A text as [`letters`] has it, and roughly where it lies in the page's coordinates.
#[derive(Clone)]
struct Text {
    letters: Arc<str>,
    region: Option<Rect>,
}

/// The layers of the editing data without their art.
enum Entry {
    /// A layer, with its sublayers and the places of its objects.
    Layer(Box<Node>, Vec<Entry>),
    /// The place of an object that the page draws. The name is the file's: that of a text object is apart
    /// from the slot's, which stands for its story ([`Structure::slot_names`]).
    Place { name: Option<String>, locked: bool, is_type: bool },
}

/// How the art of a PDF part went on the layers of the editing data.
pub(super) struct OnLayers {
    /// A layer that the pages don't draw had art in the data and has none now.
    pub(super) left_empty: bool,
    /// The art of some pages isn't on those layers, but on a layer for each of those pages.
    pub(super) pages_apart: bool,
    /// The index of the page that drew each piece on those layers, by the piece's id. Empty for one page.
    pub(super) page_of: HashMap<NodeId, usize>,
}

/// Put the art of `visible`, the PDF part of a `.ai`, on the layers of `data`, its editing data as read.
/// `art_pages`: the page that drew each object of `visible`. `texts`: the text document of that data.
/// `units`: how many points a unit of that data can be on the pages, when it isn't one.
/// `None`, with the layers of `visible` as they were, when [`put_art_on_layers`], for one page on one layer
/// named for it, or [`put_pages_on_layers`], for several pages, gives that. `None` too when the data has
/// only one layer for one page, when the art of several pages already is on the file's layers
/// ([`scattered`]), or when the artboards of the data aren't the pages.
pub(super) fn put_on_layers(
    visible: &mut Document,
    art_pages: &ArtPages,
    data: &Structure,
    texts: Option<&Texts>,
    units: [f64; 2],
) -> Option<OnLayers> {
    if visible.artboards.len() > 1 {
        let to_pages = to_pages(visible, &data.doc, units).filter(|_| scattered(&visible.layers, &data.doc.layers))?;
        return put_pages_on_layers(visible, art_pages, data, texts, &to_pages);
    }
    let [page_layer] = visible.layers.as_slice() else { return None };
    if !is_page_layer(page_layer) || layer_count(&data.doc.layers) < 2 {
        return None;
    }
    let to_page = to_page(visible, &data.doc, units)?;
    put_art_on_layers(visible, data, texts, to_page, false).map(|left_empty| OnLayers { left_empty, pages_apart: false, page_of: HashMap::new() })
}

/// Put the art of `visible`, an EPS or a `.ai` in the legacy format read as its page, on the layers of
/// `data`, its editing data as read. `texts`: the text document of that data. `non_printing`: the page
/// draws the layers whose Print option is off too. Returns what [`put_art_on_layers`] does, and `None` too
/// when the box of the data's art isn't the page. The page's art goes on an only layer as well: that
/// layer has the file's name and options, which the page's layer lacks.
pub(super) fn put_eps_on_layers(visible: &mut Document, data: &Structure, texts: Option<&Texts>, non_printing: bool) -> Option<bool> {
    let to_page = eps_to_page(visible, data)?;
    put_art_on_layers(visible, data, texts, to_page, non_printing)
}

/// The document of the editing data `data` → the page of `visible`, an EPS read as its page, when the box
/// of the data's art has the page's size.
pub(super) fn eps_to_page(visible: &Document, data: &Structure) -> Option<Affine> {
    let [page] = visible.artboards.as_slice() else { return None };
    let [x0, y0, x1, y1] = data.bbox?;
    let (page, art) = (page.rect, data.to_doc.transform_rect_bbox(Rect::new(x0, y0, x1, y1)));
    let fits = (art.width() - page.width()).abs() <= 0.5 && (art.height() - page.height()).abs() <= 0.5;
    fits.then(|| Affine::translate(page.origin() - art.origin()))
}

/// Put the art of the only layer of `visible` on the layers of `data`, whose document `to_page` moves to
/// the page. `texts`: the text document of that data. `non_printing` as in [`undrawn`]. Consecutive pieces
/// that fit the same non-text object form a group when there is more than one; those of a text object stay
/// apart. Each keeps the object's name and lock ([`filled`]), and unmatched pieces stay as they are, in
/// painting order. Returns whether a
/// layer that the page doesn't draw had art, which is left out of it, or `None` with the layers of
/// `visible` as they were when it has more than one, over a quarter of the page's art doesn't lie on an
/// object of the layers of `data`, or the art would nest too deep on them.
fn put_art_on_layers(visible: &mut Document, data: &Structure, texts: Option<&Texts>, to_page: Affine, non_printing: bool) -> Option<bool> {
    let [page_layer] = visible.layers.as_slice() else { return None };
    let art = page_layer.children()?.clone();
    let (entries, objects) = layers_read(data, texts, to_page, non_printing);
    let drawn: Vec<Object> = art.iter().map(|n| object_of(n, &|n| n.visual_bounds(), &mut |_| None, false)).collect();
    let matched = in_order(&drawn, &objects)?;
    let mut pieces: Vec<Pieces> = objects.iter().map(|_| vec![]).collect();
    for (node, (place, fits)) in art.into_iter().zip(matched) {
        pieces.get_mut(place)?.push((node, fits.then_some(0)));
    }
    let layers = filled(entries, &mut pieces.into_iter(), &mut || visible.alloc_id());
    if vectorcraft_doc::depth::nested_deeper(&layers, 1) {
        return None;
    }
    let left_empty = left_empty(&data.doc.layers, &layers, &HashSet::new(), non_printing);
    visible.layers = layers;
    Some(left_empty)
}

/// The layers of `data` without their art, and the objects on them that a page draws, with their boxes moved
/// by `to_page`. The other parameters as in [`put_art_on_layers`].
fn layers_read(data: &Structure, texts: Option<&Texts>, to_page: Affine, non_printing: bool) -> (Vec<Entry>, Vec<Object>) {
    let symbols = data.doc.symbol_boxes();
    let bounds = |n: &Node| n.visual_bounds_with(&symbols).map(|r| to_page.transform_rect_bbox(r));
    let type_of = SlotType { data, texts, to_page, sizes: HashMap::new(), read: HashMap::new(), left: MAX_TEXT };
    let mut read = Read { bounds: &bounds, type_of, objects: vec![] };
    let entries = read.entries(&data.doc.layers, true, non_printing);
    (entries, read.objects)
}

/// Did a layer of `own`, the layers of the editing data, that the page doesn't draw have art, and has none
/// in `now`, the same layers with the page's art? `added`: the ids of the sublayers in `now` that the editing
/// data doesn't have. `non_printing` as in [`undrawn`].
fn left_empty(own: &[Arc<Node>], now: &[Arc<Node>], added: &HashSet<NodeId>, non_printing: bool) -> bool {
    fn layers(nodes: &[Arc<Node>]) -> impl Iterator<Item = &Arc<Node>> {
        nodes.iter().filter(|n| n.is_layer())
    }
    fn inside(n: &Node) -> &[Arc<Node>] {
        n.children().map_or(&[], Vec::as_slice)
    }
    layers(own).zip(layers(now)).any(|(own, now)| {
        if undrawn(own, non_printing) {
            emptied(own, now, added)
        } else {
            left_empty(inside(own), inside(now), added, non_printing_in(own, non_printing))
        }
    })
}

/// Did the layer `own` or a sublayer of it have art, and has none in `now`, the same layer with other art?
/// `added` as in [`left_empty`].
fn emptied(own: &Node, now: &Node, added: &HashSet<NodeId>) -> bool {
    let sublayers = |n: &Node| n.children().into_iter().flatten().filter(|c| c.is_layer()).cloned().collect::<Vec<_>>();
    let mut same = sublayers(now);
    same.retain(|layer| !added.contains(&layer.id));
    holds_art(own) && !holds_art(now) || sublayers(own).iter().zip(&same).any(|(own, now)| emptied(own, now, added))
}

/// Does the layer `n` or a sublayer of it hold an object?
fn holds_art(n: &Node) -> bool {
    n.children().is_some_and(|c| c.iter().any(|c| !c.is_layer() || holds_art(c)))
}

/// Is `layer` the one the PDF import makes for a page's art outside every layer (`Page 1`)? A layer of the
/// PDF with such a name and settings of its own, such as a clipping path, isn't.
fn is_page_layer(layer: &Node) -> bool {
    let number = layer.name.as_deref().and_then(|n| n.strip_prefix("Page "));
    let (Some(name), NodeKind::Layer { color, .. }) = (&layer.name, &layer.kind) else { return false };
    let mut bare = layer.clone();
    if let Some(children) = bare.children_mut() {
        children.clear();
    }
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) && bare == Node::layer(layer.id, name, *color)
}

/// How many layers `nodes` has, sublayers and hidden ones included.
fn layer_count(nodes: &[Arc<Node>]) -> usize {
    let layers = nodes.iter().filter(|n| n.is_layer());
    layers.map(|l| 1 + l.children().map_or(0, |c| layer_count(c))).sum()
}

/// The document of the editing data → the page, when each has one artboard and they are of the same size
/// in points or in units of one of `units` points.
fn to_page(visible: &Document, data: &Document, units: [f64; 2]) -> Option<Affine> {
    let ([page], [board]) = (visible.artboards.as_slice(), data.artboards.as_slice()) else { return None };
    let (page, board) = (page.rect, board.rect);
    let fits = |k: &f64| {
        k.is_finite() && *k > 0.0 && (board.width() * k - page.width()).abs() <= 0.5 * k && (board.height() * k - page.height()).abs() <= 0.5 * k
    };
    let k = std::iter::once(1.0).chain(units).find(fits)?;
    Some(board_to_page(board, page, k))
}

/// The document of the editing data → the document of the pages, `k` points a unit, with `board` on `page`.
fn board_to_page(board: Rect, page: Rect, k: f64) -> Affine {
    Affine::translate(page.origin().to_vec2()) * Affine::scale(k) * Affine::translate(-board.origin().to_vec2())
}

/// [`to_page`] for each of several artboards, when each document has as many.
fn to_pages(visible: &Document, data: &Document, units: [f64; 2]) -> Option<Vec<Affine>> {
    let (pages, boards) = (&visible.artboards, &data.artboards);
    if pages.len() < 2 || pages.len() != boards.len() {
        return None;
    }
    let pairs = || boards.iter().zip(pages).map(|(board, page)| (board.rect, page.rect));
    let fits = |k: &f64| {
        let same = |a: f64, b: f64| (a * k - b).abs() <= 0.5 * k;
        k.is_finite() && *k > 0.0 && pairs().all(|(board, page)| same(board.width(), page.width()) && same(board.height(), page.height()))
    };
    let k = std::iter::once(1.0).chain(units).find(fits)?;
    Some(pairs().map(|(board, page)| board_to_page(board, page, k)).collect())
}

/// The characters of `text` that a page draws, in lower case: small capitals and capitals can come out of
/// a page as either. Spaces and line ends are left out.
pub(in super::super) fn letters(text: &str) -> Arc<str> {
    text.chars().filter(|c| !c.is_whitespace() && !c.is_control()).flat_map(char::to_lowercase).collect::<String>().into()
}

/// Is `n` a text object of the layers, whose type isn't made?
fn is_slot(n: &Node) -> bool {
    slot_of(n.name.as_deref()).is_some()
}

/// `n` as an object to match. `bounds` gives the box of a node in the page's coordinates, and `slot` the
/// text of a text object of the layers, `None` for one that can't be read. Only drawn descendants
/// contribute artwork and type, with `non_printing` as in [`undrawn`].
fn object_of(n: &Node, bounds: &dyn Fn(&Node) -> Option<Rect>, slot: &mut dyn FnMut(&Node) -> Option<Text>, non_printing: bool) -> Object {
    fn collect(
        n: &Node,
        bounds: &dyn Fn(&Node) -> Option<Rect>,
        slot: &mut dyn FnMut(&Node) -> Option<Text>,
        object: &mut Object,
        non_printing: bool,
    ) {
        if let NodeKind::Text(t) = &n.kind {
            object.texts.push(Text { letters: letters(&t.plain_text()), region: bounds(n) });
        } else if is_slot(n) {
            match slot(n) {
                // The page draws nothing of a text object without characters.
                Some(text) if text.letters.is_empty() => {}
                Some(text) => object.texts.push(text),
                None => object.unread_type = true,
            }
        } else if vectorcraft_pdf::is_glyph_outlines(n) {
            object.unread_type = true;
        } else if let Some(children) = n.children() {
            let non_printing = non_printing_in(n, non_printing);
            for c in children {
                if !undrawn(c, non_printing) {
                    collect(c, bounds, slot, object, non_printing);
                }
            }
        } else if !matches!(n.kind, NodeKind::Path { clipping: true, .. }) {
            object.other_art = true;
        }
    }
    let mut object = Object { bounds: bounds(n), ..Object::default() };
    collect(n, bounds, slot, &mut object, non_printing);
    object
}

/// The type of the text objects of the editing data.
struct SlotType<'a> {
    data: &'a Structure,
    texts: Option<&'a Texts>,
    to_page: Affine,
    sizes: HashMap<u32, Option<usize>>,
    /// The stories read so far, by their numbers, with their [`letters`].
    read: HashMap<u32, Option<(Story, Arc<str>)>>,
    /// The remaining text budget, charged for each object that names a story. An object that exceeds
    /// the budget counts as unread type.
    left: usize,
}

impl SlotType<'_> {
    /// The text of the text object `slot`, a story of the text document, and where its frame of that story
    /// lies.
    fn of(&mut self, slot: &Node) -> Option<Text> {
        let number = slot_of(slot.name.as_deref())??;
        let texts = self.texts?;
        let size = self.sizes.entry(number).or_insert_with(|| texts.story_size(number as usize).map(|(_, size)| size));
        let size = (*size)?;
        self.left = self.left.checked_sub(size)?;
        let story = self.read.entry(number).or_insert_with(|| {
            let story = texts.story(number as usize)?;
            let letters = letters(story.characters());
            Some((story, letters))
        });
        let (story, letters) = story.as_ref()?;
        let to_doc = self.data.to_doc;
        let own = self.data.slot_frames.get(&slot.id).and_then(Option::as_ref);
        let own = own.map(|frame| to_doc.transform_rect_bbox(kurbo::Shape::bounding_box(frame)));
        let center = self.data.template.map(|t| ((t[0] + t[2]) / 2.0, (t[1] + t[3]) / 2.0));
        let region = center.and_then(|center| story.frame_region(slot_frame(slot.name.as_deref()), own, center, to_doc));
        Some(Text { letters: letters.clone(), region: region.map(|r| self.to_page.transform_rect_bbox(r)) })
    }
}

/// The layers of the editing data as they are read for the page's art.
struct Read<'a> {
    /// The box of an object of the layers in the page's coordinates.
    bounds: &'a dyn Fn(&Node) -> Option<Rect>,
    type_of: SlotType<'a>,
    /// The objects that the page draws, in painting order.
    objects: Vec<Object>,
}

impl Read<'_> {
    /// The layers among `nodes`, with the places of the objects that the page draws. `drawn`: the page
    /// draws the layer that holds them. `non_printing` as in [`non_printing_in`].
    fn entries(&mut self, nodes: &[Arc<Node>], drawn: bool, non_printing: bool) -> Vec<Entry> {
        let mut out = vec![];
        for n in nodes {
            let drawn_here = drawn && !undrawn(n, non_printing);
            if n.is_layer() {
                let children = n.children().map_or(&[][..], Vec::as_slice);
                let inside = self.entries(children, drawn_here, non_printing_in(n, non_printing));
                out.push(Entry::Layer(Box::new(without_art(n)), inside));
            } else if drawn_here {
                let object = object_of(n, self.bounds, &mut |slot| self.type_of.of(slot), non_printing);
                self.objects.push(object);
                let is_type = is_slot(n);
                let name = if is_type { self.type_of.data.slot_names.get(&n.id) } else { n.name.as_ref() };
                out.push(Entry::Place { name: name.cloned(), locked: n.locked, is_type });
            }
        }
        out
    }
}

/// The layer `layer` without its art and look, which the page's art already has: its name, visibility,
/// lock and layer options.
fn without_art(layer: &Node) -> Node {
    let mut empty = Node::new(layer.id, layer.kind.clone());
    if let NodeKind::Layer { children, clip, .. } = &mut empty.kind {
        children.clear();
        *clip = false;
    }
    empty.name.clone_from(&layer.name);
    empty.visible = layer.visible;
    empty.locked = layer.locked;
    empty
}

/// The pieces of the pages' art assigned to one object of the layers, each with the index of its page when it
/// lies on the object.
type Pieces = Vec<(Arc<Node>, Option<usize>)>;

/// `entries` with the art of the pages, `pieces` for each place in their order. `id` gives new ids. Pieces of
/// different pages stay apart, so that each can move with its page. Art that
/// lies on an object and has no name takes the object's: the first of it alone when the name is longer than
/// [`MAX_REPEATED_NAME`].
fn filled(entries: Vec<Entry>, pieces: &mut std::vec::IntoIter<Pieces>, id: &mut dyn FnMut() -> NodeId) -> Vec<Arc<Node>> {
    let mut out = vec![];
    for entry in entries {
        match entry {
            Entry::Layer(mut layer, inside) => {
                layer.id = id();
                let art = filled(inside, pieces, id);
                if let Some(children) = layer.children_mut() {
                    *children = art;
                }
                out.push(Arc::new(*layer));
            }
            Entry::Place { mut name, locked, is_type } => {
                let Some(art) = pieces.next() else { continue };
                for run in art.chunk_by(|a, b| !is_type && a.1.is_some() && a.1 == b.1) {
                    let (mut node, fits) = match run {
                        [(node, page)] => (node.clone(), page.is_some()),
                        _ => (Arc::new(Node::group(id(), run.iter().map(|(node, _)| node.clone()).collect())), true),
                    };
                    if fits {
                        if node.name.is_none()
                            && let Some(own) = name.take()
                        {
                            name = (own.len() <= MAX_REPEATED_NAME).then(|| own.clone());
                            Arc::make_mut(&mut node).name = Some(own);
                        }
                        if locked {
                            Arc::make_mut(&mut node).locked = true;
                        }
                    }
                    out.push(node);
                }
            }
        }
    }
    out
}

/// What it costs to put `art` of the page on `object` of the layers: least where their boxes are the same,
/// and 1 or more where the art doesn't lie on it.
fn cost(art: &Object, object: &Object) -> f64 {
    let boxes = match (art.bounds, object.bounds) {
        (Some(art), Some(object)) => {
            let near = object.inflate(REACH, REACH);
            let inside = near.contains_rect(art);
            // Lines without an area are measured with the same margin.
            let share = art.inflate(REACH, REACH).area() / near.area();
            if inside { 0.5 * (1.0 - share.min(1.0)) } else { ELSEWHERE }
        }
        _ => ELSEWHERE,
    };
    if art.other_art { boxes } else { boxes.min(type_cost(art, object)) }
}

/// What it costs to put the type of `art` of the page on `object` of the layers: least where the object has
/// the text of all of it, in the same place. [`ELSEWHERE`] where either has no type.
fn type_cost(art: &Object, object: &Object) -> f64 {
    let holds_type = |o: &Object| o.unread_type || !o.texts.is_empty();
    if !holds_type(art) || !holds_type(object) {
        return ELSEWHERE;
    }
    let away =
        |piece: Option<Rect>, text: &Text| piece.zip(text.region).is_some_and(|(piece, text)| !text.inflate(REACH, REACH).contains(piece.center()));
    let on_object = |piece: &Text| {
        let found = object
            .texts
            .iter()
            .filter(|t| t.letters.contains(&*piece.letters))
            .map(|t| if away(piece.region, t) { TEXT + TEXT_ELSEWHERE } else { TEXT });
        found.fold(if object.unread_type { TYPE } else { ELSEWHERE }, f64::min)
    };
    let unread = if !art.unread_type {
        0.0
    } else if object.unread_type || object.texts.iter().any(|t| !away(art.bounds, t)) {
        TYPE
    } else {
        ELSEWHERE
    };
    art.texts.iter().map(on_object).fold(unread, f64::max)
}

/// How much [`in_order`] searches for the type of `art` in that of `objects`, counted as for [`MAX_SEARCHED`].
fn searched(art: &[Object], objects: &[Object]) -> usize {
    let (bytes, regions) = objects
        .iter()
        .flat_map(|o| &o.texts)
        .fold((0_usize, 0_usize), |(bytes, regions), t| (bytes.saturating_add(t.letters.len().saturating_add(1)), regions.saturating_add(1)));
    let text_searches = art.iter().map(|a| a.texts.len()).fold(0, usize::saturating_add);
    let region_scans = art.iter().filter(|a| a.unread_type).count();
    bytes.saturating_mul(text_searches).saturating_add(regions.saturating_mul(region_scans))
}

/// The object of the layers for each of the page's `art`, both in painting order, and whether the art lies
/// on it. An object never comes before that of the art under it. `None` when there is nothing to match or
/// too much, or when over a quarter of the art doesn't lie on its object.
fn in_order(art: &[Object], objects: &[Object]) -> Option<Vec<(usize, bool)>> {
    /// The art under this one is on the same object.
    const SAME: u8 = 1;
    /// It costs less to leave this object out than to end at it.
    const PASSED: u8 = 2;
    let width = objects.len();
    if art.is_empty() || width == 0 || art.len().checked_mul(width).is_none_or(|n| n > MAX_PAIRS) {
        return None;
    }
    if searched(art, objects) > MAX_SEARCHED {
        return None;
    }
    let mut steps = vec![0_u8; art.len() * width];
    // The least cost with the art so far ending on each object, and on it or one before it.
    let mut on = vec![f64::INFINITY; width];
    let mut up_to: Vec<f64> = vec![];
    for (a, row) in art.iter().zip(steps.chunks_exact_mut(width)) {
        if vectorcraft_doc::cancel::is_cancelled() {
            return None;
        }
        // Before the first art, every object passed was left out.
        let first = up_to.is_empty();
        let mut now = Vec::with_capacity(width);
        let (mut before, mut least) = (if first { 0.0 } else { f64::INFINITY }, f64::INFINITY);
        for (j, ((object, on), step)) in objects.iter().zip(&mut on).zip(row).enumerate() {
            let same = *on <= before;
            *on = cost(a, object) + if same { *on } else { before };
            let passed = least + LEFT_OUT < *on;
            least = if passed { least + LEFT_OUT } else { *on };
            *step = if same { SAME } else { 0 } | if passed { PASSED } else { 0 };
            now.push(least);
            before = if first { before + LEFT_OUT } else { up_to.get(j).copied().unwrap_or(f64::INFINITY) };
        }
        up_to = now;
    }
    // Back from the last art, whose objects after it are left out.
    let mut matched = Vec::with_capacity(art.len());
    let (mut j, mut passing) = (width - 1, true);
    for (a, row) in art.iter().zip(steps.chunks_exact(width)).rev() {
        while passing && row.get(j)? & PASSED != 0 {
            j = j.checked_sub(1)?;
        }
        matched.push((j, cost(a, objects.get(j)?) < 1.0));
        passing = row.get(j)? & SAME == 0;
        if passing {
            // The first art has none under it.
            j = j.saturating_sub(1);
        }
    }
    matched.reverse();
    let elsewhere = matched.iter().filter(|(_, fits)| !fits).count();
    (elsewhere * 4 <= art.len()).then_some(matched)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(x0: f64, y0: f64, x1: f64, y1: f64) -> Object {
        Object { bounds: Some(Rect::new(x0, y0, x1, y1)), ..Object::default() }
    }

    /// Glyphs of the page kept as outlines.
    fn type_at(x: f64) -> Object {
        Object { unread_type: true, ..object(x, 0.0, x + 10.0, 10.0) }
    }

    /// A text object of the layers whose text can't be read.
    fn slot() -> Object {
        Object { unread_type: true, ..Object::default() }
    }

    /// A text object with `text`, in a box 10 points high at `y` when that is known.
    fn text(text: &str, y: Option<f64>) -> Object {
        let region = y.map(|y| Rect::new(0.0, y, 50.0, y + 10.0));
        Object { texts: vec![Text { letters: letters(text), region }], ..Object::default() }
    }

    fn places(art: &[Object], objects: &[Object]) -> Option<Vec<usize>> {
        in_order(art, objects).map(|m| m.into_iter().map(|(place, _)| place).collect())
    }

    /// Small art over a background as large as the page goes to the object it is a piece of, and pieces
    /// of one object stay together.
    #[test]
    fn art_goes_to_the_closest_object_in_painting_order() {
        let objects = [object(0.0, 0.0, 100.0, 100.0), object(10.0, 10.0, 30.0, 20.0), object(60.0, 60.0, 80.0, 80.0)];
        let art = [object(0.0, 0.0, 100.0, 100.0), object(10.0, 10.0, 20.0, 20.0), object(20.0, 10.0, 30.0, 20.0), object(60.0, 60.0, 80.0, 80.0)];
        assert_eq!(places(&art, &objects), Some(vec![0, 1, 1, 2]));
    }

    /// Two objects in one place each take one of the page's two, and an object that the page left out takes
    /// none.
    #[test]
    fn stacked_objects_take_one_each_and_one_left_out_takes_none() {
        let same = || object(10.0, 10.0, 20.0, 20.0);
        assert_eq!(places(&[same(), same()], &[same(), same()]), Some(vec![0, 1]));
        let objects = [same(), object(40.0, 40.0, 50.0, 50.0), object(70.0, 70.0, 80.0, 80.0)];
        assert_eq!(places(&[same(), object(70.0, 70.0, 80.0, 80.0)], &objects), Some(vec![0, 2]));
        assert_eq!(places(&[object(70.0, 70.0, 80.0, 80.0)], &objects), Some(vec![2]));
    }

    /// Text objects have no box yet: the page's type goes to them by the order of the art round it.
    #[test]
    fn type_goes_to_the_text_objects_in_order() {
        let objects = [slot(), object(20.0, 20.0, 30.0, 30.0), slot(), slot()];
        let art = [type_at(0.0), object(20.0, 20.0, 30.0, 30.0), type_at(50.0), type_at(70.0)];
        assert_eq!(places(&art, &objects), Some(vec![0, 1, 2, 3]));
    }

    /// The lines that the page draws of a text object stay with it, whether its text tells them apart from
    /// the next one's or only where they lie does.
    #[test]
    fn lines_go_to_the_text_object_that_has_them() {
        let objects = [text("First line\rSecond LINE\r", None), text("Third\r", None)];
        let art = [text("First line", Some(0.0)), text("second line", Some(20.0)), text("Third", Some(40.0))];
        assert_eq!(places(&art, &objects), Some(vec![0, 0, 1]));
        let art = [text("First", Some(0.0)), text("Third", Some(20.0)), text("Third", Some(40.0))];
        assert_eq!(places(&art, &objects), Some(vec![0, 1, 1]));
        let objects = [text("Name\r", Some(0.0)), text("Name\r", Some(40.0))];
        let art = [text("Na", Some(0.0)), text("me", Some(0.0)), text("Name", Some(40.0))];
        assert_eq!(places(&art, &objects), Some(vec![0, 0, 1]));
        let art = [text("Name", Some(0.0)), text("Na", Some(40.0)), text("me", Some(40.0))];
        assert_eq!(places(&art, &objects), Some(vec![0, 1, 1]));
    }

    #[test]
    fn group_with_only_hidden_text_has_no_type() {
        let label = vectorcraft_doc::TextObject::point(craft_geom::Point::new(0.0, 10.0), "Label", vectorcraft_doc::CharStyle::default());
        let mut label = Node::new(NodeId(1), NodeKind::Text(Box::new(label)));
        label.visible = false;
        let group = Node::group(NodeId(2), vec![Arc::new(label)]);
        let object = object_of(&group, &|_| None, &mut |_| None, false);
        assert!(object.texts.is_empty() && !object.unread_type);
    }

    #[test]
    fn matching_text_can_place_a_clipped_label_but_not_a_group_with_other_art() {
        let label = vectorcraft_doc::TextObject::point(craft_geom::Point::new(0.0, 10.0), "Label", vectorcraft_doc::CharStyle::default());
        let label = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(label))));
        let bounds = Rect::new(0.0, 0.0, 50.0, 10.0);
        let mut path = Node::path(NodeId(2), craft_geom::shapes::rectangle(bounds), Default::default());
        let target = Object { bounds: Some(Rect::new(0.0, 0.0, 10.0, 10.0)), ..text("Label", Some(0.0)) };
        let page = |path| {
            let group = Node::group(NodeId(3), vec![Arc::new(path), label.clone()]);
            object_of(&group, &|_| Some(bounds), &mut |_| None, false)
        };
        assert_eq!(in_order(&[page(path.clone())], std::slice::from_ref(&target)), None);
        path.set_clipping_path(true);
        assert_eq!(in_order(&[page(path)], &[target]), Some(vec![(0, true)]));
    }

    /// Glyphs kept as outlines go to the text object that lies where they are.
    #[test]
    fn outlines_go_to_the_text_object_they_lie_in() {
        let objects = [text("A", Some(0.0)), text("B", Some(40.0))];
        assert_eq!(places(&[type_at(0.0)], &objects), Some(vec![0]));
        let second = Object { unread_type: true, ..object(0.0, 40.0, 10.0, 50.0) };
        assert_eq!(places(&[second], &objects), Some(vec![1]));
    }

    #[test]
    fn outlines_outside_known_text_regions_miss_but_an_unknown_region_can_match() {
        let mut target = text("A", Some(0.0));
        target.texts.extend(text("B", Some(40.0)).texts);
        let outlines = [type_at(80.0)];
        assert_eq!(in_order(&outlines, std::slice::from_ref(&target)), None);
        target.texts.extend(text("C", None).texts);
        assert_eq!(in_order(&outlines, &[target]), Some(vec![(0, true)]));
    }

    #[test]
    fn outlined_type_region_checks_share_the_text_search_limit() {
        const SEARCHES: usize = 256;
        let objects = [text(&"a".repeat(MAX_SEARCHED / SEARCHES - 1), Some(0.0))];
        let mut art: Vec<_> = (0..SEARCHES).map(|_| text("a", Some(0.0))).collect();
        assert!(in_order(&art, &objects).is_some());
        art.push(type_at(0.0));
        assert!(in_order(&art, &objects).is_none());
    }

    /// Type that no text object has isn't on any of them.
    #[test]
    fn type_of_another_text_lies_on_no_text_object() {
        assert_eq!(in_order(&[text("Other", None)], &[text("Name\r", None)]), None);
        assert_eq!(in_order(&[text("Other", None)], &[slot()]), Some(vec![(0, true)]));
    }

    /// One object of the page in four may lie on no object of the layers; it goes to the one that its
    /// neighbors leave free. With more, nothing is matched.
    #[test]
    fn art_that_lies_on_no_object_is_allowed_for_a_quarter() {
        let row = |x: f64| object(x, 0.0, x + 10.0, 10.0);
        let objects = [row(0.0), row(20.0), row(40.0), row(60.0)];
        let art = [row(0.0), object(20.0, 80.0, 30.0, 90.0), row(40.0), row(60.0)];
        assert_eq!(in_order(&art, &objects), Some(vec![(0, true), (1, false), (2, true), (3, true)]));
        let art = [row(0.0), object(20.0, 80.0, 30.0, 90.0), object(40.0, 80.0, 50.0, 90.0), row(60.0)];
        assert_eq!(in_order(&art, &objects), None);
    }

    #[test]
    fn unmatched_piece_splits_matched_runs_in_painting_order() {
        let mut doc = Document::new(100.0, 100.0);
        let ids = std::array::from_fn::<_, 4, _>(|_| doc.alloc_id());
        let art = ids.into_iter().zip([true, true, false, true]).map(|(id, fits)| {
            let mut node = Node::path(id, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            if !fits {
                node.name = Some("Page piece".into());
            }
            (Arc::new(node), fits.then_some(0))
        });
        let entries = vec![Entry::Place { name: Some("Object".into()), locked: true, is_type: false }];
        let out = filled(entries, &mut vec![art.collect()].into_iter(), &mut || doc.alloc_id());

        let [group, unmatched, single] = out.as_slice() else { panic!("expected a group and two paths") };
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        assert!(!ids.contains(&group.id));
        let children: Vec<_> = group.children().unwrap().iter().map(|node| node.id).collect();
        assert_eq!(children, ids[..2]);
        assert_eq!(unmatched.id, ids[2]);
        assert!(unmatched.name.as_deref() == Some("Page piece") && !unmatched.locked);
        assert_eq!(single.id, ids[3]);
        assert!(matches!(single.kind, NodeKind::Path { .. }));
        for matched in [group, single] {
            assert_eq!(matched.name.as_deref(), Some("Object"));
            assert!(matched.locked);
        }
    }

    /// The pieces of a text object stay apart, and each that lies on it and has no name takes its name. A
    /// very long name goes to the first of them alone.
    #[test]
    fn the_pieces_of_a_text_object_take_its_name() {
        let mut doc = Document::new(100.0, 100.0);
        for (name, repeats) in [("Title".to_string(), true), ("a".repeat(MAX_REPEATED_NAME), true), ("a".repeat(MAX_REPEATED_NAME + 1), false)] {
            let pieces = [(None, true), (None, false), (Some("Page piece"), true), (None, true)].map(|(own, fits)| {
                let mut node = Node::group(doc.alloc_id(), vec![]);
                node.name = own.map(String::from);
                (Arc::new(node), fits.then_some(0))
            });
            let entries = vec![Entry::Place { name: Some(name.clone()), locked: false, is_type: true }];
            let out = filled(entries, &mut vec![pieces.to_vec()].into_iter(), &mut || doc.alloc_id());
            let names: Vec<_> = out.iter().map(|n| n.name.as_deref()).collect();
            let name = name.as_str();
            assert_eq!(names, [Some(name), None, Some("Page piece"), repeats.then_some(name)], "{} bytes", name.len());
        }
    }

    /// A hidden layer counts as left empty when one of its sublayers has lost its art, though another has art. A
    /// sublayer that the file doesn't have doesn't count for the file's one in its place.
    #[test]
    fn a_hidden_layer_with_one_empty_sublayer_is_left_empty() {
        let layer = |name: &str, children: Vec<Arc<Node>>| {
            let mut layer = Node::layer(NodeId(1), name, vectorcraft_doc::LayerColor::Preset(0));
            layer.visible = name != "Hidden";
            *layer.children_mut().unwrap() = children;
            Arc::new(layer)
        };
        let art = || vec![Arc::new(Node::group(NodeId(2), vec![]))];
        let hidden = |second| [layer("Hidden", vec![layer("A", art()), layer("B", second)])];
        let none = HashSet::new();
        assert!(left_empty(&hidden(art()), &hidden(vec![]), &none, false));
        assert!(!left_empty(&hidden(art()), &hidden(art()), &none, false));
        assert!(!left_empty(&hidden(vec![]), &hidden(vec![]), &none, false), "a sublayer that never had art");
        let mut extra = Node::clone(&layer("Extra", art()));
        extra.id = NodeId(3);
        let extra = Arc::new(extra);
        for (second, empty) in [(vec![], true), (art(), false)] {
            let now = [layer("Hidden", vec![extra.clone(), layer("A", art()), layer("B", second)])];
            assert_eq!(left_empty(&hidden(art()), &now, &HashSet::from([NodeId(3)]), false), empty, "another sublayer below the file's");
        }
    }

    /// The pieces that each page draws of an object form a group of their own.
    #[test]
    fn the_pieces_of_an_object_on_two_pages_stay_apart() {
        let mut doc = Document::new(100.0, 100.0);
        let pieces = [0, 0, 1, 1].map(|page| (Arc::new(Node::group(doc.alloc_id(), vec![])), Some(page)));
        let entries = vec![Entry::Place { name: None, locked: false, is_type: false }];
        let out = filled(entries, &mut vec![pieces.to_vec()].into_iter(), &mut || doc.alloc_id());
        assert_eq!(out.iter().map(|n| n.children().map_or(0, Vec::len)).collect::<Vec<_>>(), [2, 2]);
    }

    #[test]
    fn nothing_is_matched_without_art_or_objects_or_with_too_much() {
        let one = || object(0.0, 0.0, 10.0, 10.0);
        assert_eq!(in_order(&[], &[one()]), None);
        assert_eq!(in_order(&[one()], &[]), None);
        let many: Vec<Object> = (0..=4000).map(|_| one()).collect();
        assert_eq!(in_order(&many, &many), None);
    }

    /// Only the layers the PDF import names for a page are taken for them.
    #[test]
    fn only_a_layer_named_for_a_page_is_the_pages() {
        let named = |name: &str| is_page_layer(&Node::layer(NodeId(1), name, vectorcraft_doc::LayerColor::Preset(0)));
        assert!(named("Page 1") && named("Page 12"));
        assert!(!named("Layer 1") && !named("Page ") && !named("Page 1 (unsorted)") && !named("Page one"));
        let mut clipping = Node::layer(NodeId(1), "Page 1", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { clip, .. } = &mut clipping.kind {
            *clip = true;
        }
        assert!(!is_page_layer(&clipping), "a layer of the PDF with its own settings");
    }
}
