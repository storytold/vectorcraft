//! How far the art of placed files can paint past the boxes that the files are placed by. An effect on a
//! layer of a file, the distorted copies of a Repeater and brush art can put art there, while
//! [`Node::visual_bounds_with`] measures a placed file by its box. An exporter leaves this room before it
//! decides that nothing of an object shows.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::ControlFlow::{Break, Continue};
use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes, union_opt};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::pattern::art_size;
use vectorcraft_doc::symbol_overrides::instance_art;
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, PlacedDocument, SymbolBoxes, live};

/// Most objects inside one another, as instances in the art of symbols and files, that
/// [`with_outlying_files_as_art`] makes the art of.
const MAX_NESTED_ART: usize = 8;

/// Most objects and anchors made to measure the files in all the pattern tiles of a document
/// ([`measure_tiles`]). One object that shows files takes at most [`crate::MAX_LOOKED_AT`] of them.
const MAX_TILE_ART: usize = 8 * crate::MAX_LOOKED_AT;

/// What the art of a file paints, in the coordinates of the file.
#[derive(Clone, Copy)]
struct FileArt {
    /// The artboard or art bounds that the file is placed by.
    frame: Rect,
    /// The box that the art paints in.
    painted: Rect,
    /// The farthest that a stroke in the art reaches past its path ([`farthest_stroke`]).
    strokes: f64,
}

/// What [`FileArt::painted`] holds.
#[derive(Clone, Copy, PartialEq)]
enum Room {
    /// The fills and strokes of the art, as [`Node::visual_bounds_with`] measures them.
    Drawn,
    /// The room that brush art and letters can take past their paths and frames too.
    Most,
}

/// How far the art of the file placed by `p` can paint past the box of `p`, on the farthest side. 0 unless
/// the document has that file mounted ([`vectorcraft_doc::Document::with_placed_art`]). The live effects in
/// the brush art of the file are left out, as [`crate::BrushArtBaker::reach`] measures them for the whole
/// placed document.
pub(crate) fn file_reach(symbols: &SymbolBoxes, p: &PlacedDocument) -> f64 {
    past_own_box(symbols, p, Room::Most)
}

fn past_own_box(symbols: &SymbolBoxes, p: &PlacedDocument, room: Room) -> f64 {
    crate::past_box(file_box(symbols, p, room), Some(p.bounds()))
}

/// A box that holds what `n` paints with the art of the files placed in it, when that art can paint past the
/// boxes that the files are placed by, and `None` when it can't. Of a placed document it is the box of its
/// art, without the room for brush art and letters. Of any other object it is the visual box, grown on each
/// side by the most that the art of a file can paint past it ([`crate::type_reach_within`]).
pub fn file_art_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if let NodeKind::PlacedDocument(p) = &n.kind {
        return file_box(symbols, p, Room::Drawn).filter(|&b| crate::past_box(Some(b), Some(p.bounds())) > 0.0);
    }
    if !shows_art_past_box(symbols, n) {
        return None;
    }
    let reach = crate::type_reach_within(symbols, n);
    n.visual_bounds_with(symbols).map(|b| b.inflate(reach, reach))
}

/// `doc` for a caller that picks or sizes pages by what it draws. Each object in it that shows a placed file
/// whose art can paint past the box that the file is placed by ([`file_art_box`]) is the art that the object
/// draws, so the pieces of that art count where they are, and the box does not. At most `left` objects and
/// anchors are made for that art. Type, and an object whose art does not fit, count everywhere in their
/// [`file_art_box`]. Besides that box, a placed file counts in the boxes that `beside` gives for it, which get
/// the effects on the file, and any other object is in the document as it was, for what it paints past the box.
pub fn with_outlying_files_as_art<'a>(doc: &'a Document, mut left: usize, beside: &dyn Fn(&Node) -> Vec<Rect>) -> Cow<'a, Document> {
    let mut shown = Cow::Borrowed(doc);
    if doc.has_placed() {
        let symbols = doc.symbol_boxes();
        for (at, layer) in doc.layers.iter().enumerate() {
            if let Some(layer) = files_as_art(&symbols, layer, 0, &mut left, beside) {
                shown.to_mut().layers[at] = Arc::new(layer);
            }
        }
    }
    shown
}

