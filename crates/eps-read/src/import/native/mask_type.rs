//! Type in the art of a `.ai` file's opacity masks and patterns' tiles. The reader keeps each text
//! object of such art as an empty text slot ([`super::ai::slot_of`]), and the import fills it with the
//! type the file's text document makes of its story. A mask's art is in the same space as the layers or
//! the tile it is in; a tile's is in the pattern's space, art space with y down.

use std::collections::{BTreeSet, HashMap, HashSet};

use kurbo::BezPath;
use vectorcraft_color::Paint;
use vectorcraft_doc::swatches::{node_paints, override_paints, walk_with_masks};
use vectorcraft_doc::{PatternDef, TextObject};

use super::build::{SlotFonts, clip_by_type, frame_path, frames_join_slots, place_frame_paint};
use super::plan::{StoryReads, blank_frame, make_slots};
use super::slots::{Content, Filled, SlotInfo, collect_slots, fill_slots};
use super::symbol_type::holds_slot;
use super::symbols_left_out::self_painted_slots;
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, PathData, ai};

/// Why a file whose masks or patterns hold more type than an import makes isn't read from its layers.
const MASK_TYPE_TOO_LONG: &str = "it has too much text";

/// Where the text objects of the file's opacity masks, or of its patterns' tiles, are placed.
#[derive(Clone, Copy)]
pub(super) struct MaskPlaces<'a> {
    /// The text objects' own frames and paths, by their slot's id ([`super::Structure::slot_frames`]).
    pub(super) own: &'a HashMap<NodeId, Option<BezPath>>,
    /// The frames and paths by story and frame ([`super::ai::text_frames`]).
    pub(super) scanned: &'a HashMap<(u32, usize), BezPath>,
    /// The text document's canvas center in the units of the art, y up ([`type_center`](crate::import::ate::type_center)).
    pub(super) template: Option<(f64, f64)>,
    /// Art space → the document, or the patterns' space.
    pub(super) to_doc: Affine,
}

impl MaskPlaces<'_> {
    /// What each text slot in mask art `art` takes, leaving out the slots of the masks in it, and how
    /// many of them are left out: type of an unknown story, a frame of threaded type, type that a look
    /// draws, and type the text document doesn't make. `None` without slots. This decodes stories: the
    /// caller first checks that those of all the masks [`Self::fit`].
    fn content(&self, art: &Arc<Node>, read: &mut StoryReads<'_>, bind: &mut dyn FnMut(&mut TextObject) -> bool) -> Option<MaskContent> {
        let (mut infos, _) = self.slots(art, read);
        if infos.is_empty() {
            return None;
        }
        let stories = read.stories(&infos);
        for info in infos.iter_mut().filter(|i| i.story.is_some()) {
            info.art_path = frame_path(info, self.own, self.scanned).map(|p| PathData::from_bezpath(&(self.to_doc * p.clone())));
        }
        let made = make_slots(&infos, &stories, self.template, self.to_doc, &mut read.notes, bind);
        let mut left_out = 0;
        let mut content = Vec::with_capacity(infos.len());
        for ((info, story), made) in infos.iter().zip(&stories).zip(made) {
            let story = story.as_deref();
            let blank = || blank_frame(info, story.filter(|s| s.is_blank())?, self.template?, self.to_doc, &mut read.notes);
            content.push(match made.or_else(blank) {
                Some((node, region)) => Content::Made(node, region, true),
                None => {
                    left_out += usize::from(!story.is_some_and(|s| s.blank_point(info.frame)));
                    Content::Empty
                }
            });
        }
        Some(MaskContent { infos, content, left_out })
    }

    /// The text slots in mask art `art`, leaving out those of the masks in it, and what they count
    /// towards the text limit: each one's story size ([`StoryReads::size`]) and its frame's path
    /// elements. A slot whose type isn't made names no story and counts nothing. No story is decoded.
    fn slots(&self, art: &Arc<Node>, read: &mut StoryReads<'_>) -> (Vec<SlotInfo>, usize) {
        let mut infos: Vec<SlotInfo> = vec![];
        collect_slots(std::slice::from_ref(art), true, &mut infos);
        let mut length = 0usize;
        for info in &mut infos {
            let alone = info.look.is_none() && info.frame == 0;
            match read.size(info).filter(|(frames, _)| alone && *frames == 1) {
                Some((_, size)) => {
                    let path = frame_path(info, self.own, self.scanned).map_or(0, |p| p.elements().len());
                    length = length.saturating_add(size).saturating_add(path);
                }
                None => info.story = None,
            }
        }
        (infos, length)
    }

    /// What the text slots in all of `arts` together count towards the text limit ([`Self::slots`]);
    /// `None` when that is more than `budget`.
    fn fit(&self, arts: &[&Arc<Node>], read: &mut StoryReads<'_>, budget: usize) -> Option<usize> {
        let mut left = budget;
        for art in arts {
            left = left.checked_sub(self.slots(art, read).1)?;
        }
        Some(budget - left)
    }

    /// Whether the text document makes the type of every text slot in `arts`. This decodes stories, as
    /// [`Self::content`] does.
    fn all_made(&self, arts: &[&Arc<Node>], read: &mut StoryReads<'_>) -> bool {
        arts.iter().all(|art| !matches!(self.content(art, read, &mut |_| false), Some(MaskContent { left_out: 1.., .. })))
    }
}

