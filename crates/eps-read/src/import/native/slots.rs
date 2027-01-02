use super::build::MADE;
use super::{AppearanceItem, Arc, BTreeSet, BlendMode, Document, Node, NodeId, NodeKind, PathData, Point, Rect, ai, slot_of};
use crate::import::graphics::{self, LINE_OUTLINE, STROKED_FILL};
use std::collections::HashMap;
use vectorcraft_doc::text::{FileFont, FileFonts, MAX_FILE_FONTS};
use vectorcraft_pdf::ArtPages;

/// The notes that say the import left out something the file has (see [`is_loss`]).
pub(super) const TEXT_LEFT_OUT: &str = "text objects whose type couldn't be read from the file's text document or its page are left out";

/// The same for a file without a page to take shown type from.
pub(super) const TYPE_LEFT_OUT: &str = "text objects of kinds VectorCraft doesn't read from the file's text document yet are left out";

pub(super) const ART_LEFT_OUT: &str = "hidden layers have art this can't read";

/// Art of layers that show, left out of a file that opens without its page. What it is follows.
pub(crate) const SHOWN_ART_LEFT_OUT: &str = "art VectorCraft can't read from the file yet is left out";

/// Symbols with type that isn't made, or that is to come in as outlines, and those that hold an instance
/// of one, left out. Their names follow.
pub(crate) const SYMBOLS_LEFT_OUT: &str = "symbols with type that wasn't made from the file's text document are left out";

/// The page's type that no text object takes, left out.
pub(super) const PAGE_TYPE_LEFT_OUT: &str = "some of the page's type has no text object in the layers, so it is left out";

/// The page's type, too much to check against the text objects (it may have some that none takes).
pub(super) const PAGE_TYPE_UNCHECKED: &str =
    "the page's type wasn't checked against the text objects, as there is too much of it: some of it may have no text object";

pub(crate) const LAYERS_UNREAD: &str = "the file's layers weren't read";

/// Objects of the layers replaced with the page's art where they drew differently from it,
/// followed by the layers they are on.
pub(super) const DREW_DIFFERENTLY: &str = "objects that drew differently from the file's own page came in as its art";

/// Objects of the layers that the page leaves out, in data that doesn't say which objects are
/// hidden, followed by the layers they are on.
pub(super) const SHOWN_NOT_ON_PAGE: &str =
    "objects that the file's own page doesn't draw came in shown, as the file doesn't say whether they are hidden";

/// What the notes of parts left out say before a count, a type or names ([`is_loss`]).
const PARTS_LEFT_OUT: [&str; 4] = [
    SYMBOLS_LEFT_OUT,
    "art in a part of the file that VectorCraft doesn't know",
    "patterns in placed PDFs are left out",
    "spot inks of placed PDFs past the first",
];

/// What the other notes of the page's program, the text document, the symbols and the text frames start with
/// that say something of the file is left out or opens changed ([`is_loss`]).
const READER_LOSSES: [&str; 18] = [
    ai::SWATCH_NAMES_SHORTENED,
    ai::TYPE_PAINTS_LEFT_OUT,
    crate::symbol_guides::UNREAD,
    super::build::CLIPPING_FRAME_UNPAINTED,
    super::build::DEEP_FRAME_UNPAINTED,
    super::layers::INK_LINKS_LOST,
    super::layers::INK_NAMES_SHORT,
    crate::import::ate::KINSOKU_SETS_LEFT_OUT,
    crate::import::ate::MOJIKUMI_SETS_LEFT_OUT,
    crate::import::ate::PARA_STYLES_LEFT_OUT,
    crate::import::data::IMAGE_UNREAD,
    crate::import::data::LOST_CMYK,
    crate::import::data::LOST_INKS,
    crate::import::data::REDUCED,
    crate::import::data::TOO_LARGE,
    crate::import::shading::TOO_MANY_PATCHES,
    graphics::TRANSFER_UNREAD,
    graphics::UNKNOWN_SHADINGS,
];

/// Does this import note say that the file has something the document doesn't (hidden text, art or
/// layers that could not be read, opacity masks left out of objects that are painted, effects left out of
/// single paths of compound paths, whatever one of the limits leaves out, the ends of long font
/// and swatch names, settings, frames and patterns of type, images, shadings and other art that isn't
/// read, graphic styles or parts of them, the look of type whose art style wasn't read, an effect that
/// isn't read and has no drawing, glyphs of a font it carries that aren't drawn, characters in a CMap
/// VectorCraft doesn't have, which can be other ones in the document, characters left out of the document,
/// brushes left out or without some of their settings, the data of graphs that come in as plain art,
/// variables, the spot inks or the full size of images, the full names of spot inks, the included bytes of
/// placed files that come in as links, objects that come in as the art the file draws of them, type and paths
/// that no longer clip, or the page's type that no text object takes or may not take)?
/// Writing the document over the file would lose it for good. The words that tell are looked for where the notes
/// have them, at their start or end: a name from the file, which notes give inside them, can have the same words.
pub fn is_loss(note: &str) -> bool {
    let mut own = note;
    while let Some(rest) = own.strip_prefix(ai::IN_PLACED_EPS) {
        own = rest;
    }
    // The document keeps the bytes of a placed file, with its objects.
    let in_placed_file = own.len() < note.len();
    note.ends_with(TEXT_LEFT_OUT)
        || note.ends_with(TYPE_LEFT_OUT)
        || (!in_placed_file && note.ends_with("they came in as the page's art"))
        || note.starts_with(ai::WARPED_TYPE_DRAWN)
        || note.starts_with(ai::WARPED_TYPE_KEPT)
        || ai::DRAWN_NOTES.iter().any(|n| note.starts_with(n))
        || crate::import::is_graphic_style_tile_loss(note)
        || ai::is_brush_loss(note)
        || [crate::import::GRAPHIC_STYLES_IN_PART, crate::import::GRAPHIC_STYLES_LEFT_OUT].iter().any(|n| note.starts_with(n))
        || note.ends_with(ai::TYPE_STYLE_UNREAD)
        || [ai::NESTED_MASK_LEFT_OUT, ai::PATHS_MASK_LEFT_OUT, ai::TYPE_MASK_LEFT_OUT, ai::PATH_EFFECTS_LEFT_OUT].iter().any(|n| note.ends_with(n))
        || note.ends_with(ai::PLACED_COPIES_LEFT_OUT)
        || note.ends_with(ai::GROUP_FILLS_CUT)
        || note.ends_with(ai::GROUP_CLIPS_NOT_JOINED)
        || note == PAGE_TYPE_LEFT_OUT
        || note == PAGE_TYPE_UNCHECKED
        || note.ends_with(ai::INSTANCE_CHANGES_LEFT_OUT)
        || note.ends_with(ai::APPEARANCE_LEFT_OUT)
        || note.ends_with(ai::STYLES_PAST_LIMIT)
        || note.ends_with(ai::FONT_NAMES_CUT)
        || PARTS_LEFT_OUT.iter().chain(&READER_LOSSES).chain(&ai::READ_LOSSES).any(|n| own.starts_with(n))
        || crate::import::text::LOSSES.iter().any(|n| note.ends_with(n))
        || [ART_LEFT_OUT, SHOWN_ART_LEFT_OUT, LAYERS_UNREAD, DREW_DIFFERENTLY, graphics::TOO_MUCH, graphics::NO_MEMORY_FOR_ART, graphics::FAR_AWAY]
            .iter()
            .any(|n| note.starts_with(n))
}

/// Most text objects in the layers, and most pieces of type in one place on the page, that are matched
/// to each other (more than this and the layers aren't used).
pub(super) const MAX_SLOTS: usize = 5000;

const MAX_PIECES: usize = 2000;

/// Most bytes of text in the text objects of the layers (a story named twice counts twice).
pub const MAX_TEXT: usize = 16 << 20;

/// Most pairs of a text object and a piece of the page's type compared, and of a glyph the page
/// kept as outlines and a node of the page's type.
pub(super) const MAX_PAIRS: usize = 4_000_000;

/// Most work of matching the page's type with the lines of the stories whose type isn't made
/// ([`PageType::along`]).
pub(super) const MAX_LINE_WORK: usize = 1 << 30;

/// Most pairs of a text object whose type is made and a piece of the page's type weighed only by
/// where each lies (a box against a box, far cheaper than matching the page's type with a text
/// object's words, which [`MAX_PAIRS`] limits).
pub(super) const MAX_PLACE_PAIRS: usize = 4 * MAX_PAIRS;

/// Most [`ai::art_weight`] (objects, and what each holds that a copy clones in full, such as its
/// path's anchors or a mesh's points) copied into opacity masks of the page's parts of masked type in one import: where a text object's
/// mask is copied onto each of its parts without one of their own ([`mask_plain_parts`]), and where
/// the page's objects that share one mask's art each get a copy of it ([`reid_counted`]). It is the
/// limit the reader charges a multi-layer mask's copies against, by the same measure
/// ([`ai::MAX_EDITING_OBJECTS`]). Past it the layers aren't used, as past the import's other limits.
const MAX_MASK_COPIES: usize = ai::MAX_EDITING_OBJECTS;

#[cfg(test)]
std::thread_local! {
    /// [`MAX_MASK_COPIES`]'s stand-in in a test ([`with_mask_copies`]).
    static TEST_MASK_COPIES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// `f` run with at most `budget` copied into the slots' masks in place of [`MAX_MASK_COPIES`].
#[cfg(test)]
pub(crate) fn with_mask_copies<T>(budget: usize, f: impl FnOnce() -> T) -> T {
    TEST_MASK_COPIES.with(|b| b.set(Some(budget)));
    let out = f();
    TEST_MASK_COPIES.with(|b| b.set(None));
    out
}

/// `names` for a note: the first few, and how many more there are.
fn few(names: BTreeSet<String>) -> (String, usize) {
    const SHOWN: usize = 5;
    let more = names.len().saturating_sub(SHOWN);
    let list: Vec<String> = names.into_iter().take(SHOWN).collect();
    (list.join(", "), more)
}

/// The note on the art in hidden layers that is left out, which `kinds` name; `None` when there are none.
pub(super) fn hidden_art_note(kinds: BTreeSet<String>) -> Option<String> {
    if kinds.is_empty() {
        return None;
    }
    let (kinds, n) = few(kinds);
    Some(if n > 0 { format!("{ART_LEFT_OUT} ({kinds}, {n} more), left out of them") } else { format!("{ART_LEFT_OUT} ({kinds}), left out of them") })
}

/// The note on the art of layers that show that is left out, which `kinds` name.
pub(super) fn left_out_art_note(kinds: BTreeSet<String>) -> String {
    let (kinds, n) = few(kinds);
    if n > 0 { format!("{SHOWN_ART_LEFT_OUT} ({kinds}, {n} more)") } else { format!("{SHOWN_ART_LEFT_OUT} ({kinds})") }
}

/// The note on the symbols `names`, which are left out for their type.
pub(super) fn symbols_note(names: BTreeSet<String>) -> String {
    let (names, n) = few(names);
    if n > 0 { format!("{SYMBOLS_LEFT_OUT} ({names}, {n} more)") } else { format!("{SYMBOLS_LEFT_OUT} ({names})") }
}

/// A text slot of the layers.
pub(super) struct SlotInfo {
    pub(super) id: NodeId,
    pub(super) story: Option<u32>,
    /// Which of the story's frames it is.
    pub(super) frame: usize,
    /// It, its layer and the objects round it show.
    pub(super) shown: bool,
    /// Its own frame or path, where the file places it ([`ai::Structure::slot_frames`]).
    pub(super) art_path: Option<PathData>,
    /// For type that a layer's or group's look draws ([`ai::is_look_slot`]): the box of the group
    /// it is in, the copy of the art that the look draws (that of the group around it when it draws
    /// nothing but type).
    pub(super) look: Option<Rect>,
    /// The group it is in.
    pub(super) group: Option<NodeId>,
    /// It is in a key object of a blend that waits for its type ([`ai::TypedBlends`]): the page draws
    /// the type of the blend's steps, never this.
    pub(super) key: bool,
}

/// The text slots of the layers and objects, in order.
pub(super) fn collect_slots(nodes: &[Arc<Node>], shown: bool, out: &mut Vec<SlotInfo>) {
    slots_in(nodes, shown, &mut vec![], &mut Default::default(), out);
}

/// [`collect_slots`] for `nodes` in the innermost of `groups`. The boxes of groups are measured
/// only for type that looks draw, once each (`boxes`).
fn slots_in<'a>(
    nodes: &'a [Arc<Node>],
    shown: bool,
    groups: &mut Vec<&'a Node>,
    boxes: &mut std::collections::HashMap<NodeId, Option<Rect>>,
    out: &mut Vec<SlotInfo>,
) {
    for n in nodes {
        let shown = shown && n.visible;
        if let Some(story) = slot_of(n.name.as_deref()) {
            // A group with nothing to draw but type is in the box of the group around it.
            let look = ai::is_look_slot(n.name.as_deref())
                .then(|| groups.iter().rev().find_map(|g| *boxes.entry(g.id).or_insert_with(|| g.visual_bounds())).unwrap_or(Rect::ZERO));
            let group = groups.last().map(|g| g.id);
            let frame = ai::slot_frame(n.name.as_deref());
            out.push(SlotInfo { id: n.id, story, frame, shown, art_path: None, look, group, key: false });
        } else if let Some(c) = n.children().filter(|_| !matches!(n.kind, NodeKind::Compound { .. })) {
            groups.push(n);
            slots_in(c, shown, groups, boxes, out);
            groups.pop();
        }
    }
}