/// The box of the letters of `n`, which can paint past the box of its frame or path ([`crate::glyphs_box`]). Of a
/// placed file that the document has mounted, it is the box of the letters that show in its art, without those
/// in clip groups, symbols and live objects. `None` for type in perspective and for any other object.
pub fn letters_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    match &n.kind {
        NodeKind::Text(t) if n.projection().is_none() => crate::glyphs_box(symbols, t, n.appearance.outset()),
        NodeKind::PlacedDocument(p) => {
            let doc = symbols.document();
            let xf = p.art_xf(doc.mounted_placement(p)?.frame)?;
            let in_file = || doc.placed_art_of(&p.key).and_then(|art| letters_in(symbols, &art));
            kept_by_file(symbols, "placed file letters", &p.key, in_file).map(|b| xf.transform_rect_bbox(b))
        }
        _ => None,
    }
}

/// The box of the letters that show in `n`, in the coordinates of `n` ([`letters_box`]).
fn letters_in(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if !n.visible || n.opacity <= 0.0 || n.is_template() || n.clips() {
        return None;
    }
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return letters_box(symbols, n) };
    children.iter().fold(None, |letters, c| union_opt(letters, letters_in(symbols, c)))
}

/// Sets where the placed files in the pattern tiles of `doc` paint past the boxes that they are placed by
/// ([`vectorcraft_doc::PatternDef::file_art`]), which the copies of a tile are chosen by. At most
/// [`MAX_TILE_ART`] objects and anchors are made for all the patterns. An object whose art does not fit in
/// that counts in its [`file_art_box`].
pub(crate) fn measure_tiles(doc: &mut Document) {
    let measured: Vec<Option<Rect>> = {
        let symbols = doc.symbol_boxes();
        let mut left = MAX_TILE_ART;
        doc.patterns.iter().map(|p| tile_file_art(&symbols, &p.art, &mut left)).collect()
    };
    for (pattern, art) in doc.patterns.iter_mut().zip(measured) {
        pattern.file_art = art;
    }
}

/// The box of what the files in `art`, objects of a tile, paint, where their art passes the boxes that they are
/// placed by. The members of a plain group count each on their own, so that other art in the group adds nothing.
fn tile_file_art(symbols: &SymbolBoxes, art: &[Arc<Node>], left: &mut usize) -> Option<Rect> {
    let plain = |n: &Node| n.visible && !n.is_template() && !n.is_clipping_path() && !live::is_drawn_live(n) && !n.clips();
    art.iter().fold(None, |bounds, n| {
        let painted = match n.children() {
            Some(children) if plain(n) => tile_file_art(symbols, children, left),
            _ => files_as_art(symbols, n, 0, left, &|_| vec![]).and_then(|art| art.visual_bounds_with(symbols)),
        };
        union_opt(bounds, painted)
    })
}

/// `n`, inside `depth` objects whose art was made, as [`with_outlying_files_as_art`] has it. `None` when nothing
/// in it changes.
fn files_as_art(symbols: &SymbolBoxes, n: &Node, depth: usize, left: &mut usize, beside: &dyn Fn(&Node) -> Vec<Rect>) -> Option<Node> {
    // A placed file clips by its box.
    if !n.visible || n.is_template() || n.is_clipping_path() {
        return None;
    }
    if live::is_drawn_live(n) || matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Text(_)) {
        if !shows_art_past_box(symbols, n) {
            return None;
        }
        let art = if depth < MAX_NESTED_ART && *left > 0 {
            let most = (*left).min(crate::MAX_LOOKED_AT);
            let mut rest = most;
            let art = drawn_art(symbols, n, &mut rest);
            *left -= most - rest;
            art
        } else {
            None
        };
        return match art {
            // The instances in that art are not expanded yet.
            Some(art) => Some(files_as_art(symbols, &art, depth + 1, left, beside).unwrap_or(art)),
            None => file_art_box(symbols, n).map(|room| in_its_room(n, room, beside)),
        };
    }
    let mut copy = None;
    let clip = n.clipping_path_index();
    for (at, child) in n.children()?.iter().enumerate() {
        if Some(at) != clip
            && let Some(child) = files_as_art(symbols, child, depth, left, beside)
            && let Some(children) = copy.get_or_insert_with(|| n.clone()).children_mut()
        {
            children[at] = Arc::new(child);
        }
    }
    copy
}