/// The art of the opacity masks on `nodes` and the objects in them, the masks in that art included.
/// Art that several objects share is there once. The objects `without` and what is in them aren't
/// looked at.
fn mask_arts<'a>(nodes: impl IntoIterator<Item = &'a Node>, without: &HashSet<NodeId>) -> Vec<&'a Arc<Node>> {
    fn add<'a>(n: &'a Node, without: &HashSet<NodeId>, seen: &mut HashSet<*const Node>, arts: &mut Vec<&'a Arc<Node>>) {
        if without.contains(&n.id) {
            return;
        }
        if let Some(mask) = n.extras().mask.as_deref()
            && seen.insert(Arc::as_ptr(&mask.art))
        {
            arts.push(&mask.art);
            add(&mask.art, without, seen, arts);
        }
        n.children().into_iter().flatten().for_each(|c| add(c, without, seen, arts));
    }
    let (mut arts, mut seen) = (vec![], HashSet::new());
    nodes.into_iter().for_each(|n| add(n, without, &mut seen, &mut arts));
    arts
}

/// The story and frame of each text slot in the art of the opacity masks on `nodes` and in them.
pub(super) fn mask_frames<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Vec<(u32, usize)> {
    let mut infos = vec![];
    for art in mask_arts(nodes, &HashSet::new()) {
        collect_slots(std::slice::from_ref(art), true, &mut infos);
    }
    infos.iter().filter_map(|i| Some((i.story?, i.frame))).collect()
}

/// What the text slots of one mask's art take ([`MaskPlaces::content`]).
struct MaskContent {
    infos: Vec<SlotInfo>,
    /// For each of `infos`, in order.
    content: Vec<Content>,
    /// How many of them are left out.
    left_out: usize,
}

/// Does the art of any opacity mask in `n`, or in the art of its masks, hold a text slot?
pub(super) fn masks_hold_type(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| found = found || n.extras().mask.as_ref().is_some_and(|m| holds_slot(&m.art, 0)));
    found
}

/// Does a mask that isn't disabled, on `n` or an object in it that shows, hold a text slot in its art
/// or in the masks there?
pub(super) fn masks_show_type(n: &Node) -> bool {
    let masked = |m: &vectorcraft_doc::OpacityMask| !m.disabled && (holds_slot(&m.art, 0) || masks_hold_type(&m.art));
    n.visible && (n.extras().mask.as_deref().is_some_and(masked) || n.children().into_iter().flatten().any(|c| masks_show_type(c)))
}

/// The text slots that [`masks_show_type`] looks for in `n`.
pub(super) fn shown_mask_slots(n: &Node, out: &mut Vec<SlotInfo>) {
    if !n.visible {
        return;
    }
    if let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
        collect_slots(std::slice::from_ref(&mask.art), true, out);
        for art in mask_arts([&*mask.art], &HashSet::new()) {
            collect_slots(std::slice::from_ref(art), true, out);
        }
    }
    n.children().into_iter().flatten().for_each(|c| shown_mask_slots(c, out));
}

/// Is the type of every slot in the masks of `layers` made, with story sizes and frame path elements of
/// no more than `budget`, as [`take_mask_type`] counts them? The masks in the objects `own_art`, the own
/// art of blends that wait for their type, aren't looked at: such a blend keeps its drawn steps.
pub(super) fn mask_type_made(
    layers: &[Arc<Node>],
    own_art: &HashSet<NodeId>,
    read: &mut StoryReads<'_>,
    places: MaskPlaces<'_>,
    budget: usize,
) -> bool {
    let arts = mask_arts(layers.iter().map(|l| &**l), own_art);
    places.fit(&arts, read, budget).is_some() && places.all_made(&arts, read)
}