/// Past the limits on matching the page's type (`pieces` text objects) with the text slots `infos` of
/// `layers`, the slots of type that looks draw go: their copies' type is matched like any other of
/// the page's type. They also go when the page's type comes in as outlines (`outlined`), which leaves
/// them no type to hold. The slots of blends' key objects, which none of the page's type goes to, don't
/// count.
pub(super) fn limit_look_slots(layers: &mut Vec<Arc<Node>>, infos: &mut Vec<SlotInfo>, pieces: usize, outlined: bool) {
    let looks = infos.iter().filter(|i| i.look.is_some()).count();
    let matched = infos.iter().filter(|i| !i.key).count();
    if looks > 0 && (outlined || looks > MAX_SLOTS || matched.saturating_mul(pieces) > MAX_PAIRS) {
        drop_look_type_slots(layers);
        infos.retain(|i| i.look.is_none());
    }
}

/// Remove the text slots of type that looks draw ([`ai::is_look_slot`]) from `nodes` and their groups.
fn drop_look_type_slots(nodes: &mut Vec<Arc<Node>>) {
    nodes.retain(|n| !ai::is_look_slot(n.name.as_deref()));
    for n in nodes.iter_mut() {
        if n.children().is_some_and(|c| !c.is_empty())
            && let Some(c) = Arc::make_mut(n).children_mut()
        {
            drop_look_type_slots(c);
        }
    }
}

/// How far from a text object's own extent the strokes drawn around it reach (points).
pub(super) const OUTLINE_REACH: f64 = 6.0;

/// The page's [`LINE_OUTLINE`]s, each as a stroke of the line's mean weight
/// (`graphics::Out::line_strokes`).
pub(super) type LineStrokes = HashMap<NodeId, Arc<Node>>;

/// The other part of a shape that the page draws as a fill ([`STROKED_FILL`]) and the outline of its
/// line ([`LINE_OUTLINE`]) right after it, where `nodes[at]` is one of the two.
fn fill_or_line(nodes: &[Arc<Node>], at: usize) -> Option<&Arc<Node>> {
    let n = nodes.get(at)?;
    let (other, name) = match n.name.as_deref()? {
        STROKED_FILL => (nodes.get(at + 1)?, LINE_OUTLINE),
        LINE_OUTLINE => (nodes.get(at.checked_sub(1)?)?, STROKED_FILL),
        _ => return None,
    };
    (other.name.as_deref() == Some(name) && other.visible == n.visible).then_some(other)
}

/// The box that tells where `nodes[at]`, one of the page's nodes in painting order, belongs: its own
/// in `bounds`, or for a fill and its outlined line ([`fill_or_line`]) the box round both, which
/// belong together.
pub(super) fn box_with_line(nodes: &[Arc<Node>], at: usize, bounds: impl Fn(&Arc<Node>) -> Option<Rect>) -> Option<Rect> {
    let own = bounds(nodes.get(at)?)?;
    Some(fill_or_line(nodes, at).and_then(bounds).map_or(own, |other| own.union(other)))
}

/// Does `nodes[at]` look like part of a text object's outline: a path with a stroke, the outline of
/// one ([`LINE_OUTLINE`], or that of glyphs the page kept as outlines) or the fill it goes with
/// ([`fill_or_line`]), inside `around`? The line of a large shape can be small: a short dash.
fn outlines(nodes: &[Arc<Node>], at: usize, around: Rect) -> bool {
    nodes.get(at).is_some_and(|n| {
        matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && (n.name.as_deref() == Some(LINE_OUTLINE)
                || vectorcraft_pdf::is_glyph_line_outlines(n)
                || fill_or_line(nodes, at).is_some()
                || n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && s.width > 0.0)))
    }) && box_with_line(nodes, at, |n| n.visual_bounds()).is_some_and(|b| {
        let a = around.inflate(OUTLINE_REACH, OUTLINE_REACH);
        b.x0 >= a.x0 && b.y0 >= a.y0 && b.x1 <= a.x1 && b.y1 <= a.y1
    })
}

/// How far apart (points) the baselines of two text nodes may be for them to be on one line.
const SAME_LINE: f64 = 0.5;

/// Where `n`'s baseline lies across the direction it runs in (points), if it is text.
fn baseline(n: &Node) -> Option<f64> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let [a, b, _, _, e, f] = t.xf.as_coeffs();
    let len = a.hypot(b);
    (len > 1e-9).then_some((a * f - b * e) / len)
}

/// The text objects the page paints, each as the run of nodes that make it up (its text, once for
/// each fill and stroke it has, with the paths of its strokes), in painting order: those that
/// show in `shown`, those of hidden layers and objects (a PDF has them) in `hidden`. Nodes that show
/// and nodes that don't are never one text object, and neither are nodes that `art_pages` gives to
/// different pages. The outlines of lines in `lines` are their strokes there, in the objects too, so that
/// a stretched line is matched as an even one is.
pub(super) fn text_objects(
    nodes: &[Arc<Node>],
    on: bool,
    lines: &LineStrokes,
    art_pages: Option<&ArtPages>,
    shown: &mut Vec<Vec<Arc<Node>>>,
    hidden: &mut Vec<Vec<Arc<Node>>>,
) {
    let with_strokes: Vec<Arc<Node>>;
    let nodes = if nodes.iter().any(|n| lines.contains_key(&n.id)) {
        with_strokes = nodes.iter().map(|n| lines.get(&n.id).unwrap_or(n).clone()).collect();
        &with_strokes[..]
    } else {
        nodes
    };
    let is_text = |n: &Node| matches!(n.kind, NodeKind::Text(_));
    let shows = |n: &Node| on && n.visible;
    let (mut i, mut free) = (0, 0);
    while let Some(n) = nodes.get(i) {
        if !is_text(n) {
            if let Some(c) = n.children().filter(|_| !matches!(n.kind, NodeKind::Compound { .. })) {
                text_objects(c, on && n.visible, lines, art_pages, shown, hidden);
                free = i + 1;
            }
            i += 1;
            continue;
        }
        let mut bounds = n.visual_bounds().unwrap_or_default();
        let mut page = art_pages.and_then(|pages| pages.page_of(n));
        let mut on_same_page = |node: &Node| art_pages.and_then(|pages| pages.page_of(node)).is_none_or(|next| *page.get_or_insert(next) == next);
        let (mut start, mut end) = (i, i);
        while start > free
            && let Some(p) = nodes.get(start - 1)
            && shows(p) == shows(n)
            && outlines(nodes, start - 1, bounds)
            && on_same_page(p)
        {
            start -= 1;
            bounds = bounds.union(p.visual_bounds().unwrap_or_default());
        }
        while let Some(next) = nodes.get(end + 1)
            && shows(next) == shows(n)
            && let Some(b) = next.visual_bounds()
            && (is_text(next)
                && !b.intersect(bounds.inflate(OUTLINE_REACH, OUTLINE_REACH)).is_zero_area()
                && baseline(next)
                    .zip(nodes.get(start..=end).unwrap_or_default().iter().find_map(|m| baseline(m)))
                    .is_some_and(|(x, y)| (x - y).abs() <= SAME_LINE)
                || outlines(nodes, end + 1, bounds))
            && on_same_page(next)
        {
            end += 1;
            bounds = bounds.union(b);
        }
        let object = nodes.get(start..=end).unwrap_or_default().to_vec();
        let into = if shows(n) { &mut *shown } else { &mut *hidden };
        into.push(object);
        i = end + 1;
        free = i;
    }
}

/// `n` and what it holds, its opacity mask's art included, with ids of `doc`.
fn reid(doc: &mut Document, n: &Arc<Node>) -> Arc<Node> {
    let mut n = n.as_ref().clone();
    n.id = doc.alloc_id();
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        mask.art = reid(doc, &mask.art);
    }
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut() {
            *c = reid(doc, c);
        }
    }
    Arc::new(n)
}

/// Why the layers aren't used past [`MAX_MASK_COPIES`].
const TOO_MANY_MASK_COPIES: &str = "the opacity masks of its type would be copied too many times";

/// What is left of one import's [`MAX_MASK_COPIES`] for copies of opacity mask art, and the mask art
/// copied so far, by where it is: the first copy of a mask's art is free (the file holds it once),
/// and each later one of the same art (several objects can share it) costs its [`ai::art_weight`].
/// The art is kept, so where it is can't be taken by other art in the meantime.
struct MaskCopies {
    left: usize,
    copied: std::collections::HashMap<*const Node, Arc<Node>>,
}

impl MaskCopies {
    fn new(left: usize) -> Self {
        MaskCopies { left, copied: std::collections::HashMap::new() }
    }

    /// Takes `weight` from what is left: an error when there isn't enough.
    fn charge(&mut self, weight: usize) -> Result<(), String> {
        self.left = self.left.checked_sub(weight).ok_or(TOO_MANY_MASK_COPIES)?;
        Ok(())
    }
}

/// [`reid`], with each copy of mask art after the first taken from `copies` before it is made: an
/// error when there isn't enough left.
fn reid_counted(doc: &mut Document, n: &Arc<Node>, copies: &mut MaskCopies) -> Result<Arc<Node>, String> {
    let mut n = n.as_ref().clone();
    n.id = doc.alloc_id();
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        let first = match copies.copied.entry(Arc::as_ptr(&mask.art)) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(Arc::clone(&mask.art));
                true
            }
            std::collections::hash_map::Entry::Occupied(_) => false,
        };
        if first {
            mask.art = reid_counted(doc, &mask.art, copies)?;
        } else {
            // Its weight counts the masks in its art too, which `reid` copies with it.
            copies.charge(ai::art_weight(&mask.art))?;
            mask.art = reid(doc, &mask.art);
        }
    }
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut() {
            *c = reid_counted(doc, c, copies)?;
        }
    }
    Ok(Arc::new(n))
}

/// The page's text objects given to each of `slots` text slots: in painting order, and when there
/// are more of one than of the other (a label may be a few text objects, or one with several
/// strokes), each goes where the share of the order it is at falls.
pub(super) fn assign(objects: &[Vec<Arc<Node>>], slots: usize) -> Vec<Vec<&[Arc<Node>]>> {
    let mut given: Vec<Vec<&[Arc<Node>]>> = vec![vec![]; slots];
    for (j, o) in objects.iter().enumerate() {
        if let Some(at) = given.get_mut(((2 * j + 1) * slots / (2 * objects.len())).min(slots.saturating_sub(1))) {
            at.push(o);
        }
    }
    given
}

/// What goes into a text slot.
pub(super) enum Content {
    /// Text objects (with the strokes round them) of the page.
    Page(Vec<Arc<Node>>),
    /// A text object made from the file's text document, where it draws on the document (when it
    /// shows), and whether it is kept without being weighed against the page: the page has type
    /// where it is, or its story is blank.
    Made(Box<Node>, Option<Rect>, bool),
    /// Nothing the file lets this read.
    Empty,
    /// Its type is on the page with another text object's; there is nothing to put here.
    Merged,
}

/// Does `n` have transparency of its own: an opacity below 100%, a blend mode or isolation?
pub(super) fn see_through(n: &Node) -> bool {
    n.opacity < 1.0 || n.blend != BlendMode::Normal || n.isolate
}

/// What a text slot became in [`fill_slots`]: the text objects among it, those in groups included,
/// and the objects that took its place.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Filled {
    pub text: Vec<NodeId>,
    pub objects: Vec<NodeId>,
}

/// The ids of the text objects in `nodes` and in their groups, into `out`.
fn text_ids(nodes: &[Arc<Node>], out: &mut Vec<NodeId>) {
    for n in nodes {
        match n.children() {
            _ if matches!(n.kind, NodeKind::Text(_)) => out.push(n.id),
            Some(c) => text_ids(c, out),
            None => {}
        }
    }
}

/// Puts `parts`, when there are several, in a group that shows and locks as the slot did
/// (`visible`, `locked`). Whether it made one.
fn group_parts(doc: &mut Document, parts: &mut Vec<Arc<Node>>, visible: bool, locked: bool) -> bool {
    if parts.len() < 2 {
        return false;
    }
    let mut group = Node::group(doc.alloc_id(), std::mem::take(parts));
    group.visible = visible;
    group.locked = locked;
    parts.push(Arc::new(group));
    true
}

