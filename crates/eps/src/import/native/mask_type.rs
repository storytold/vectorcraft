//! Type in the art of a `.ai` file's opacity masks. The reader keeps each text object of a mask's art
//! as an empty text slot ([`super::ai::slot_of`]), and the import fills it with the type the file's text
//! document makes of its story. A mask's art is in the same space as the layers.

use std::collections::{HashMap, HashSet};

use kurbo::BezPath;
use vectorcraft_doc::TextObject;
use vectorcraft_doc::swatches::walk_with_masks;

use super::build::{SlotFonts, clip_by_type, frame_path};
use super::plan::{StoryReads, blank_frame, make_slots};
use super::slots::{Content, SlotInfo, collect_slots, fill_slots};
use super::symbol_type::holds_slot;
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, PathData};

/// Why a file whose masks hold more type than an import makes isn't read from its layers.
const MASK_TYPE_TOO_LONG: &str = "it has too much text";

/// Where the text objects of the file's opacity masks are placed.
#[derive(Clone, Copy)]
pub(super) struct MaskPlaces<'a> {
    /// The text objects' own frames and paths, by their slot's id ([`super::Structure::slot_frames`]).
    pub(super) own: &'a HashMap<NodeId, Option<BezPath>>,
    /// The frames and paths by story and frame ([`super::ai::text_frames`]).
    pub(super) scanned: &'a HashMap<(u32, usize), BezPath>,
    /// The center of the file's template box.
    pub(super) template: Option<(f64, f64)>,
    /// Art space → the document.
    pub(super) to_doc: Affine,
}

impl MaskPlaces<'_> {
    /// What each text slot in mask art `art` takes, leaving out the slots of the masks in it, and how
    /// many of them are left out: type of an unknown story, a frame of threaded type, type that a look
    /// draws, and type the text document doesn't make. `None` without slots. Each slot's story size
    /// ([`StoryReads::size`]) and its frame's path elements count against `budget` before any story is
    /// decoded or any path copied: an error past it.
    fn content(
        &self,
        art: &Arc<Node>,
        read: &mut StoryReads<'_>,
        budget: &mut usize,
        bind: &mut dyn FnMut(&mut TextObject) -> bool,
        notes: &mut Vec<String>,
    ) -> Result<Option<(Vec<Content>, usize)>, &'static str> {
        let mut infos: Vec<SlotInfo> = vec![];
        collect_slots(std::slice::from_ref(art), true, &mut infos);
        if infos.is_empty() {
            return Ok(None);
        }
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
        *budget = budget.checked_sub(length).ok_or(MASK_TYPE_TOO_LONG)?;
        let stories = read.stories(&infos);
        for info in infos.iter_mut().filter(|i| i.story.is_some()) {
            info.art_path = frame_path(info, self.own, self.scanned).map(|p| PathData::from_bezpath(&(self.to_doc * p.clone())));
        }
        let made = make_slots(&infos, &stories, self.template, self.to_doc, notes, bind);
        let mut left_out = 0;
        let mut content = Vec::with_capacity(infos.len());
        for ((info, story), made) in infos.iter().zip(&stories).zip(made) {
            let story = story.as_deref();
            let blank = || blank_frame(info, story.filter(|s| s.is_blank())?, self.template?, self.to_doc);
            content.push(match made.or_else(blank) {
                Some((node, region)) => Content::Made(node, region, true),
                None => {
                    left_out += usize::from(!story.is_some_and(|s| s.blank_point(info.frame)));
                    Content::Empty
                }
            });
        }
        Ok(Some((content, left_out)))
    }
}

/// Does the art of any opacity mask in `n`, or in the art of its masks, hold a text slot?
fn masks_hold_type(n: &Node) -> bool {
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

/// The story sizes and frame path elements that the slots in the masks of `layers` take, as
/// [`take_mask_type`] counts them. `None` when any slot's type isn't made or they are more than `budget`.
pub(super) fn mask_type_made(layers: &[Arc<Node>], read: &mut StoryReads<'_>, places: MaskPlaces<'_>, budget: usize) -> Option<usize> {
    let mut arts = vec![];
    for layer in layers {
        walk_with_masks(layer, &mut |n| arts.extend(n.extras().mask.as_deref().map(|m| &m.art)));
    }
    let (mut seen, mut left) = (HashSet::new(), budget);
    for art in arts.into_iter().filter(|a| seen.insert(Arc::as_ptr(a))) {
        if let Some((_, 1..)) = places.content(art, read, &mut left, &mut |_| false, &mut vec![]).ok()? {
            return None;
        }
    }
    Some(budget - left)
}

/// What [`take_mask_type`] filled.
#[derive(Default)]
pub(super) struct MaskType {
    /// The story sizes and frame path elements that the slots take.
    pub(super) size: usize,
    /// The text objects made: the story, the frame's place in it, and the object's id.
    pub(super) made: Vec<(u32, usize, NodeId)>,
    /// How many text objects are left out.
    pub(super) left_out: usize,
}

impl MaskType {
    /// The text objects made that `doc`'s layers still have in their opacity masks, each with its own
    /// scale ([`StoryReads::own_scale`]).
    pub(super) fn in_masks<'a>(&self, doc: &'a Document, read: &StoryReads<'_>) -> Vec<(f64, &'a TextObject)> {
        if self.made.is_empty() {
            return vec![];
        }
        let mut texts = HashMap::new();
        for layer in &doc.layers {
            walk_with_masks(layer, &mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    texts.insert(n.id, &**t);
                }
            });
        }
        self.made.iter().filter_map(|(story, frame, id)| Some((read.own_scale(*story, *frame)?, *texts.get(id)?))).collect()
    }
}