/// Does the art of a pattern's tile, or of a mask there, hold a text slot?
fn tile_holds_type(pattern: &PatternDef) -> bool {
    pattern.art.iter().any(|a| holds_slot(a, 0) || masks_hold_type(a))
}

/// The art that an object which shows can draw, looked through once each for paint with a pattern whose
/// tile holds type ([`tiles_show_type`]).
struct ShownArt<'a> {
    /// The patterns whose tiles hold type.
    typed: HashSet<&'a str>,
    /// The art of the symbols and brushes that nothing looked through so far draws, by name.
    symbols: HashMap<&'a str, &'a Node>,
    brushes: HashMap<&'a str, Vec<&'a Node>>,
    /// The art still to look through.
    todo: Vec<&'a Node>,
}

impl ShownArt<'_> {
    /// Is an object in `n` that shows painted with a pattern whose tile holds type? Adds the art of the
    /// symbols and brushes that those objects draw to the art to look through.
    fn typed_paint(&mut self, n: &Node) -> bool {
        n.visible && self.typed_paint_in(n)
    }

    /// [`Self::typed_paint`] of `n` as if it isn't hidden.
    fn typed_paint_in(&mut self, n: &Node) -> bool {
        let typed = |p: &Paint| matches!(p, Paint::Pattern { pattern, .. } if self.typed.contains(pattern.as_str()));
        if node_paints(n).chain(override_paints(n)).any(typed) {
            return true;
        }
        for brush in n.appearance.painted_strokes().filter_map(|s| s.brush.as_deref()) {
            self.todo.extend(self.brushes.remove(brush).into_iter().flatten());
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            self.todo.extend(self.symbols.remove(symbol.as_str()));
        }
        n.extras().mask.as_deref().is_some_and(|m| !m.disabled && self.typed_paint(&m.art))
            || n.children().into_iter().flatten().any(|c| self.typed_paint(c))
    }
}

/// Is an object that shows painted with a pattern whose tile holds type: one on `doc`'s layers, in the
/// art of a symbol or brush that such an object draws, or in a mask there that isn't disabled?
pub(super) fn tiles_show_type(doc: &Document) -> bool {
    let typed: HashSet<&str> = doc.patterns.iter().filter(|p| tile_holds_type(p)).map(|p| p.name.as_str()).collect();
    if typed.is_empty() {
        return false;
    }
    let library = vectorcraft_brush::library(doc);
    let mut art = ShownArt {
        typed,
        symbols: doc.symbols.iter().map(|s| (s.name.as_str(), &*s.art)).collect(),
        brushes: library.iter().map(|b| (b.name.as_str(), b.art())).collect(),
        todo: vec![],
    };
    if doc.layers.iter().any(|l| art.typed_paint(l)) {
        return true;
    }
    // The canvas draws a symbol's art even when its root is hidden.
    while let Some(root) = art.todo.pop() {
        if art.typed_paint_in(root) {
            return true;
        }
    }
    false
}

/// The text slots in the tiles of `doc`'s patterns and in the masks there.
pub(super) fn tile_slots(doc: &Document, out: &mut Vec<SlotInfo>) {
    for art in tile_arts(&doc.patterns) {
        collect_slots(std::slice::from_ref(art), true, out);
    }
}

/// The text slots on `doc`'s layers, in its patterns' tiles and in the opacity masks there whose type has
/// the paints of its characters and no others ([`self_painted_slots`]).
pub(super) fn self_painted_type(doc: &Document) -> HashSet<NodeId> {
    let masks = mask_arts(doc.layers.iter().map(|l| &**l), &HashSet::new());
    let mut ids = HashSet::new();
    for art in doc.layers.iter().chain(masks).chain(tile_arts(&doc.patterns)) {
        self_painted_slots(art, &mut ids);
    }
    ids
}

/// The art of `patterns`' tiles, and of the opacity masks there.
fn tile_arts<'a>(patterns: impl IntoIterator<Item = &'a PatternDef>) -> Vec<&'a Arc<Node>> {
    let mut arts: Vec<&Arc<Node>> = patterns.into_iter().flat_map(|p| &p.art).collect();
    let masks = mask_arts(arts.iter().map(|a| &***a), &HashSet::new());
    arts.extend(masks);
    arts
}