/// Gives the attributes (`attrs`: its URL and data) of a text slot to the first of `parts`, which fill
/// the slot, that is type or a group that holds type, or to the first part when there is none, in place
/// of its own. They don't change how the parts draw, so they are no reason to nest several parts deeper
/// in a group.
fn attrs_to_type(parts: &mut [Arc<Node>], attrs: Option<Box<vectorcraft_doc::ObjectAttributes>>) {
    fn holds_type(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Text(_)) || n.children().into_iter().flatten().any(|c| holds_type(c))
    }
    let at = parts.iter().position(|p| holds_type(p)).unwrap_or(0);
    if let (Some(p), Some(attrs)) = (parts.get_mut(at), attrs) {
        Arc::make_mut(p).extras_mut().attrs = Some(attrs);
    }
}

/// Where some of `parts` (the page's parts of a text slot's type) come with an opacity mask of their
/// own, gives each of the others a copy of the slot's `mask`, so each part is masked once, as the page
/// draws it: a part with its own keeps it (the slot's on it too would mask it twice). Each copy after
/// the first has art of its own ids, and takes its [`ai::art_weight`] from `copies` before it is
/// made: an error when there isn't enough left. Nothing where no part has a mask of its own.
fn mask_plain_parts(
    doc: &mut Document,
    parts: &mut [Arc<Node>],
    mask: Option<&vectorcraft_doc::OpacityMask>,
    copies: &mut MaskCopies,
) -> Result<(), String> {
    let Some(mask) = mask.filter(|_| parts.iter().any(|p| p.extras().mask.is_some())) else { return Ok(()) };
    let mut weight = None;
    for p in parts.iter_mut().filter(|p| p.extras().mask.is_none()) {
        let mut copy = mask.clone();
        if let Some(w) = weight {
            copies.charge(w)?;
            copy.art = reid(doc, &copy.art);
        } else {
            weight = Some(ai::art_weight(&mask.art));
        }
        Arc::make_mut(p).extras_mut().mask = Some(Box::new(copy));
    }
    Ok(())
}

/// Replace the text slots in `nodes` with what `content` has for each, in order (a slot given none is
/// left out): the page's type takes its place as it is, made type keeps the slot's name. Made type
/// takes the slot's opacity, blend mode, isolation and knockout. The page's type takes them too when
/// the page draws it and the strokes around it with no transparency, the slot's, or the slot's
/// combined with that of the objects around `nodes`; otherwise they keep their own. Where the slot has
/// transparency and the type comes with other art that has none of its own, a group of them takes the
/// slot's instead. The slot's opacity mask goes to the type with it: to the made type, to the page's one
/// part, or to a group of the page's parts. Where some of the page's parts come with a mask of their
/// own, those keep theirs and each of the others takes the slot's, so each part is masked once.
/// `round` has the opacity and blend mode of each object around `nodes`, which the page can have folded
/// into its type. `empty` counts those left out. `filled` gets what each slot
/// became, by the slot's id. An error when the copies of the slots' masks would go past
/// [`MAX_MASK_COPIES`].
#[allow(clippy::too_many_arguments)]
pub(super) fn fill_slots(
    doc: &mut Document,
    nodes: &mut Vec<Arc<Node>>,
    content: &mut std::vec::IntoIter<Content>,
    names: &std::collections::HashMap<NodeId, String>,
    empty: &mut usize,
    made: &mut Vec<(u32, usize, NodeId)>,
    round: &mut Vec<(f32, BlendMode)>,
    filled: &mut std::collections::HashMap<NodeId, Filled>,
) -> Result<(), String> {
    #[cfg(test)]
    let budget = TEST_MASK_COPIES.with(std::cell::Cell::get).unwrap_or(MAX_MASK_COPIES);
    #[cfg(not(test))]
    let budget = MAX_MASK_COPIES;
    fill_within(doc, nodes, content, names, empty, made, round, filled, &mut MaskCopies::new(budget))
}

/// [`fill_slots`] with what is left of the import's budget for copies of mask art in `copies`.
#[allow(clippy::too_many_arguments)]
fn fill_within(
    doc: &mut Document,
    nodes: &mut Vec<Arc<Node>>,
    content: &mut std::vec::IntoIter<Content>,
    names: &std::collections::HashMap<NodeId, String>,
    empty: &mut usize,
    made: &mut Vec<(u32, usize, NodeId)>,
    round: &mut Vec<(f32, BlendMode)>,
    filled: &mut std::collections::HashMap<NodeId, Filled>,
    copies: &mut MaskCopies,
) -> Result<(), String> {
    let mut i = 0;
    while i < nodes.len() {
        let Some(n) = nodes.get(i) else { break };
        if let Some(story) = slot_of(n.name.as_deref()) {
            let slot = n.id;
            let (visible, locked) = (n.visible, n.locked);
            let name = names.get(&n.id);
            let frame = ai::slot_frame(n.name.as_deref());
            let state = (n.opacity, n.blend, n.isolate, n.knockout);
            let shape = n.knockout_shape;
            let transparent = see_through(n) || shape;
            // A text object that is a wrap object stays one.
            let wrap = n.extras().wrap;
            // The opacity mask read onto the slot (`/AI9_Mask` after the text object) is the type's.
            let mask = n.extras().mask.clone();
            // So are its URL and data (object tags).
            let attrs = n.extras().attrs.clone();
            // An art style read onto the slot (fills, strokes and effects round the characters) is the type's.
            let styled = (!n.appearance.items.is_empty() || !n.appearance.effects.is_empty()).then(|| n.appearance.clone());
            // The graphic style it is linked to, which the type made from the text document keeps with it.
            let linked = n.extras().graphic_style;
            let replacement = match content.next() {
                Some(Content::Page(parts)) if !parts.is_empty() => {
                    // The page's type (and the strokes round it) take the slot's place as they are,
                    // their masks' art copied within the budget.
                    let mut parts: Vec<Arc<Node>> = parts
                        .iter()
                        .map(|p| {
                            let mut p = reid_counted(doc, p, copies)?;
                            if let Some(name) = name.filter(|_| matches!(p.kind, NodeKind::Text(_))) {
                                Arc::make_mut(&mut p).name = Some(name.clone());
                            }
                            Ok(p)
                        })
                        .collect::<Result<_, String>>()?;
                    let mut text = vec![];
                    text_ids(&parts, &mut text);
                    // Whether a part comes with a mask of its own, seen before the parts may be grouped.
                    let own_mask = parts.iter().any(|p| p.extras().mask.is_some());
                    mask_plain_parts(doc, &mut parts, mask.as_deref(), copies)?;
                    let mut wrapped = false;
                    // When the page draws each of them with no transparency, the slot's, or the slot's
                    // combined with that of the objects around it, the slot's takes its place: on the one
                    // part, or on a group of several when the slot has transparency. Otherwise every part
                    // keeps the transparency the page draws it with (a fill's or a stroke's).
                    let above: f32 = round.iter().map(|r| r.0).product();
                    let objects = |p: &Node| {
                        !see_through(p)
                            || (!p.isolate
                                && (p.blend == BlendMode::Normal || p.blend == state.1 || round.iter().any(|r| r.1 == p.blend))
                                && [state.0, state.0 * above].iter().any(|o| (p.opacity - o).abs() < 1e-3))
                    };
                    if parts.iter().all(|p| objects(p)) {
                        for p in &mut parts {
                            let p = Arc::make_mut(p);
                            (p.opacity, p.blend, p.isolate) = (1.0, BlendMode::Normal, false);
                        }
                        if let [p] = parts.as_mut_slice() {
                            let p = Arc::make_mut(p);
                            (p.opacity, p.blend, p.isolate, p.knockout, p.knockout_shape) = (state.0, state.1, state.2, state.3, shape);
                        } else if transparent {
                            let mut group = Node::group(doc.alloc_id(), std::mem::take(&mut parts));
                            group.visible = visible;
                            group.locked = locked;
                            (group.opacity, group.blend, group.isolate, group.knockout, group.knockout_shape) =
                                (state.0, state.1, state.2, state.3, shape);
                            parts.push(Arc::new(group));
                            wrapped = true;
                        }
                    }
                    // Where no part has a mask of its own, the slot's masks the page's type as one: on the
                    // one part, or on a group of the parts.
                    if let Some(mask) = mask.filter(|_| !own_mask) {
                        wrapped |= group_parts(doc, &mut parts, visible, locked);
                        for p in &mut parts {
                            Arc::make_mut(p).extras_mut().mask = Some(mask.clone());
                        }
                    }
                    // A wrap object stays one: the page's parts of it in a group, when there are several.
                    if wrap.is_some() {
                        wrapped |= group_parts(doc, &mut parts, visible, locked);
                        for p in &mut parts {
                            Arc::make_mut(p).extras_mut().wrap = wrap;
                        }
                    }
                    attrs_to_type(&mut parts, attrs);
                    if !wrapped {
                        for p in &mut parts {
                            let p = Arc::make_mut(p);
                            if !visible {
                                p.visible = false;
                            }
                            if locked {
                                p.locked = true;
                            }
                        }
                    }
                    // One text object with the slot's appearance and transparency keeps its graphic style.
                    if let ([p], Some(a)) = (parts.as_mut_slice(), styled.as_ref())
                        && linked.is_some()
                        && matches!(p.kind, NodeKind::Text(_))
                        && a.approx_eq(&p.appearance)
                        && (p.opacity, p.blend, p.isolate, p.knockout) == state
                    {
                        Arc::make_mut(p).extras_mut().graphic_style = linked;
                    }
                    filled.insert(slot, Filled { text, objects: parts.iter().map(|p| p.id).collect() });
                    let n = parts.len();
                    nodes.splice(i..=i, parts);
                    i += n;
                    continue;
                }
                Some(Content::Made(mut text, _, seen)) => {
                    text.id = doc.alloc_id();
                    filled.insert(slot, Filled { text: vec![text.id], objects: vec![text.id] });
                    if let Some(story) = story {
                        made.push((story, frame, text.id));
                    }
                    (text.visible, text.locked) = (visible, locked);
                    // Type with an art style is what the page draws as the style's look: it is seen.
                    let seen = seen || styled.is_some();
                    if let Some(appearance) = styled {
                        text.appearance = appearance;
                        if linked.is_some() {
                            text.extras_mut().graphic_style = linked;
                        }
                    }
                    // Type the page shows is kept; other made type is weighed against the page.
                    text.name = if seen { name.cloned() } else { Some(format!("{MADE}{}", name.map_or("", String::as_str))) };
                    // The type takes the slot's transparency.
                    (text.opacity, text.blend, text.isolate, text.knockout, text.knockout_shape) = (state.0, state.1, state.2, state.3, shape);
                    if wrap.is_some() {
                        text.extras_mut().wrap = wrap;
                    }
                    // And its opacity mask.
                    if mask.is_some() {
                        text.extras_mut().mask = mask;
                    }
                    if let Some(slot) = nodes.get_mut(i) {
                        *slot = Arc::new(*text);
                        attrs_to_type(std::slice::from_mut(slot), attrs);
                    }
                    i += 1;
                    continue;
                }
                Some(Content::Merged) => {
                    nodes.remove(i);
                    continue;
                }
                _ => None,
            };
            match replacement {
                Some(node) => {
                    if let Some(slot) = nodes.get_mut(i) {
                        *slot = Arc::new(node);
                    }
                    i += 1;
                }
                None => {
                    *empty += 1;
                    nodes.remove(i);
                }
            }
        } else {
            let state = (n.opacity, n.blend);
            if n.children().is_some()
                && !matches!(n.kind, NodeKind::Compound { .. })
                && let Some(c) = nodes.get_mut(i).map(Arc::make_mut).and_then(Node::children_mut)
            {
                round.push(state);
                fill_within(doc, c, content, names, empty, made, round, filled, copies)?;
                round.pop();
            }
            i += 1;
        }
    }
    Ok(())
}

/// How far, in points, the page's type may be from where the file's text document puts it for the
/// two to be the same type.
const SAME_PLACE: f64 = 0.75;

/// Its letters and digits, which is what is compared of type (the page may spell a mark another way).
pub(super) fn letters(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// The [`letters`] of each word of `s`, the empty ones left out. Type is compared word by word:
/// the page draws a right-to-left paragraph's words in the order they show (" 120.5 mm " as
/// "mm 120.5"), its text object keeps them in the order they are typed.
pub(super) fn words(s: &str) -> Vec<String> {
    word_pieces(s).map(letters).filter(|w| !w.is_empty()).collect()
}

/// The words of `s`, split at spaces and at private-use characters too. The page's type names a
/// font's ligature glyph that has no character of its own (`uniE028`, the Adobe Glyph List
/// specification's `uniXXXX` names: <https://github.com/adobe-type-tools/agl-specification>) by a
/// private-use character, where its text object has the letters ("Qual\u{E028}y" for
/// "Quality"): what is around it is compared, each piece as a word.
pub(super) fn word_pieces(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c.is_whitespace() || private_use(c)).filter(|w| !w.is_empty())
}