/// The art that `n` draws, a live object or an instance of a symbol, in a group with the transparency, opacity
/// mask and effects of `n`. What is made for it comes off `left`. `None` when it does not fit, and for other
/// objects.
fn drawn_art(symbols: &SymbolBoxes, n: &Node, left: &mut usize) -> Option<Node> {
    let mut group = match &n.kind {
        NodeKind::SymbolInstance { symbol, xf } => symbol_art(symbols, n, symbol, *xf, left)?,
        _ if live::is_drawn_live(n) => {
            let Some(art) = crate::live::expand_live_deep_to_measure(symbols.document(), n, left) else {
                // Art was made before it turned out not to fit.
                *left = 0;
                return None;
            };
            art
        }
        _ => return None,
    };
    group.take_effects_as_group(n);
    Some(group)
}

/// The art of the symbol `name` that its instance `n` places by `xf`, for [`drawn_art`]. `None` also for an
/// instance in perspective, which does not draw its art flat.
fn symbol_art(symbols: &SymbolBoxes, n: &Node, name: &str, xf: Affine, left: &mut usize) -> Option<Node> {
    if n.projection().is_some() {
        return None;
    }
    let art = &symbols.symbol(name)?.art;
    let size = *symbols.kept("objects and anchors", name, || art_size(art));
    *left = left.checked_sub(size)?;
    // The 9-slice guides of a symbol cut its art into more objects, and their paths at more anchors.
    let most = size.saturating_add(*left) as u64;
    let mut placed = symbols.document().place_symbol_art_reserving(name, &instance_art(art, n), xf, |sliced| sliced <= most)?;
    let Some(rest) = left.checked_sub(art_size(&placed).saturating_sub(size)) else {
        *left = 0;
        return None;
    };
    *left = rest;
    // An instance draws the art of its symbol also when the root of that art is hidden.
    placed.visible = true;
    Some(live::expanded_group_with_children(n, vec![placed]))
}

/// `n`, whose art is not made, as [`with_outlying_files_as_art`] has it. `room` is its [`file_art_box`].
fn in_its_room(n: &Node, room: Rect, beside: &dyn Fn(&Node) -> Vec<Rect>) -> Node {
    let mut boxes = vec![room];
    if !matches!(n.kind, NodeKind::PlacedDocument(_)) {
        return Node::group(n.id, vec![Arc::new(filled(n, boxes)), Arc::new(n.clone())]);
    }
    boxes.extend(beside(n));
    filled(n, boxes)
}

/// `n` as filled `boxes`, with its transparency, opacity mask and effects.
fn filled(n: &Node, boxes: Vec<Rect>) -> Node {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let boxes = boxes.into_iter().map(|b| Node::path(n.id, shapes::rectangle(b), look.clone())).collect();
    let mut group = live::expanded_group_with_children(n, boxes);
    group.take_effects_as_group(n);
    group
}

/// Does `n` show a placed file whose art paints past its box: itself, in an object in it, or in the art of a
/// symbol that one of them shows?
fn shows_art_past_box(symbols: &SymbolBoxes, n: &Node) -> bool {
    let in_symbol = |name: &str| {
        let measure = || symbols.measure_art(name, |art| if shows_art_past_box(symbols, art) { 1.0 } else { 0.0 });
        symbols.measured_width("placed file past its box", name, measure).is_some_and(|past| past > 0.0)
    };
    let found = n.try_walk(&mut |c| {
        let past = match &c.kind {
            NodeKind::PlacedDocument(p) => past_own_box(symbols, p, Room::Drawn) > 0.0,
            NodeKind::SymbolInstance { symbol, .. } => in_symbol(symbol),
            NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|art| in_symbol(&art.symbol)),
            _ => false,
        };
        if past { Break(()) } else { Continue(()) }
    });
    found.is_break()
}