/// What the slots in the tiles of `patterns` and in the masks there count towards the text limit
/// ([`MaskPlaces::slots`]). No story is decoded.
pub(super) fn tile_type_size(patterns: &[PatternDef], read: &mut StoryReads<'_>, places: MaskPlaces<'_>) -> usize {
    tile_arts(patterns).into_iter().fold(0, |sum, art| sum.saturating_add(places.slots(art, read).1))
}

/// Is the type of every slot made in the tiles, and in the masks there, of the patterns that can paint
/// `doc`'s art: those that an object of the layers or symbols or the art of a brush is painted with, and
/// those in `text_patterns`, the patterns the file's characters name? This decodes stories: the caller
/// first checks [`tile_type_size`].
pub(super) fn tile_type_made<'a>(
    doc: &Document,
    text_patterns: impl Iterator<Item = &'a str>,
    read: &mut StoryReads<'_>,
    places: MaskPlaces<'_>,
) -> bool {
    if !doc.patterns.iter().any(tile_holds_type) {
        return true;
    }
    let mut painted: HashSet<String> = text_patterns.map(str::to_string).collect();
    for art in doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)) {
        painted.extend(patterns_painting(art));
    }
    painted.extend(vectorcraft_brush::library(doc).iter().flat_map(|b| b.art()).flat_map(patterns_painting));
    places.all_made(&tile_arts(doc.patterns.iter().filter(|p| painted.contains(&p.name))), read)
}

/// The patterns that the objects of `art`, those in opacity masks included, are painted with.
fn patterns_painting(art: &Node) -> HashSet<String> {
    let mut painted = HashSet::new();
    walk_with_masks(art, &mut |n| {
        painted.extend(node_paints(n).chain(override_paints(n)).filter_map(|p| match p {
            Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    painted
}

/// What [`take_mask_type`] or [`take_tile_type`] filled.
#[derive(Default)]
pub(super) struct MaskType {
    /// The text objects made: the story, the frame's place in it, and the object's id.
    pub(super) made: Vec<(u32, usize, NodeId)>,
    /// How many text objects are left out.
    pub(super) left_out: usize,
    /// What each slot became.
    pub(super) filled: HashMap<NodeId, Filled>,
    /// What the slots count towards the text limit ([`MaskPlaces::slots`]).
    pub(super) size: usize,
}

impl MaskType {
    /// The objects of `doc`'s layers and of their opacity masks, by id, when one of `slots` is in a mask.
    pub(super) fn objects_with<'a>(&self, slots: impl IntoIterator<Item = NodeId>, doc: &'a Document) -> HashMap<NodeId, &'a Node> {
        let mut objects = HashMap::new();
        if slots.into_iter().any(|s| self.filled.contains_key(&s)) {
            for layer in &doc.layers {
                walk_with_masks(layer, &mut |n| {
                    objects.insert(n.id, n);
                });
            }
        }
        objects
    }

    /// The text objects made that `doc`'s layers still have in their opacity masks, each with its id and
    /// its own scale ([`StoryReads::own_scale`]).
    pub(super) fn in_masks<'a>(&self, doc: &'a Document, read: &StoryReads<'_>) -> Vec<(NodeId, f64, &'a TextObject)> {
        self.in_art(doc.layers.iter(), read)
    }

    /// [`Self::in_masks`] for the text objects made in patterns' tiles and in the masks there.
    pub(super) fn in_tiles<'a>(&self, doc: &'a Document, read: &StoryReads<'_>) -> Vec<(NodeId, f64, &'a TextObject)> {
        self.in_art(doc.patterns.iter().flat_map(|p| p.art.iter()), read)
    }

    fn in_art<'a>(&self, art: impl Iterator<Item = &'a Arc<Node>>, read: &StoryReads<'_>) -> Vec<(NodeId, f64, &'a TextObject)> {
        if self.made.is_empty() {
            return vec![];
        }
        let mut texts = HashMap::new();
        for root in art {
            walk_with_masks(root, &mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    texts.insert(n.id, &**t);
                }
            });
        }
        self.made.iter().filter_map(|(story, frame, id)| Some((*id, read.own_scale(*story, *frame)?, *texts.get(id)?))).collect()
    }
}