/// Is `c` in one of Unicode's private use areas (Unicode Standard §23.5)?
pub(super) fn private_use(c: char) -> bool {
    matches!(u32::from(c), 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

/// The lines of a story that the page's type is looked for in ([`lines_of_letters`]).
pub(super) struct StoryLines {
    /// The [`letters`] of each line and where it starts, from the top of the page down.
    lines: Vec<(String, Point)>,
    /// The bytes of the longest one.
    longest: usize,
}

impl StoryLines {
    /// Has the story no line with letters?
    pub(super) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// The [`letters`] of a story's `lines`, each with the place it starts at. Lines without any are left out.
pub(super) fn lines_of_letters(lines: &[(String, Point)]) -> StoryLines {
    // A nonfinite start cannot give a finite distance or pass the across check.
    let mut lines: Vec<_> = lines
        .iter()
        .filter(|(_, at)| at.x.is_finite() && at.y.is_finite())
        .map(|(text, at)| (letters(text), *at))
        .filter(|(text, _)| !text.is_empty())
        .collect();
    lines.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    let longest = lines.iter().map(|(text, _)| text.len()).max().unwrap_or_default();
    StoryLines { lines, longest }
}

/// The work given to [`PageType::along`] ran out.
#[derive(Debug, PartialEq)]
pub(super) struct OutOfWork;

/// How far, in points, rounding may take a place along or across a baseline past a limit.
const ROUNDING: f64 = 1e-6;

/// A piece of the page's type, as it is compared with the lines of stories.
pub(super) struct PageType {
    /// Its [`letters`].
    have: String,
    /// Where it starts.
    start: Point,
    /// The direction of its baseline, one unit long.
    baseline: (f64, f64),
    /// About how far a character of it advances, to say how far along a line a piece may be.
    advance: f64,
}

impl PageType {
    /// `None` when `n` isn't type, has no [`letters`] or is scaled to nothing.
    pub(super) fn of(n: &Node) -> Option<Self> {
        let NodeKind::Text(t) = &n.kind else { return None };
        let have = letters(&t.plain_text());
        let [a, b, _, _, e, f] = t.xf.as_coeffs();
        let len = a.hypot(b);
        if have.is_empty() || len < 1e-9 {
            return None;
        }
        let advance = n.visual_bounds().map_or(0.0, |r| r.width().max(r.height())) / have.len() as f64;
        Some(Self { have, start: Point::new(e, f), baseline: (a / len, b / len), advance })
    }

    /// The lines of `story` whose height on the page is one that this can lie on, for any direction of its
    /// baseline.
    fn line_window<'a>(&self, story: &'a StoryLines) -> &'a [(String, Point)] {
        let (ux, uy) = self.baseline;
        let reach = self.reach(story.longest);
        let norm = ux * ux + uy * uy;
        let pad = ROUNDING + (reach * uy).abs() * (8.0 * f64::EPSILON);
        let across = (SAME_PLACE + pad) * ux.abs();
        // Project both ends of the baseline range onto y, then widen it across the baseline.
        let near = (-SAME_PLACE - pad) * uy;
        let far = (reach + pad) * uy;
        let low = (near.min(far) - across) / norm;
        let high = (near.max(far) + across) / norm;
        let lines = &story.lines;
        if !(self.start.y.is_finite() && low.is_finite() && high.is_finite()) {
            return lines;
        }
        let first = lines.partition_point(|(_, at)| self.start.y - at.y > high);
        let lines = &lines[first..];
        let last = lines.partition_point(|(_, at)| self.start.y - at.y >= low);
        &lines[..last]
    }

    /// How far from the start of a line of `len` bytes a piece of it may start.
    fn reach(&self, len: usize) -> f64 {
        len as f64 * self.advance * 2.0 + 4.0
    }

    /// Is it a line of `story`, or a piece of one (the page splits a line where its kerning or its styles
    /// change), on that line's baseline and after its start? How far from where the nearest such line starts
    /// it is, if so. The window lookup and each line in it cost one unit of `work` each.
    /// A search also costs the combined byte lengths of the line and the piece.
    pub(super) fn along(&self, story: &StoryLines, work: &mut usize) -> Result<Option<f64>, OutOfWork> {
        *work = work.checked_sub(1).ok_or(OutOfWork)?;
        let (ux, uy) = self.baseline;
        let lines = self.line_window(story);
        *work = work.checked_sub(lines.len()).ok_or(OutOfWork)?;
        let mut nearest: Option<f64> = None;
        for (line, at) in lines {
            let (dx, dy) = (self.start.x - at.x, self.start.y - at.y);
            let (along, across) = (dx * ux + dy * uy, (dx * uy - dy * ux).abs());
            let reach = self.reach(line.len());
            let apart = across > SAME_PLACE + ROUNDING || along < -SAME_PLACE - ROUNDING || along > reach + ROUNDING;
            if apart || line.len() < self.have.len() {
                continue;
            }
            *work = work.checked_sub(line.len() + self.have.len()).ok_or(OutOfWork)?;
            let Some(skipped) = line.find(&self.have) else { continue };
            let far = if skipped == 0 {
                Some((dx.powi(2) + dy.powi(2)).sqrt()).filter(|d| *d <= SAME_PLACE)
            } else {
                ((self.have.len() > 1 || skipped + 1 == line.len()) && across <= SAME_PLACE && along >= -SAME_PLACE && along <= reach)
                    .then_some(across + 0.001 * along)
            };
            nearest = far.into_iter().chain(nearest).min_by(f64::total_cmp);
        }
        Ok(nearest)
    }
}

/// The page draws a line in pieces where its kerning or styles change ("swe", "ep"), and the file
/// has it as one line of one text object: the pieces that on one baseline add up to a line of
/// `lines` become one text (each keeping its own style, the line's spaces between them).
pub(super) fn join_pieces(parts: &mut Vec<Arc<Node>>, lines: &[(String, Point)]) {
    let text_of = |n: &Arc<Node>| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None };
    let texts: Vec<usize> = parts.iter().enumerate().filter(|(_, n)| matches!(n.kind, NodeKind::Text(_))).map(|(i, _)| i).collect();
    // A page with this many pieces of type in one place isn't one of lines of a story.
    if texts.len() > MAX_PIECES {
        return;
    }
    // The letters of `lines`, once a group of pieces is looked for in them.
    let mut spelled: Option<Vec<String>> = None;
    let mut taken = vec![false; parts.len()];
    // The first piece of each line to join, the others, and the spaces to put after each piece.
    let mut joins: Vec<(usize, Vec<usize>, Vec<String>)> = vec![];
    for &i in &texts {
        if taken.get(i).copied().unwrap_or(true) {
            continue;
        }
        let Some(line) = parts.get(i).and_then(|n| baseline(n)) else { continue };
        let group: Vec<usize> = texts
            .iter()
            .copied()
            .filter(|j| {
                !taken.get(*j).copied().unwrap_or(true) && parts.get(*j).and_then(|n| baseline(n)).is_some_and(|b| (b - line).abs() <= SAME_LINE)
            })
            .collect();
        for j in &group {
            if let Some(t) = taken.get_mut(*j) {
                *t = true;
            }
        }
        let pieces: Vec<String> = group.iter().filter_map(|j| parts.get(*j).and_then(text_of)).collect();
        let places: Vec<(f64, f64)> = group
            .iter()
            .filter_map(|j| parts.get(*j))
            .filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some((t.xf.as_coeffs()[4], t.xf.as_coeffs()[5])) } else { None })
            .collect();
        let distinct = places.iter().enumerate().all(|(a, p)| places.iter().skip(a + 1).all(|q| (p.0 - q.0).hypot(p.1 - q.1) > 0.01));
        let joined: String = pieces.iter().map(|p| letters(p)).collect();
        if group.len() < 2 || !distinct || joined.is_empty() {
            continue;
        }
        let spelled = spelled.get_or_insert_with(|| lines.iter().map(|(text, _)| letters(text)).collect());
        let Some((whole, _)) = spelled.iter().position(|line| *line == joined).and_then(|i| lines.get(i)) else { continue };
        // Where the line has spaces after a piece's last character that the page doesn't draw.
        let line_chars: Vec<char> = whole.chars().collect();
        let mut at = 0;
        let mut gaps = vec![];
        for (k, piece) in pieces.iter().enumerate() {
            for _ in piece.chars().filter(|c| !c.is_whitespace()) {
                while line_chars.get(at).is_some_and(|c| c.is_whitespace()) {
                    at += 1;
                }
                at += 1;
            }
            let space: String = line_chars.iter().skip(at).take_while(|c| c.is_whitespace()).collect();
            let next = pieces.get(k + 1);
            let drawn = piece.ends_with(char::is_whitespace) || next.is_none_or(|n| n.starts_with(char::is_whitespace));
            gaps.push(if drawn { String::new() } else { space });
        }
        if at <= line_chars.len() {
            joins.push((group[0], group[1..].to_vec(), gaps));
        }
    }
    let mut gone: BTreeSet<usize> = BTreeSet::new();
    for (first, rest, gaps) in &joins {
        let pieces: Vec<_> = [first]
            .into_iter()
            .chain(rest)
            .filter_map(|j| parts.get(*j))
            .filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.as_ref()) } else { None })
            .collect();
        let Some(mut fonts) = joined_file_fonts(&pieces) else { continue };
        let mut runs: Vec<Vec<vectorcraft_doc::TextRun>> = [first]
            .into_iter()
            .chain(rest)
            .filter_map(|j| parts.get(*j))
            .filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.runs.clone()) } else { None })
            .collect();
        for (r, gap) in runs.iter_mut().zip(gaps) {
            if let Some(last) = r.last_mut() {
                last.text.push_str(gap);
            }
        }
        if let Some(node) = parts.get_mut(*first).map(Arc::make_mut)
            && let NodeKind::Text(t) = &mut node.kind
        {
            t.runs = runs.into_iter().flatten().collect();
            if let Some(fonts) = &mut fonts {
                fonts.text = vectorcraft_doc::text::text_hash(t.runs.iter().map(|r| r.text.as_str()));
            }
            t.file_fonts = fonts;
            // The layout cached for the first piece is not this text's.
            t.cached_bounds = None;
            t.cached_baselines.clear();
            t.cached_ink = None;
            t.cached_fit = None;
        }
        gone.extend(rest);
    }
    // The pieces that went into a text, removed once the joins are done: removing as each is made
    // would move the places of the pieces that the others still name.
    let mut keep = 0;
    parts.retain(|_| {
        keep += 1;
        !gone.contains(&(keep - 1))
    });
}

/// A joined text can name only one file font for a family and style. Preserve the mappings and
/// existing faces of the fragments that can be joined without changing the font of any run.
/// A conflicting subset or a mixture of embedded and fallback text of one style stays in pieces.
fn joined_file_fonts(pieces: &[&vectorcraft_doc::TextObject]) -> Option<Option<Box<FileFonts>>> {
    if pieces.iter().all(|piece| piece.file_fonts_in_use().is_empty()) {
        return Some(None);
    }
    let mut styles = std::collections::BTreeMap::new();
    let mut fonts: Vec<FileFont> = Vec::new();
    let mut faces = std::collections::BTreeMap::<String, Arc<dyn vectorcraft_doc::text::FileFontFace>>::new();
    for piece in pieces {
        let in_use = piece.file_fonts_in_use();
        for run in &piece.runs {
            let style = (&run.style.font_family, &run.style.font_style);
            let font = in_use.iter().find(|f| (&f.family, &f.style) == style);
            if styles.insert(style, font).is_some_and(|previous| previous != font) {
                return None;
            }
            if let Some(font) = font {
                // test-lint: allow repeat-scan-in-loop the list holds at most MAX_FILE_FONTS (64) fonts
                if !fonts.contains(font) {
                    if fonts.len() == MAX_FILE_FONTS {
                        return None;
                    }
                    fonts.push(font.clone());
                }
                if let Some(face) = piece.file_fonts.as_ref().and_then(|f| f.face(&font.key)) {
                    if faces.get(&font.key).is_some_and(|previous| previous.id() != face.id()) {
                        return None;
                    }
                    faces.insert(font.key.clone(), face);
                }
            }
        }
    }
    if fonts.is_empty() {
        return Some(None);
    }
    let mut kept = FileFonts::new(fonts, "");
    kept.bind(faces.into_iter().collect());
    Some(Some(Box::new(kept)))
}

/// Do the regions of made type in the slots that `keep` takes cover most of `object`? A slot's
/// region is its box in `held` (none: it holds nothing), its region past the end of `held`.
pub(super) fn covered(object: &[Arc<Node>], content: &[Content], held: &[Option<Rect>], keep: impl Fn(usize) -> bool) -> bool {
    let Some(r) = extent(object) else { return false };
    let inside: f64 = content
        .iter()
        .enumerate()
        .filter_map(|(k, c)| match c {
            Content::Made(_, Some(region), ..) => {
                held.get(k).copied().unwrap_or(Some(*region)).map(|h| h.intersect(r).area()).filter(|a| *a > 0.0 && keep(k))
            }
            _ => None,
        })
        .sum();
    inside >= 0.5 * r.area().max(1e-9)
}