/// Fills the text slots in the art of the opacity masks on `doc`'s layers, and in `drawn` (the drawn
/// art kept aside for live envelopes), with the type that the text document makes of their stories
/// ([`MaskPlaces::content`]), named by `names` and set in the fonts `fonts` has for it. A clipping
/// group that its type clips (`type_clips`) clips by it. Mask art that several objects share stays
/// shared, and counts once. An error when the slots take more than `budget`.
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
    let mut layers = std::mem::take(&mut doc.layers);
    let mut fill = Fill { doc, read, places, names, type_clips, left: budget, fonts, notes, done: HashMap::new(), taken: MaskType::default() };
    for l in &mut layers {
        if let Some(filled) = fill.node(l)? {
            *l = filled;
        }
    }
    for (_, n) in drawn {
        if let Some(filled) = fill.node(n)? {
            *n = Arc::unwrap_or_clone(filled);
        }
    }
    let taken = MaskType { size: budget - fill.left, ..fill.taken };
    doc.layers = layers;
    Ok(taken)
}

/// The filling of masks' text slots ([`take_mask_type`]).
struct Fill<'a, 'r, 'f> {
    doc: &'a mut Document,
    read: &'a mut StoryReads<'r>,
    places: MaskPlaces<'a>,
    names: &'a HashMap<NodeId, String>,
    type_clips: &'a HashMap<NodeId, NodeId>,
    left: usize,
    fonts: &'a mut SlotFonts<'f>,
    notes: &'a mut Vec<String>,
    /// The mask art passed so far by its address, held so that no other takes it, and what it became
    /// when that is other art.
    done: HashMap<*const Node, (Arc<Node>, Option<Arc<Node>>)>,
    taken: MaskType,
}

impl Fill<'_, '_, '_> {
    /// `n` with the slots in its masks and in those of the objects in it filled; `None` when there are
    /// none.
    fn node(&mut self, n: &Node) -> Result<Option<Arc<Node>>, String> {
        let mask = match n.extras().mask.as_deref() {
            Some(m) => self.art(&m.art)?,
            None => None,
        };
        let mut changed = vec![];
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            changed.extend(self.node(c)?.map(|c| (i, c)));
        }
        if mask.is_none() && changed.is_empty() {
            return Ok(None);
        }
        let mut n = n.clone();
        if let Some(art) = mask
            && let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        {
            m.art = art;
        }
        if let Some(children) = n.children_mut() {
            for (i, c) in changed {
                if let Some(slot) = children.get_mut(i) {
                    *slot = c;
                }
            }
        }
        Ok(Some(Arc::new(n)))
    }

    /// Mask art `art` with its slots filled, those in the masks of its objects first; `None` when it
    /// has none.
    fn art(&mut self, art: &Arc<Node>) -> Result<Option<Arc<Node>>, String> {
        if let Some((_, done)) = self.done.get(&Arc::as_ptr(art)) {
            return Ok(done.clone());
        }
        let inner = self.node(art)?;
        let from = inner.clone().unwrap_or_else(|| art.clone());
        let Self { doc, read, places, names, type_clips, left, fonts, notes, taken, .. } = self;
        let content = places.content(&from, read, left, &mut |t| fonts.bind(t, &mut doc.images), notes)?;
        let filled = match content {
            None => inner,
            Some((content, left_out)) => {
                taken.left_out += left_out;
                let compact = from.extras().compact_unlinked_mask;
                let mut nodes = vec![from];
                let mut filled = HashMap::new();
                fill_slots(doc, &mut nodes, &mut content.into_iter(), names, &mut 0, &mut taken.made, &mut vec![], &mut filled)?;
                clip_by_type(&mut nodes, type_clips, &filled);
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