/// Fills the text slots in the art of the opacity masks on `doc`'s layers, and in `drawn` (the drawn
/// art kept aside for live envelopes), with the type that the text document makes of their stories
/// ([`MaskPlaces::content`]), named by `names` and set in the fonts `fonts` has for it. A clipping
/// group that its type clips (`type_clips`) clips by it. Mask art that several objects share stays
/// shared, and counts once. An error, before any story is decoded, when the slots of all the masks take
/// more than `budget`.
#[allow(clippy::too_many_arguments)]
pub(super) fn take_mask_type(
    doc: &mut Document,
    drawn: &mut [(NodeId, Node)],
    read: &mut StoryReads<'_>,
    places: MaskPlaces<'_>,
    names: &HashMap<NodeId, String>,
    type_clips: &HashMap<NodeId, NodeId>,
    budget: usize,
    fonts: &mut SlotFonts<'_>,
    notes: &mut Vec<String>,
) -> Result<MaskType, String> {
    if !doc.layers.iter().any(|l| masks_hold_type(l)) && !drawn.iter().any(|(_, n)| masks_hold_type(n)) {
        return Ok(MaskType::default());
    }
    let arts = mask_arts(doc.layers.iter().map(|l| &**l).chain(drawn.iter().map(|(_, n)| n)), &HashSet::new());
    let Some(size) = places.fit(&arts, read, budget) else { return Err(MASK_TYPE_TOO_LONG.into()) };
    // How deep each envelope is, which the drawn art can take the place of.
    let depths: HashMap<NodeId, usize> = doc.index_paths(drawn.iter().map(|(id, _)| *id)).into_iter().map(|(id, at)| (id, at.len())).collect();
    let mut layers = std::mem::take(&mut doc.layers);
    let clipping = type_clips.values().copied().collect();
    let taken = MaskType { size, ..MaskType::default() };
    let mut fill = Fill { doc, read, places, names, type_clips, clipping, fonts, notes, done: HashMap::new(), taken };
    for l in &mut layers {
        if let Some(filled) = fill.node(l, 1)? {
            *l = filled;
        }
    }
    for (id, n) in drawn {
        // One that isn't in the layers itself (in a mask's art, say) counts as an object of a layer.
        if let Some(filled) = fill.node(n, depths.get(id).copied().unwrap_or(2))? {
            *n = Arc::unwrap_or_clone(filled);
        }
    }
    let taken = fill.taken;
    doc.layers = layers;
    Ok(taken)
}

/// Fills the text slots in the art of `doc`'s patterns and in the opacity masks there as
/// [`take_mask_type`] fills those of the layers' masks, `places` taking art space to the patterns'
/// space (y down). Art that the type then makes reach past its tile is clipped to it
/// ([`ai::cut_to_tile`]). The caller first holds the slots' size ([`tile_type_size`]) to the text limit.
pub(super) fn take_tile_type(
    doc: &mut Document,
    read: &mut StoryReads<'_>,
    places: MaskPlaces<'_>,
    names: &HashMap<NodeId, String>,
    type_clips: &HashMap<NodeId, NodeId>,
    fonts: &mut SlotFonts<'_>,
    notes: &mut Vec<String>,
) -> Result<MaskType, String> {
    if !doc.patterns.iter().any(tile_holds_type) {
        return Ok(MaskType::default());
    }
    let layers = std::mem::take(&mut doc.layers);
    let mut patterns = std::mem::take(&mut doc.patterns);
    let clipping = type_clips.values().copied().collect();
    let mut fill = Fill {
        doc: &mut *doc,
        read,
        places,
        names,
        type_clips,
        clipping,
        fonts,
        notes: &mut *notes,
        done: HashMap::new(),
        taken: MaskType::default(),
    };
    let mut typed = vec![];
    for pattern in &mut patterns {
        let mut changed = false;
        for art in &mut pattern.art {
            if let Some(filled) = fill.art(art, 1)? {
                (*art, changed) = (filled, true);
            }
        }
        typed.push(changed);
    }
    let taken = fill.taken;
    doc.layers = layers;
    for (pattern, _) in patterns.iter_mut().zip(typed).filter(|(_, typed)| *typed) {
        let (art, cut) = ai::cut_to_tile(doc, std::mem::take(&mut pattern.art), pattern.tile);
        pattern.art = art;
        if let Err(note) = cut
            && !notes.iter().any(|n| n == note)
        {
            notes.push(note.into());
        }
    }
    doc.patterns = patterns;
    Ok(taken)
}

/// The filling of the text slots of masks ([`take_mask_type`]) and of patterns' tiles
/// ([`take_tile_type`]).
struct Fill<'a, 'r, 'f> {
    doc: &'a mut Document,
    read: &'a mut StoryReads<'r>,
    places: MaskPlaces<'a>,
    names: &'a HashMap<NodeId, String>,
    type_clips: &'a HashMap<NodeId, NodeId>,
    /// The slots of `type_clips`.
    clipping: BTreeSet<NodeId>,
    fonts: &'a mut SlotFonts<'f>,
    notes: &'a mut Vec<String>,
    /// The mask art passed so far by its address, held so that no other takes it, and what it became
    /// when that is other art.
    done: HashMap<*const Node, (Arc<Node>, Option<Arc<Node>>)>,
    taken: MaskType,
}