/// Where the made type in slot `k` that draws in `region` holds the page's type: the slot's two
/// boxes in `boxes` (see [`matched_box`]) when `region` is the box round them, else `region` twice.
pub(super) fn region_boxes(boxes: &[Option<[Rect; 2]>], k: usize, region: Rect) -> [Rect; 2] {
    boxes.get(k).copied().flatten().filter(|[a, b]| a.union(*b) == region).unwrap_or([region, region])
}

/// The box round `parts`.
pub(super) fn extent(parts: &[Arc<Node>]) -> Option<Rect> {
    parts.iter().filter_map(|n| n.visual_bounds()).reduce(|a, b| a.union(b))
}

/// Where a text object draws: its visual box, point type that has no layout laid out first, in
/// the fonts the import has ([`vectorcraft_text::FontDb::global`]), so the box depends on which
/// fonts are installed, as the opened document's does. Any point type without a layout is laid
/// out, not only type made from the file's text document, which is the type that has none during
/// the import (the page's own type is measured when it is read). Without a layout the box of point
/// type is an estimate that runs right from its anchor
/// ([`vectorcraft_doc::TextObject::estimate_bounds`]): beside where right-aligned type draws, over
/// one half of centered type, across vertical type, and as wide as an average font would set it,
/// which can be wider than the type is. The node keeps no layout: the document's type is measured
/// when it opens. The lines of white space alone have no width in a layout's box, so the box of such
/// point type holds its ink too, also where it was measured before: its underlines and its
/// strikethroughs. Any other object's box is its visual box.
///
/// `made_only` matches made type with the page's type by this box ([`matched_box`] lays type on a
/// path out too); `plan` doesn't match by it yet.
/// The page comparison's type areas use it for every file's layers, those `plan` fills included.
pub(super) fn drawn_box(node: &Node) -> Option<Rect> {
    let NodeKind::Text(t) = &node.kind else { return node.visual_bounds() };
    let blank = t.runs.iter().all(|r| r.text.trim().is_empty());
    if !matches!(t.kind, vectorcraft_doc::TextKind::Point) || (t.cached_bounds.is_some() && !blank) {
        return node.visual_bounds();
    }
    let (bounds, ink) = t.cached_bounds.zip(t.ink()).unwrap_or_else(|| {
        let (layout, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), t);
        (layout.bounds, ink)
    });
    let mut laid = node.clone();
    if let NodeKind::Text(t) = &mut laid.kind {
        t.cached_bounds = Some(ink.filter(|_| blank).map_or(bounds, |ink| bounds.union(ink)));
    }
    laid.visual_bounds()
}

/// The boxes made type is matched with the page's type by in `made_only`: [`drawn_box`] twice, but
/// for type on a path, its visual box (its path's) and the box of its glyphs laid out in the fonts
/// the import has (grown by their strokes). The glyphs stand off the path by their size: outside
/// the path's box round the outside of a circle, under it where they hang from a path, above a
/// shallow arc. The path's box stays in (`made_content` puts the region where the story lies in its
/// place for a level or upright straight path, whose box has no area), so where the layout spaces
/// the glyphs tighter than the page does, the page's type it held is still held. The page's type is
/// held by either box, not by the box round both: that also holds space neither draws in, beside
/// the glyphs above a path that runs on past them and then bends. The node keeps no layout. The page comparison's type areas keep
/// [`drawn_box`].
pub(super) fn matched_box(node: &Node) -> Option<[Rect; 2]> {
    if let NodeKind::Text(t) = &node.kind
        && matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. })
    {
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let glyphs = path_glyph_box(node, t, &laid);
        return match (node.visual_bounds(), glyphs) {
            (Some(path), Some(glyphs)) => Some([path, glyphs]),
            (one, other) => one.or(other).map(|b| [b, b]),
        };
    }
    drawn_box(node).map(|b| [b, b])
}