/// The box that the art of the file placed by `p` paints in, where `p` places it.
fn file_box(symbols: &SymbolBoxes, p: &PlacedDocument, room: Room) -> Option<Rect> {
    let art = file_art(symbols, p, room)?;
    let xf = p.art_xf(art.frame)?;
    // Strokes scale by the mean of the placement, which is more than the box grows by on the axis that the
    // placement stretches least.
    let (stretch, area) = (max_stretch(xf), xf.determinant().abs());
    let least = if stretch > 0.0 { area / stretch } else { 0.0 };
    let uneven = art.strokes * (area.sqrt() - least).max(0.0);
    Some(xf.transform_rect_bbox(art.painted).inflate(uneven, uneven)).filter(|b| b.is_finite())
}

/// The art of the file placed by `p`, measured once for `symbols` and the boxes made from them.
fn file_art(symbols: &SymbolBoxes, p: &PlacedDocument, room: Room) -> Option<FileArt> {
    let kind = if room == Room::Most { "placed file reach" } else { "placed file art" };
    kept_by_file(symbols, kind, &p.key, || measure(symbols, p, room))
}

/// What `measure` gives for the file `key`, made once for `symbols` and the boxes made from them for each `kind`,
/// which names what `measure` makes. `None` also for `key` in `measure` itself.
fn kept_by_file<T: Copy + 'static>(symbols: &SymbolBoxes, kind: &'static str, key: &str, measure: impl FnOnce() -> Option<T>) -> Option<T> {
    let measured = symbols.kept(kind, "", RefCell::<HashMap<String, Option<T>>>::default);
    let known = measured.borrow().get(key).copied();
    if let Some(known) = known {
        return known;
    }
    // Kept from here on, so that a file that is placed in itself is not measured without end.
    measured.borrow_mut().insert(key.to_owned(), None);
    let value = measure();
    measured.borrow_mut().insert(key.to_owned(), value);
    value
}

fn measure(symbols: &SymbolBoxes, p: &PlacedDocument, room: Room) -> Option<FileArt> {
    let doc = symbols.document();
    let frame = doc.mounted_placement(p)?.frame;
    let art = doc.placed_art_of(&p.key)?;
    let boxes = symbols.unmeasured();
    let painted = if room == Room::Drawn {
        union_opt(art.visual_bounds_with(&boxes), file_art_box(&boxes, &art))?
    } else {
        let roomy = symbols.unmeasured().quick().with_brush_art(vectorcraft_brush::instance_reach);
        // test-lint: allow brush-reach the exporters add the live effects in the brush art of the whole object
        let reach = vectorcraft_brush::reach_within(&roomy, &art) + crate::type_reach_within(&roomy, &art);
        art.visual_bounds_with(&roomy)?.inflate(reach, reach)
    };
    Some(FileArt { frame, painted, strokes: farthest_stroke(&boxes, &art) })
}

/// The farthest that a stroke reaches past its path: of `n`, of the objects in it and of the art of the
/// symbols and placed files that they show.
fn farthest_stroke(symbols: &SymbolBoxes, n: &Node) -> f64 {
    let mut farthest = 0.0_f64;
    n.walk(&mut |c| {
        let inside = match &c.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let measure = || symbols.measure_art(symbol, |art| farthest_stroke(symbols, art));
                symbols.measured_width("farthest stroke", symbol, measure).unwrap_or(0.0) * c.art_stroke_scale().max(1.0)
            }
            NodeKind::PlacedDocument(p) => {
                let placed = file_art(symbols, p, Room::Drawn).and_then(|art| Some(art.strokes * max_stretch(p.art_xf(art.frame)?)));
                placed.unwrap_or(0.0)
            }
            _ => 0.0,
        };
        farthest = farthest.max(c.appearance.outset()).max(inside);
    });
    farthest
}