impl Fill<'_, '_, '_> {
    /// `n`, `depth` deep in the document, with the slots in its masks and in those of the objects in it
    /// filled; `None` when there are none.
    fn node(&mut self, n: &Node, depth: usize) -> Result<Option<Arc<Node>>, String> {
        let mask = match n.extras().mask.as_deref() {
            Some(m) => self.art(&m.art, depth)?,
            None => None,
        };
        let mut changed = vec![];
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            changed.extend(self.node(c, depth + 1)?.map(|c| (i, c)));
        }
        if mask.is_none() && changed.is_empty() {
            return Ok(None);
        }
        Ok(Some(Arc::new(ai::with_parts(n, mask, changed))))
    }

    /// Mask art `art` on an object `depth` deep, or a tile's art, with its slots filled, those in the
    /// masks of its objects first, and with the paint of their frames ([`place_frame_paint`]); `None`
    /// when it has none.
    fn art(&mut self, art: &Arc<Node>, depth: usize) -> Result<Option<Arc<Node>>, String> {
        if let Some((_, done)) = self.done.get(&Arc::as_ptr(art)) {
            return Ok(done.clone());
        }
        let inner = self.node(art, depth + 1)?;
        let from = inner.clone().unwrap_or_else(|| art.clone());
        let Self { doc, read, places, names, type_clips, clipping, fonts, notes, taken, .. } = self;
        let content = places.content(&from, read, &mut |t| fonts.bind(t, &mut doc.images));
        let filled = match content {
            None => inner,
            Some(MaskContent { infos, mut content, left_out }) => {
                taken.left_out += left_out;
                let compact = from.extras().compact_unlinked_mask;
                // The document's layers are out of it here ([`take_mask_type`]).
                doc.layers = vec![from];
                let framed = place_frame_paint(doc, depth, &infos, &mut content, clipping, notes);
                let mut nodes = std::mem::take(&mut doc.layers);
                let mut filled = HashMap::new();
                fill_slots(doc, &mut nodes, &mut content.into_iter(), names, &mut 0, &mut taken.made, &mut vec![], &mut filled)?;
                frames_join_slots(framed, &mut filled);
                clip_by_type(&mut nodes, type_clips, &filled);
                taken.filled.extend(filled);
                let mut art = match nodes.pop() {
                    Some(one) if nodes.is_empty() => one,
                    last => Arc::new(Node::group(doc.alloc_id(), nodes.into_iter().chain(last).collect())),
                };
                // The mark is the mask's: type that takes the place of the art's root takes it too.
                if compact && !art.extras().compact_unlinked_mask {
                    Arc::make_mut(&mut art).extras_mut().compact_unlinked_mask = true;
                }
                Some(art)
            }
        };
        self.done.insert(Arc::as_ptr(art), (art.clone(), filled.clone()));
        Ok(filled)
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, OpacityMask};

    use super::*;

    /// A text slot on a layer, in an opacity mask and in a pattern's tile has type with the paints of its
    /// characters alone, unless the group it is in has a fill.
    #[test]
    fn a_group_with_a_fill_paints_its_type_on_layers_in_masks_and_in_tiles() {
        for filled in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let [on_layer, in_mask, in_tile] = [0; 3].map(|_| {
                let mut slot = Node::group(doc.alloc_id(), vec![]);
                slot.name = Some("\u{0}text0:0".into());
                let id = slot.id;
                let mut holder = Node::group(doc.alloc_id(), vec![Arc::new(slot)]);
                if filled {
                    holder.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
                }
                (id, holder)
            });
            let slots = HashSet::from([on_layer.0, in_mask.0, in_tile.0]);
            let mut masked = Node::group(doc.alloc_id(), vec![]);
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(in_mask.1, true)));
            let layer = Arc::make_mut(&mut doc.layers[0]);
            layer.children_mut().unwrap().extend([on_layer.1, masked].map(Arc::new));
            doc.patterns.push(PatternDef::new("Words", vec![Arc::new(in_tile.1)]));
            assert_eq!(self_painted_type(&doc), if filled { HashSet::new() } else { slots }, "a fill on the groups: {filled}");
        }
    }
}