/// The visible glyphs of an already laid-out path frame, including the text and its strokes.
pub(super) fn path_glyph_box(node: &Node, text: &vectorcraft_doc::TextObject, laid: &vectorcraft_text::TextLayout) -> Option<Rect> {
    let (own, chars) = (node.appearance.outset(), text.char_stroke_outsets());
    Some(laid.bounds)
        .filter(|b| !laid.glyphs.is_empty() && !b.is_zero_area() && b.is_finite())
        .map(|b| text.xf.transform_rect_bbox(b).inflate(own.max(chars.x), own.max(chars.y)))
        .filter(|b| !b.is_zero_area() && b.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the notes of something left out for a limit, or for a part that isn't read, say, and those of
    /// objects that come in as drawn art, of masks that don't clip and of names and links that aren't kept.
    const LEFT_OUT: &[&str] = &[
        "left out",
        "cut short",
        "were shortened",
        "past VectorCraft's",
        "past the first",
        "past its limits",
        "couldn't be read",
        "could not be read",
        "partly read",
        "weren't all read",
        "as its drawn",
        "as their drawn",
        "came in as drawn",
        "the envelope's drawn",
        "keeps its drawn",
        "doesn't clip",
        "don't clip",
        "does not clip",
        "could not clip",
        "shortened names",
        "lost the link",
    ];

    /// The texts of the reader's sources with one of [`LEFT_OUT`] that aren't notes of a loss, and why.
    const NO_LOSS: &[&str] = &[
        // The document has that type as the outlines the page draws.
        crate::import::native::build::UNSEEN_TEXT,
        // A kind of art, which the note of the art left out names.
        "whole blends and masked objects with symbols that are left out",
        // Notes of a file of spacing sets, which isn't a document.
        "the space at the start of a paragraph's first line was left out",
        // What a PostScript error means. The note it is in says the file is read up to an error.
        "data the program reads is damaged or cut short, or the program asks for a position in a file that has none",
        // Why a file opens as its preview or is read up to an error. The note it is in is one of the two below.
        "1; its layers couldn't be read either (1)",
        // The format of the opened file decides about these two: Save asks for EPS and `.ai`.
        "this file's PostScript couldn't be read (1): 1",
        "the file was read up to an error (1): what follows it was left out",
    ];

    /// The string literals with one of [`LEFT_OUT`] in the Rust source `text`, without those in comments and in modules
    /// of tests: lines that a `\` joins as one, and `1` for each value a literal formats. A literal that starts with
    /// a named text isn't listed, as that text is a literal of its own.
    fn notes_in(text: &str) -> Vec<String> {
        let mut code = String::new();
        let (mut test, mut module) = (false, false);
        for line in text.lines() {
            if module {
                module = line != "}";
                continue;
            }
            if test && line.contains("mod ") && line.ends_with('{') {
                module = true;
                continue;
            }
            test = line == "#[cfg(test)]";
            let line = line.trim_start();
            if !line.starts_with("//") {
                let trailing = line.find(" // ").filter(|&at| line[..at].matches('"').count() % 2 == 0);
                code.push_str(&line[..trailing.unwrap_or(line.len())]);
                code.push('\n');
            }
        }
        let mut found = vec![];
        for (at, _) in LEFT_OUT.iter().flat_map(|part| code.match_indices(part)) {
            let start = code[..at].rfind('"').map_or(0, |quote| quote + 1);
            let end = at + code[at..].find('"').expect("the end of the literal");
            let mut note = String::new();
            for (i, part) in code[start..end].replace("\\\n", "").split('{').enumerate() {
                note.push_str(if i == 0 { part } else { "1" });
                note.push_str(if i == 0 { "" } else { part.split_once('}').map_or("", |(_, rest)| rest) });
            }
            if !code[start..].starts_with('{') || !code[start + 1..].starts_with(|c: char| c.is_ascii_uppercase()) {
                found.push(note);
            }
        }
        found
    }

    /// Every note in the reader's sources that says something of the file is left out is a loss, so that Save asks
    /// before it writes over the file. A new note that isn't one is added to [`is_loss`], or to `NO_LOSS` with the reason.
    #[test]
    fn every_note_of_something_left_out_is_a_loss() {
        let mut folders = vec![vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut notes = BTreeSet::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                // test-lint: allow reads-source the test checks the notes in the reader's sources
                let source = name.ends_with(".rs") && !name.starts_with("tests");
                if path.is_dir() {
                    folders.push(path);
                } else if source {
                    notes.extend(notes_in(&std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        for known in [PAGE_TYPE_LEFT_OUT, ai::FONT_NAMES_CUT, ai::TYPE_PAINTS_LEFT_OUT, crate::import::ate::TABS_LEFT_OUT, graphics::FAR_AWAY] {
            assert!(notes.contains(known), "{known}, in {notes:?}");
        }
        let missing: Vec<&String> = notes.iter().filter(|n| !is_loss(n) && !NO_LOSS.contains(&n.as_str())).collect();
        assert!(missing.is_empty(), "Save would write over the file without a question: {missing:#?}");
        let unused: Vec<_> = NO_LOSS.iter().filter(|n| is_loss(n) || !notes.contains(**n)).collect();
        assert!(unused.is_empty(), "no such note, or a loss: {unused:#?}");
        // A reason after the note, or a placed file's name for it before, leaves it a loss.
        for note in PARTS_LEFT_OUT.iter().chain(&READER_LOSSES).chain(&ai::READ_LOSSES) {
            assert!(is_loss(&format!("{note} (it has too many objects)")) && is_loss(&format!("a placed EPS file: {note}")), "{note}");
        }
        // The document keeps the bytes of a placed file, so its objects are not lost.
        let drawn = ai::DRAWN_NOTES.iter().map(|note| format!("{note} (2)"));
        for note in drawn.chain(["symbols (1): they came in as the page's art".to_string()]) {
            let placed = format!("a placed EPS file: {note}");
            let twice = format!("a placed EPS file: {placed}");
            assert_eq!([&note, &placed, &twice].map(|n| is_loss(n)), [true, false, false], "{note}");
        }
    }

    /// A name from the file that has the words of a loss doesn't make the note that gives the name one.
    #[test]
    fn a_name_with_the_words_of_a_loss_is_none() {
        for name in PARTS_LEFT_OUT.iter().chain(&READER_LOSSES).chain(&ai::READ_LOSSES) {
            let odd =
                format!("the name `{name}` isn't UTF-8 and was read as Mac Roman: if it looks wrong, open the file with another legacyNameEncoding");
            let ink = format!("the file gives no process equivalent for the {name} ink: it shows as black");
            let layer = format!("{SHOWN_NOT_ON_PAGE}: {name} (1)");
            for note in [odd, ink, layer] {
                assert!(!is_loss(&note) && !is_loss(&format!("a placed EPS file: {note}")), "{note}");
            }
        }
    }

    /// Pieces of type join while their fonts fit the limit of one text, and a font named again takes no more room.
    #[test]
    fn joined_type_keeps_at_most_the_fonts_one_text_can_name() {
        let pieces: Vec<vectorcraft_doc::TextObject> = (0..=MAX_FILE_FONTS)
            .map(|i| {
                let family = format!("Family {i}");
                let style = vectorcraft_doc::CharStyle { font_family: family.clone(), ..Default::default() };
                let font = FileFont { family, style: style.font_style.clone(), key: format!("font {i}") };
                let mut text = vectorcraft_doc::TextObject::point(Point::ZERO, "a", style);
                text.file_fonts = Some(Box::new(FileFonts::new(vec![font], "a")));
                text
            })
            .collect();
        let (last, fitting) = pieces.split_last().unwrap();
        let mut joined: Vec<&vectorcraft_doc::TextObject> = fitting.iter().chain([&pieces[0]]).collect();
        assert_eq!(joined_file_fonts(&joined).flatten().expect("the fonts fit").fonts.len(), MAX_FILE_FONTS);
        joined.push(last);
        assert!(joined_file_fonts(&joined).is_none());
    }

    /// The notes on left-out art and symbols name the first five kinds or names, and say how many more there are.
    #[test]
    fn notes_name_the_first_five_and_count_the_rest() {
        let names = |n: usize| -> BTreeSet<String> { ["a", "b", "c", "d", "e", "f", "g"].into_iter().take(n).map(String::from).collect() };
        assert_eq!(hidden_art_note(names(0)), None);
        for (n, list) in [(2, "(a, b)"), (5, "(a, b, c, d, e)"), (7, "(a, b, c, d, e, 2 more)")] {
            assert_eq!(hidden_art_note(names(n)), Some(format!("{ART_LEFT_OUT} {list}, left out of them")));
            assert_eq!(left_out_art_note(names(n)), format!("{SHOWN_ART_LEFT_OUT} {list}"));
            assert_eq!(symbols_note(names(n)), format!("{SYMBOLS_LEFT_OUT} {list}"));
        }
    }

    /// `n` with every id in it 0, its masks' art included.
    fn without_ids(n: &Node) -> Node {
        let mut n = n.clone();
        n.resolve_blend_matches();
        n.id = NodeId(0);
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            m.art = Arc::new(without_ids(&m.art));
        }
        n.remap_blend_child_ids(|n| {
            if let Some(children) = n.children_mut() {
                for c in children.iter_mut() {
                    *c = Arc::new(without_ids(c));
                }
            }
        });
        n
    }

    /// Is `m` the mask `like`, ids aside (a part's mask and a copy of one have art of ids of their own)?
    fn same_mask(m: Option<&vectorcraft_doc::OpacityMask>, like: &vectorcraft_doc::OpacityMask) -> bool {
        let bare = |m: &vectorcraft_doc::OpacityMask| vectorcraft_doc::OpacityMask { art: Arc::new(without_ids(&m.art)), ..m.clone() };
        m.is_some_and(|m| bare(m) == bare(like))
    }

    /// The ids of `n` and of what it holds, its masks' art included.
    fn all_ids(n: &Node, out: &mut Vec<NodeId>) {
        out.push(n.id);
        if let Some(m) = &n.extras().mask {
            all_ids(&m.art, out);
        }
        for c in n.children().into_iter().flatten() {
            all_ids(c, out);
        }
    }

    /// Made point type's box is where its alignment and orientation draw it: right-aligned type
    /// before its anchor, centered type round it, vertical type down from it. Its node keeps no
    /// layout.
    #[test]
    fn made_point_type_s_box_is_where_its_alignment_and_orientation_draw_it() {
        use vectorcraft_doc::{CharStyle, Justify, TextObject};
        let anchor = 300.0;
        let boxed = |justify: Justify, vertical: bool| {
            let mut t = TextObject::point(Point::new(anchor, 200.0), "Wide heading", CharStyle { size: 40.0, ..CharStyle::default() });
            t.para.justify = justify;
            for p in t.para_styles_mut() {
                p.justify = justify;
            }
            t.vertical = vertical;
            let node = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
            let b = drawn_box(&node).unwrap();
            assert!(matches!(&node.kind, NodeKind::Text(t) if t.cached_bounds.is_none()));
            b
        };
        let (left, right, centered, down) =
            (boxed(Justify::Left, false), boxed(Justify::Right, false), boxed(Justify::Center, false), boxed(Justify::Left, true));
        assert!(left.x0 > anchor - 20.0 && left.width() > 100.0, "{left:?}");
        assert!(right.x1 < anchor + 20.0 && (right.width() - left.width()).abs() < 1.0, "{right:?}");
        assert!((centered.center().x - anchor).abs() < 20.0 && (centered.width() - left.width()).abs() < 1.0, "{centered:?}");
        assert!(down.height() > 2.0 * down.width() && down.height() > 100.0, "{down:?}");
    }

    /// The box of point type of spaces alone holds the underline and the strikethrough they have, whether
    /// the type was measured before or not.
    #[test]
    fn the_box_of_lined_spaces_holds_their_lines() {
        use vectorcraft_doc::{CharStyle, TextObject};
        let boxed = |underline: bool, strikethrough: bool, measured: bool| {
            let style = CharStyle { size: 40.0, underline, strikethrough, ..CharStyle::default() };
            let mut t = TextObject::point(Point::new(300.0, 200.0), "     ", style);
            if measured {
                crate::import::file_fonts::remeasure(&mut t);
            }
            drawn_box(&Node::new(NodeId(1), NodeKind::Text(Box::new(t))))
        };
        for measured in [false, true] {
            let b = boxed(false, false, measured);
            assert!(b.is_none_or(|b| b.is_zero_area()), "nothing is drawn, measured: {measured}, {b:?}");
        }
        for (underline, strikethrough) in [(true, false), (false, true)] {
            let b = boxed(underline, strikethrough, false).unwrap();
            // Five spaces at 40 points, each between 0.1 and 1 em wide.
            assert!((b.x0 - 300.0).abs() < 1.0 && b.width() > 20.0 && b.width() < 201.0, "{underline} {strikethrough}: {b:?}");
            assert!(b.y0 < 200.0 && b.height() < 100.0, "{underline} {strikethrough}: {b:?}");
            assert_eq!(boxed(underline, strikethrough, true), Some(b), "{underline} {strikethrough}, measured");
        }
    }

    /// The strokes of characters on a path that are three times as wide as they are tall reach three
    /// times as far beside the glyphs as above them.
    #[test]
    fn the_box_of_unevenly_scaled_type_on_a_path_follows_its_strokes_in_each_direction() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};
        let boxed = |stroke: Paint| {
            let mut t = TextObject::point(Point::ZERO, "TOP", CharStyle { size: 30.0, stroke, stroke_width: 4.0, ..CharStyle::default() });
            t.xf = craft_geom::Affine::scale_non_uniform(3.0, 1.0);
            let points = [Point::new(5.0, 100.0), Point::new(195.0, 100.0)];
            t.kind = TextKind::OnPath { path: PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
            let node = Node::new(NodeId(1), NodeKind::Text(Box::new(t.clone())));
            path_glyph_box(&node, &t, &laid).expect("the glyphs have a box")
        };
        let (plain, stroked) = (boxed(Paint::None), boxed(Paint::solid(Color::BLACK)));
        let past = [plain.x0 - stroked.x0, plain.y0 - stroked.y0, stroked.x1 - plain.x1, stroked.y1 - plain.y1];
        for (side, want) in past.into_iter().zip([6.0, 2.0, 6.0, 2.0]) {
            assert!((side - want).abs() < 1e-9, "{side}, not {want}, of {past:?}");
        }
    }

    /// The ids of the nodes of each text object that shows and of each that doesn't, of two texts in the same
    /// place with a stroke before and after them (1 to 4), on a layer that shows (`on`) or not.
    fn text_object_ids(on: bool, visible: [bool; 4], art_pages: Option<&ArtPages>) -> [Vec<Vec<u64>>; 2] {
        use vectorcraft_doc::{Appearance, TextObject};
        let text = |id: u64| Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), "Sale", Default::default()))));
        let mark = craft_geom::shapes::rectangle(Rect::new(14.0, 42.0, 20.0, 48.0));
        let stroke = |id: u64| Node::path(NodeId(id), mark.clone(), Appearance::default_art());
        let mut nodes = [stroke(1), text(2), text(3), stroke(4)];
        for (n, visible) in nodes.iter_mut().zip(visible) {
            n.visible = visible;
        }
        let (mut shown, mut hidden) = (vec![], vec![]);
        text_objects(&nodes.map(Arc::new), on, &LineStrokes::new(), art_pages, &mut shown, &mut hidden);
        [shown, hidden].map(|objects| objects.iter().map(|o| o.iter().map(|n| n.id.0).collect::<Vec<_>>()).collect::<Vec<_>>())
    }

    /// Text in the same place, with a stroke before and after it, is one text object where all of it
    /// shows. Where some of it is hidden, only what shows alike is.
    #[test]
    fn hidden_type_is_no_part_of_a_text_object_that_shows() {
        let found = |on, visible| text_object_ids(on, visible, None);
        assert_eq!(found(true, [true; 4]), [vec![vec![1, 2, 3, 4]], vec![]]);
        assert_eq!(found(true, [false; 4]), [vec![], vec![vec![1, 2, 3, 4]]]);
        assert_eq!(found(true, [true, true, false, false]), [vec![vec![1, 2]], vec![vec![3, 4]]]);
        assert_eq!(found(true, [false, true, true, false]), [vec![vec![2, 3]], vec![]]);
        // On a hidden layer, none of them shows.
        assert_eq!(found(false, [true, true, false, false]), [vec![], vec![vec![1, 2, 3, 4]]]);
        assert_eq!(found(false, [false, true, true, false]), [vec![], vec![vec![1, 2, 3, 4]]]);
    }

    /// Text and strokes that different pages drew are not one text object, also where they lie in the same
    /// place. A node whose page isn't known joins as if there were no pages.
    #[test]
    fn text_objects_keep_text_and_strokes_of_different_pages_apart() {
        let found = |pages: Option<&ArtPages>| text_object_ids(true, [true; 4], pages);
        let two = ArtPages::new(vec![NodeId(1), NodeId(3)], NodeId(5));
        assert_eq!(found(Some(&two)), [vec![vec![1, 2], vec![3, 4]], vec![]]);
        let strokes_apart = ArtPages::new(vec![NodeId(1), NodeId(2), NodeId(4)], NodeId(5));
        assert_eq!(found(Some(&strokes_apart)), [vec![vec![2, 3]], vec![]]);
        let one = ArtPages::new(vec![NodeId(1)], NodeId(5));
        let partial = ArtPages::new(vec![NodeId(1)], NodeId(3));
        for pages in [Some(&one), Some(&partial), None] {
            assert_eq!(found(pages), [vec![vec![1, 2, 3, 4]], vec![]]);
        }
    }

    /// The outline of a line round glyphs the page kept as outlines is part of the text object, as a
    /// stroke is. Those glyphs' own fill is not.
    #[test]
    fn the_outlined_stroke_of_glyphs_kept_as_outlines_is_part_of_the_text_object() {
        use vectorcraft_doc::{Appearance, TextObject};
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), "Sale", Default::default()))));
        let found = |name: &str| {
            let shape = craft_geom::shapes::rectangle(Rect::new(14.0, 42.0, 20.0, 48.0));
            let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
            let mut glyphs = Node::path(NodeId(2), shape, look);
            glyphs.name = Some(name.into());
            let (mut shown, mut hidden) = (vec![], vec![]);
            text_objects(&[text.clone(), glyphs].map(Arc::new), true, &LineStrokes::new(), None, &mut shown, &mut hidden);
            shown.iter().map(Vec::len).collect::<Vec<_>>()
        };
        assert_eq!(found("<Text Stroke Outlines>"), [2]);
        assert_eq!(found("<Text Outlines>"), [1]);
    }

    /// The fill of a shape whose line is outlined is part of a text object it is inside of. That of
    /// a larger shape is not, nor is the one dash its line shows by the text, whichever of the shape
    /// and the text is drawn first.
    #[test]
    fn a_large_fill_with_a_short_outlined_dash_is_no_part_of_a_text_object() {
        use vectorcraft_doc::{Appearance, TextObject};
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), "Sale", Default::default()))));
        let filled = |id: u64, name: &str, shape: Rect| {
            let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(shape), look);
            n.name = Some(name.into());
            n
        };
        let dash = Rect::new(14.0, 47.0, 15.0, 49.0);
        // The ids of the nodes of the text object, with the shape drawn after the text and before it.
        let found = |shape: Rect, line: Rect| {
            let (fill, line) = (filled(2, STROKED_FILL, shape), filled(3, LINE_OUTLINE, line));
            [[text.clone(), fill.clone(), line.clone()], [fill, line, text.clone()]].map(|nodes| {
                let (mut shown, mut hidden) = (vec![], vec![]);
                text_objects(&nodes.map(Arc::new), true, &LineStrokes::new(), None, &mut shown, &mut hidden);
                shown.iter().map(|o| o.iter().map(|n| n.id.0).collect::<Vec<_>>()).collect::<Vec<_>>()
            })
        };
        assert_eq!(found(Rect::new(14.0, 42.0, 20.0, 48.0), dash), [vec![vec![1, 2, 3]], vec![vec![2, 3, 1]]]);
        assert_eq!(found(Rect::new(14.0, -200.0, 300.0, 48.0), dash), [vec![vec![1]], vec![vec![1]]]);
        // A fill about 9 pt out of the text, within reach of the dash that is within reach of the text.
        let by_dash = found(Rect::new(1.0, 42.0, 20.0, 48.0), Rect::new(6.0, 47.0, 15.0, 49.0));
        assert_eq!(by_dash, [vec![vec![1]], vec![vec![1]]]);
    }

    /// The outline of a stretched line, and the fill under it, are part of a text object where a
    /// stroke of the line's mean weight is: however far the outline reaches in one direction, and
    /// not when the path goes on past the type, as far as its dashes show.
    #[test]
    fn the_outline_of_a_stretched_line_joins_type_as_its_stroke_does() {
        use vectorcraft_doc::{Appearance, TextObject};
        let text = |id: u64, x: f64| {
            let t = TextObject::point(Point::new(x, 50.0), "Sale", Default::default());
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        let art = |id: u64, name: &str, r: Rect| {
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(r), Appearance::default());
            n.name = Some(name.into());
            Arc::new(n)
        };
        let found = |nodes: &[Arc<Node>], line: Rect| {
            let (mut shown, mut hidden) = (vec![], vec![]);
            text_objects(nodes, true, &LineStrokes::from([(NodeId(3), art(3, LINE_OUTLINE, line))]), None, &mut shown, &mut hidden);
            // The object holds the stroke, as wide as an even one, for what matches it later.
            for n in shown.iter().flatten().filter(|n| n.id == NodeId(3)) {
                assert_eq!(n.visual_bounds(), Some(line));
            }
            shown.iter().map(|o| o.iter().map(|n| n.id.0).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let letters = Rect::new(14.0, 42.0, 20.0, 48.0);
        // 40 pt past the letters on each side, over the type further along the line.
        let (fill, wide) = (art(2, STROKED_FILL, letters), art(3, LINE_OUTLINE, letters.inflate(40.0, 1.0)));
        let far = text(4, 52.0);
        let even = letters.inflate(3.0, 3.0);
        assert_eq!(found(&[text(1, 10.0), fill.clone(), wide.clone(), far.clone()], even), [vec![1, 2, 3], vec![4]]);
        assert_eq!(found(&[fill, wide, text(1, 10.0), far], even), [vec![2, 3, 1], vec![4]]);
        // The one dash of a long path shows on the letters: its stroke is as long as the path.
        let long = Rect::new(14.0, 42.0, 300.0, 48.0);
        let (fill, dash) = (art(2, STROKED_FILL, long), art(3, LINE_OUTLINE, letters));
        assert_eq!(found(&[text(1, 10.0), fill.clone(), dash.clone(), text(4, 200.0)], long), [vec![1], vec![4]]);
        assert_eq!(found(&[fill, dash, text(1, 10.0), text(4, 200.0)], long), [vec![1], vec![4]]);
    }

    /// Past the limits, the slots of type that looks draw go, in groups too, and other slots stay.
    #[test]
    fn look_type_slots_are_dropped_from_groups() {
        let mut doc = Document::new(100.0, 100.0);
        let mut slot = |name: &str| {
            let mut n = Node::group(doc.alloc_id(), vec![]);
            n.name = Some(name.into());
            Arc::new(n)
        };
        let (look, own) = (slot("\u{0}text:look"), slot("\u{0}text0:0"));
        let inner = Arc::new(Node::group(NodeId(90), vec![look.clone(), own.clone()]));
        let mut nodes = vec![look, inner];
        let collected = |nodes: &[Arc<Node>]| {
            let mut infos = vec![];
            collect_slots(nodes, true, &mut infos);
            infos
        };
        let stories = |infos: &[SlotInfo]| infos.iter().map(|i| (i.story, i.look.is_some())).collect::<Vec<_>>();
        // Within the limits, they stay.
        let mut infos = collected(&nodes);
        limit_look_slots(&mut nodes, &mut infos, 10, false);
        assert_eq!(stories(&infos), [(None, true), (None, true), (Some(0), false)]);
        assert_eq!(stories(&collected(&nodes)), stories(&infos));
        // Slots of blends' key objects beside them don't count towards the limits.
        let key = |id: u64| SlotInfo { id: NodeId(id), story: Some(1), frame: 0, shown: false, art_path: None, look: None, group: None, key: true };
        infos.extend((1000..1010).map(key));
        limit_look_slots(&mut nodes, &mut infos, MAX_PAIRS / 3, false);
        assert_eq!((infos.len(), infos.iter().filter(|i| i.look.is_some()).count()), (13, 2));
        infos.retain(|i| !i.key);
        // Three slots and a third of `MAX_PAIRS` pieces of the page's type, and more, are past them.
        let mut past = nodes.clone();
        let mut past_infos = collected(&past);
        limit_look_slots(&mut past, &mut past_infos, MAX_PAIRS / 3 + 1, false);
        assert_eq!(stories(&past_infos), [(Some(0), false)]);
        assert_eq!(stories(&collected(&past)), stories(&past_infos));
        // With the page's type as outlines, they go within the limits too.
        limit_look_slots(&mut nodes, &mut infos, 10, true);
        assert_eq!(stories(&infos), [(Some(0), false)]);
        assert_eq!(stories(&collected(&nodes)), stories(&infos));
    }

    /// A text slot that is a wrap object, filled with the page's type in two parts, stays one
    /// wrap object: a group of the parts.
    #[test]
    fn a_wrapped_slot_filled_from_the_page_stays_one_wrap_object() {
        let mut doc = Document::new(100.0, 100.0);
        let mut slot = Node::group(doc.alloc_id(), vec![]);
        slot.name = Some("\u{0}text0:0".into());
        let wrap = vectorcraft_doc::TextWrap { offset: 3.0, invert: true };
        slot.extras_mut().wrap = Some(wrap);
        let part = |doc: &mut Document, x: f64| {
            let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "Part", Default::default());
            Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t))))
        };
        let parts = vec![part(&mut doc, 10.0), part(&mut doc, 60.0)];
        let mut nodes = vec![Arc::new(slot)];
        let mut content = vec![Content::Page(parts)].into_iter();
        let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
        let slot = nodes[0].id;
        fill_slots(&mut doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].extras().wrap, Some(wrap));
        let NodeKind::Group { children, .. } = &nodes[0].kind else { panic!("a group: {:?}", nodes[0].kind) };
        assert_eq!(children.len(), 2);
        assert!(children.iter().all(|c| c.extras().wrap.is_none() && matches!(c.kind, NodeKind::Text(_))));
        // The slot became the group, which holds its two text objects.
        assert_eq!(filled.get(&slot), Some(&Filled { text: children.iter().map(|c| c.id).collect(), objects: vec![nodes[0].id] }));
    }

    /// A text slot's URL and data go to the type that fills it: to made type, to the page's one text
    /// object, and to the first text object of the page's parts when there are several, which stay
    /// apart.
    #[test]
    fn a_slots_url_and_data_are_its_types() {
        let mut doc = Document::new(100.0, 100.0);
        let text = |doc: &mut Document, x: f64| {
            let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "Part", Default::default());
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)))
        };
        let url = "https://example.com/a";
        let fill_slot = |doc: &mut Document, content: Content, tagged: bool, wrap: Option<vectorcraft_doc::TextWrap>| {
            let mut slot = Node::group(doc.alloc_id(), vec![]);
            slot.name = Some("\u{0}text0:0".into());
            slot.extras_mut().wrap = wrap;
            if tagged {
                slot.edit_attrs(|a| {
                    a.url = url.into();
                    a.data.push(("Kind".into(), "title".into()));
                });
            }
            let mut nodes = vec![Arc::new(slot)];
            let mut content = vec![content].into_iter();
            let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
            fill_slots(doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled).unwrap();
            nodes
        };
        let fill = |doc: &mut Document, content: Content, tagged: bool| fill_slot(doc, content, tagged, None);
        let of = |n: &Node| n.extras().attrs.as_ref().map(|a| (a.url.clone(), a.data.clone()));
        let want = Some((url.to_string(), vec![("Kind".to_string(), "title".to_string())]));
        let made = Content::Made(Box::new(text(&mut doc, 10.0)), None, true);
        let page = Content::Page(vec![Arc::new(text(&mut doc, 10.0))]);
        for content in [made, page] {
            let nodes = fill(&mut doc, content, true);
            assert!(matches!(nodes.as_slice(), [n] if matches!(n.kind, NodeKind::Text(_)) && of(n) == want), "{nodes:?}");
        }
        // The first part is a stroke round the type.
        let stroke = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)), Default::default());
        let parts = vec![Arc::new(stroke), Arc::new(text(&mut doc, 10.0)), Arc::new(text(&mut doc, 60.0))];
        let nodes = fill(&mut doc, Content::Page(parts.clone()), true);
        assert_eq!(nodes.iter().map(|n| of(n)).collect::<Vec<_>>(), [None, want.clone(), None], "{nodes:?}");
        let nodes = fill(&mut doc, Content::Page(parts.clone()), false);
        assert_eq!(nodes.iter().map(|n| of(n)).collect::<Vec<_>>(), [None, None, None], "{nodes:?}");
        // The page's type is in a group of its own after the stroke.
        let group = Node::group(doc.alloc_id(), vec![parts[1].clone()]);
        let nodes = fill(&mut doc, Content::Page(vec![parts[0].clone(), Arc::new(group)]), true);
        assert_eq!(nodes.iter().map(|n| of(n)).collect::<Vec<_>>(), [None, want.clone()], "{nodes:?}");
        // A wrap object's parts are in a group, which takes them.
        let wrap = vectorcraft_doc::TextWrap { offset: 3.0, invert: false };
        let nodes = fill_slot(&mut doc, Content::Page(parts), true, Some(wrap));
        let [group] = nodes.as_slice() else { panic!("one group: {nodes:?}") };
        assert_eq!(of(group), want);
        assert!(group.children().is_some_and(|c| c.len() == 3 && c.iter().all(|n| of(n).is_none())), "{group:?}");
    }

    /// A text slot with an opacity mask hands it to the type that fills it: to made type, to the
    /// page's one text object, and to a group of the page's parts when there are several. A page part
    /// with a mask of its own keeps it, and each part beside it without one takes the slot's: the
    /// copies have ids of their own, those of a mask in the mask's art included.
    #[test]
    fn a_masked_slot_hands_its_opacity_mask_to_its_type() {
        let mut doc = Document::new(100.0, 100.0);
        let rect = || craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0));
        // The mask's art holds an object with a mask of its own.
        let mut inner = Node::path(doc.alloc_id(), rect(), Default::default());
        inner.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::path(doc.alloc_id(), rect(), Default::default()), true)));
        let mask = vectorcraft_doc::OpacityMask::new(Node::group(doc.alloc_id(), vec![Arc::new(inner)]), true);
        let text = |doc: &mut Document, x: f64| {
            let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "SCHOOL", Default::default());
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)))
        };
        let fill = |doc: &mut Document, content: Content| {
            let mut slot = Node::group(doc.alloc_id(), vec![]);
            slot.name = Some("\u{0}text0:0".into());
            slot.extras_mut().mask = Some(Box::new(mask.clone()));
            let mut nodes = vec![Arc::new(slot)];
            let mut content = vec![content].into_iter();
            let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
            fill_slots(doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled).unwrap();
            nodes
        };
        // Made type.
        let made = text(&mut doc, 10.0);
        let nodes = fill(&mut doc, Content::Made(Box::new(made), None, true));
        assert!(matches!(nodes.as_slice(), [n] if matches!(n.kind, NodeKind::Text(_))), "{nodes:?}");
        assert_eq!(nodes[0].extras().mask.as_deref(), Some(&mask));
        // The page's one text object.
        let part = Arc::new(text(&mut doc, 10.0));
        let nodes = fill(&mut doc, Content::Page(vec![part]));
        assert!(matches!(nodes.as_slice(), [n] if matches!(n.kind, NodeKind::Text(_))), "{nodes:?}");
        assert_eq!(nodes[0].extras().mask.as_deref(), Some(&mask));
        // The page's two parts: a group of them takes it, and they keep none.
        let parts = vec![Arc::new(text(&mut doc, 10.0)), Arc::new(text(&mut doc, 60.0))];
        let nodes = fill(&mut doc, Content::Page(parts));
        let [group] = nodes.as_slice() else { panic!("one group: {nodes:?}") };
        assert_eq!(group.extras().mask.as_deref(), Some(&mask));
        let children = group.children().expect("a group");
        assert!(children.len() == 2 && children.iter().all(|c| c.extras().mask.is_none() && matches!(c.kind, NodeKind::Text(_))));
        // A part the page masks already keeps its own mask, and nothing masks it twice.
        let own = vectorcraft_doc::OpacityMask::new(Node::group(doc.alloc_id(), vec![]), false);
        let mut masked = text(&mut doc, 10.0);
        masked.extras_mut().mask = Some(Box::new(own.clone()));
        let nodes = fill(&mut doc, Content::Page(vec![Arc::new(masked.clone())]));
        assert!(matches!(nodes.as_slice(), [n] if same_mask(n.extras().mask.as_deref(), &own)), "{nodes:?}");
        // So does one of several parts of a see-through slot, which go into a group with the slot's
        // opacity: the group doesn't take the slot's mask, and each plain part beside it does.
        masked.opacity = 0.5;
        let mut plain = text(&mut doc, 60.0);
        plain.opacity = 0.5;
        let mut other = text(&mut doc, 80.0);
        other.opacity = 0.5;
        let mut slot = Node::group(doc.alloc_id(), vec![]);
        slot.name = Some("\u{0}text0:0".into());
        slot.opacity = 0.5;
        slot.extras_mut().mask = Some(Box::new(mask.clone()));
        let mut nodes = vec![Arc::new(slot)];
        let mut content = vec![Content::Page(vec![Arc::new(masked), Arc::new(plain), Arc::new(other)])].into_iter();
        let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
        fill_slots(&mut doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled).unwrap();
        let [group] = nodes.as_slice() else { panic!("one group: {nodes:?}") };
        assert!(group.opacity == 0.5 && group.extras().mask.is_none(), "{group:?}");
        let children = group.children().expect("a group");
        assert!(
            matches!(children.as_slice(), [a, b, c] if same_mask(a.extras().mask.as_deref(), &own)
                && [b, c].iter().all(|p| same_mask(p.extras().mask.as_deref(), &mask))),
            "{children:?}"
        );
        // No id is used twice, in the copies' art or in a mask within it.
        let mut ids = vec![];
        all_ids(group, &mut ids);
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
    }

    /// The copies of the slots' masks for the page's plain parts take their art's weight from one
    /// budget for the whole import: a copy past what is left is an error, and isn't made.
    #[test]
    fn copies_of_slot_masks_stay_within_one_budget() {
        let mut doc = Document::new(100.0, 100.0);
        let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)), Default::default());
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        let own = vectorcraft_doc::OpacityMask::new(Node::group(doc.alloc_id(), vec![]), false);
        // A part with a mask of its own and two plain parts: the second plain part takes a copy.
        let parts = |doc: &mut Document| -> Vec<Arc<Node>> {
            [10.0, 40.0, 70.0]
                .into_iter()
                .enumerate()
                .map(|(i, x)| {
                    let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "SCHOOL", Default::default());
                    let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
                    if i == 0 {
                        n.extras_mut().mask = Some(Box::new(own.clone()));
                    }
                    Arc::new(n)
                })
                .collect()
        };
        // Room for one copy: the first slot's plain parts are masked.
        let mut budget = MaskCopies::new(ai::art_weight(&mask.art));
        let mut first = parts(&mut doc);
        assert!(mask_plain_parts(&mut doc, &mut first, Some(&mask), &mut budget).is_ok());
        let slots = |p: &Arc<Node>| p.extras().mask.as_ref().map(|m| m.art.id);
        assert!(matches!(first.as_slice(), [_, a, b] if slots(a).zip(slots(b)).is_some_and(|(a, b)| a != b && ![a, b].contains(&own.art.id))));
        // The next slot's copy is past it, and isn't made.
        let mut second = parts(&mut doc);
        assert!(mask_plain_parts(&mut doc, &mut second, Some(&mask), &mut budget).is_err());
        assert!(matches!(second.as_slice(), [_, _, b] if b.extras().mask.is_none()));
    }

    /// Mask art that several of a page part's objects share is copied for each of them, with ids of
    /// its own: the copies after the first count toward the import's budget for mask copies, and
    /// past it filling the slot is an error.
    #[test]
    fn shared_mask_art_in_a_page_part_counts_toward_the_budget() {
        let mut doc = Document::new(100.0, 100.0);
        let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)), Default::default());
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        let weight = ai::art_weight(&mask.art);
        // One page part: a group of three text objects whose masks share one art.
        let fill = |doc: &mut Document, budget: usize| {
            let texts = [10.0, 40.0, 70.0].map(|x| {
                let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "SCHOOL", Default::default());
                let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
                n.extras_mut().mask = Some(Box::new(mask.clone()));
                Arc::new(n)
            });
            let part = Arc::new(Node::group(doc.alloc_id(), texts.to_vec()));
            let mut slot = Node::group(doc.alloc_id(), vec![]);
            slot.name = Some("\u{0}text0:0".into());
            let mut nodes = vec![Arc::new(slot)];
            let mut content = vec![Content::Page(vec![part])].into_iter();
            let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
            let done = with_mask_copies(budget, || {
                fill_slots(doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled)
            });
            (done, nodes)
        };
        // Room for the two copies after the first: each object's mask has art of its own ids.
        let (done, nodes) = fill(&mut doc, 2 * weight);
        assert_eq!(done, Ok(()));
        let mut ids = vec![];
        nodes.iter().for_each(|n| all_ids(n, &mut ids));
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert!(ids.len() > 4 && unique.len() == ids.len(), "{ids:?}");
        // One less is past it.
        let (past, _) = fill(&mut doc, 2 * weight - 1);
        assert!(matches!(&past, Err(e) if e.contains("opacity masks")), "{past:?}");
    }

    /// A copy of mask art that is one gradient mesh costs its points, which each copy holds anew: a
    /// budget of a few meshes' points runs out after about that many copies, however few objects
    /// the art has.
    #[test]
    fn copies_of_mesh_mask_art_count_its_points() {
        let mut doc = Document::new(100.0, 100.0);
        let mesh =
            vectorcraft_doc::GradientMesh::from_surface(31, 31, &|u, v| Point::new(u * 100.0, v * 100.0), &|_, _| vectorcraft_color::Color::WHITE);
        let points = mesh.points.len();
        let mask = vectorcraft_doc::OpacityMask::new(Node::new(doc.alloc_id(), NodeKind::Mesh(mesh)), true);
        // A part with a mask of its own and ten plain parts, with room for three meshes' points.
        let own = vectorcraft_doc::OpacityMask::new(Node::group(doc.alloc_id(), vec![]), false);
        let mut parts: Vec<Arc<Node>> = (0..11)
            .map(|i| {
                let t = vectorcraft_doc::TextObject::point(Point::new(f64::from(i) * 8.0, 50.0), "SCHOOL", Default::default());
                let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
                if i == 0 {
                    n.extras_mut().mask = Some(Box::new(own.clone()));
                }
                Arc::new(n)
            })
            .collect();
        let mut budget = MaskCopies::new(3 * points);
        let done = mask_plain_parts(&mut doc, &mut parts, Some(&mask), &mut budget);
        assert!(points > 500, "{points} points");
        assert!(done.is_err(), "{done:?}");
        // The first copy is free; the next ones take a mesh's points each, so fewer than three fit.
        let masked = parts[1..].iter().filter(|p| p.extras().mask.is_some()).count();
        assert!((2..=3).contains(&masked), "{masked} plain parts masked");
    }

    /// What a copy clones in full weighs in: an object with large tags, and area type in a frame of
    /// many anchors, each cost more than the same object without them.
    #[test]
    fn large_tags_and_a_text_frame_weigh_in() {
        let mut doc = Document::new(100.0, 100.0);
        let plain = Node::group(doc.alloc_id(), vec![]);
        let mut tagged = plain.clone();
        tagged.edit_attrs(|a| a.data.push(("Tag".into(), "x".repeat(64 * 1024))));
        assert!(ai::art_weight(&tagged) > ai::art_weight(&plain) + 500);
        let text = vectorcraft_doc::TextObject::point(Point::new(0.0, 50.0), "SCHOOL", Default::default());
        let mut zigzag = kurbo::BezPath::new();
        zigzag.move_to((0.0, 0.0));
        for i in 1..1000 {
            zigzag.line_to((f64::from(i) * 0.1, f64::from(i % 2)));
        }
        zigzag.close_path();
        let mut area = text.clone();
        area.kind = vectorcraft_doc::TextKind::Area { frame: PathData::from_bezpath(&zigzag) };
        let weight = |t: vectorcraft_doc::TextObject, doc: &mut Document| ai::art_weight(&Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t))));
        let (point, framed) = (weight(text, &mut doc), weight(area, &mut doc));
        assert!(framed > point + 500, "{framed} against {point}");
    }

    /// The slots in a group count toward the same budget for their masks' copies as those beside
    /// it: past it, filling them is an error.
    #[test]
    fn slots_in_a_group_share_the_budget_for_mask_copies() {
        let mut doc = Document::new(100.0, 100.0);
        let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)), Default::default());
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        let weight = ai::art_weight(&mask.art);
        // Each slot's page parts: one with a mask of its own and two plain ones, which take one copy.
        let parts = |doc: &mut Document| -> Content {
            let parts = [10.0, 40.0, 70.0].into_iter().enumerate().map(|(i, x)| {
                let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "SCHOOL", Default::default());
                let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
                if i == 0 {
                    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::group(doc.alloc_id(), vec![]), false)));
                }
                Arc::new(n)
            });
            Content::Page(parts.collect())
        };
        let slot = |doc: &mut Document| {
            let mut slot = Node::group(doc.alloc_id(), vec![]);
            slot.name = Some("\u{0}text0:0".into());
            slot.extras_mut().mask = Some(Box::new(mask.clone()));
            Arc::new(slot)
        };
        // A slot, and a group with another beside it.
        let fill = |doc: &mut Document, budget: usize| {
            let inner = slot(doc);
            let mut nodes = vec![slot(doc), Arc::new(Node::group(doc.alloc_id(), vec![inner]))];
            let mut content = vec![parts(doc), parts(doc)].into_iter();
            let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
            with_mask_copies(budget, || {
                fill_slots(doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled)
            })
        };
        assert_eq!(fill(&mut doc, 2 * weight), Ok(()));
        let past = fill(&mut doc, 2 * weight - 1);
        assert!(matches!(&past, Err(e) if e.contains("opacity masks")), "{past:?}");
    }

    /// A slot filled with the page's type in a group and a stroke beside it became both of them, and
    /// the text object in the group.
    #[test]
    fn a_slot_filled_from_the_page_records_its_objects_and_its_type() {
        let mut doc = Document::new(100.0, 100.0);
        let mut slot = Node::group(doc.alloc_id(), vec![]);
        slot.name = Some("\u{0}text0:0".into());
        let t = vectorcraft_doc::TextObject::point(Point::new(10.0, 50.0), "Part", Default::default());
        let text = Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t))));
        let group = Arc::new(Node::group(doc.alloc_id(), vec![text]));
        let stroke = Arc::new(Node::path(doc.alloc_id(), PathData::default(), Default::default()));
        let mut nodes = vec![Arc::new(slot)];
        let slot = nodes[0].id;
        let mut content = vec![Content::Page(vec![group, stroke])].into_iter();
        let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
        fill_slots(&mut doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled).unwrap();
        assert_eq!(nodes.len(), 2);
        let inner = nodes[0].children().unwrap()[0].id;
        assert_eq!(filled.get(&slot), Some(&Filled { text: vec![inner], objects: vec![nodes[0].id, nodes[1].id] }));
    }

    /// A transparent slot wrapper group inherits hidden state while its inner children retain
    /// their original visibility (both visible and intrinsically hidden), so showing the group
    /// reveals only the intrinsically visible artwork.
    #[test]
    fn transparent_slot_wrapper_group_showing_reveals_inner_art() {
        let mut doc = Document::new(100.0, 100.0);
        let mut slot = Node::group(doc.alloc_id(), vec![]);
        slot.name = Some("\u{0}text0:0".into());
        slot.visible = false;
        slot.locked = true;
        slot.opacity = 0.5; // see_through(n) == true -> transparent == true

        let part = |doc: &mut Document, x: f64, visible: bool| {
            let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "Part", Default::default());
            let mut node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            node.visible = visible;
            Arc::new(node)
        };
        // Page run contains both a visible child and an intrinsically hidden child:
        let parts = vec![part(&mut doc, 10.0, true), part(&mut doc, 60.0, false)];
        let mut nodes = vec![Arc::new(slot)];
        let mut content = vec![Content::Page(parts)].into_iter();
        let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
        fill_slots(&mut doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled).unwrap();

        assert_eq!(nodes.len(), 1);
        let group = &nodes[0];
        assert!(!group.visible, "wrapper group must inherit hidden state (visible = false)");
        assert!(group.locked, "wrapper group must inherit locked state");

        let children = group.children().expect("must be a group of parts");
        assert_eq!(children.len(), 2);
        assert!(children[0].visible, "intrinsically visible child retains visible = true");
        assert!(!children[0].locked, "inner child must not be locked");
        assert!(!children[1].visible, "intrinsically hidden child retains visible = false");
        assert!(!children[1].locked, "inner child must not be locked");

        // Showing the group updates only the group node's visible field:
        let mut shown = (**group).clone();
        shown.visible = true;
        assert!(shown.visible);
        let shown_children = shown.children().unwrap();
        assert!(shown_children[0].visible, "intrinsically visible child is visible when parent group is shown");
        assert!(!shown_children[1].visible, "intrinsically hidden child remains hidden when parent group is shown");
    }

    /// A wrap slot wrapper group inherits hidden and locked states without overwriting children's
    /// original visibility flags when a page run contains both visible and intrinsically hidden children.
    #[test]
    fn wrap_slot_wrapper_group_preserves_child_visibility_and_showing_reveals_art() {
        let mut doc = Document::new(100.0, 100.0);
        let mut slot = Node::group(doc.alloc_id(), vec![]);
        slot.name = Some("\u{0}text0:0".into());
        slot.visible = false;
        slot.locked = true;
        let wrap = vectorcraft_doc::TextWrap { offset: 3.0, invert: true };
        slot.extras_mut().wrap = Some(wrap);

        let part = |doc: &mut Document, x: f64, visible: bool| {
            let t = vectorcraft_doc::TextObject::point(Point::new(x, 50.0), "Part", Default::default());
            let mut node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            node.visible = visible;
            Arc::new(node)
        };
        let parts = vec![part(&mut doc, 10.0, true), part(&mut doc, 60.0, false)];
        let mut nodes = vec![Arc::new(slot)];
        let mut content = vec![Content::Page(parts)].into_iter();
        let (mut empty, mut made, mut filled) = (0, vec![], std::collections::HashMap::new());
        fill_slots(&mut doc, &mut nodes, &mut content, &Default::default(), &mut empty, &mut made, &mut vec![], &mut filled).unwrap();

        assert_eq!(nodes.len(), 1);
        let group = &nodes[0];
        assert!(!group.visible, "wrap wrapper group must inherit hidden state");
        assert!(group.locked, "wrap wrapper group must inherit locked state");

        let children = group.children().expect("must be a group of parts");
        assert_eq!(children.len(), 2);
        assert!(children[0].visible, "intrinsically visible child retains visible = true");
        assert!(!children[0].locked, "inner child must not be locked");
        assert!(!children[1].visible, "intrinsically hidden child retains visible = false");
        assert!(!children[1].locked, "inner child must not be locked");

        let mut shown = (**group).clone();
        shown.visible = true;
        let shown_children = shown.children().unwrap();
        assert!(shown_children[0].visible, "intrinsically visible child is visible when parent group is shown");
        assert!(!shown_children[1].visible, "intrinsically hidden child remains hidden when parent group is shown");
    }
}
