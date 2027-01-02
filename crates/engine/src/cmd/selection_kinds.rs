//! The kinds of the selected objects, and of the objects that hold them, found once for all the commands that ask whether
//! the selection has an object they work on.

use std::cell::RefCell;
use std::ops::{BitOr, ControlFlow};
use std::sync::{Arc, Weak};

use vectorcraft_doc::objects_on_path::is_objects_on_path;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, mockup, pattern};
use vectorcraft_tools::intertwine::is_intertwine;

use super::effectcmd::expandable_except;
use super::expand::is_flat_path;
use super::path::joinable_subpath;
use super::textwrap::is_wrap_object;
use crate::DocState;

/// A set of kinds of objects. An object can be of several.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObjectKinds(u32);

impl ObjectKinds {
    /// Repeats of every kind.
    pub const REPEAT: Self = Self(1);
    /// Intertwine groups.
    pub const INTERTWINE: Self = Self(1 << 1);
    /// Objects on Path groups.
    pub const OBJECTS_ON_PATH: Self = Self(1 << 2);
    /// Blends.
    pub const BLEND: Self = Self(1 << 3);
    /// Envelopes.
    pub const ENVELOPE: Self = Self(1 << 4);
    /// Gradient meshes.
    pub const MESH: Self = Self(1 << 5);
    /// Compound paths.
    pub const COMPOUND: Self = Self(1 << 6);
    /// Compound shapes.
    pub const COMPOUND_SHAPE: Self = Self(1 << 7);
    /// Mockups.
    pub const MOCKUP: Self = Self(1 << 8);
    /// Groups, clip groups included.
    pub const GROUP: Self = Self(1 << 9);
    /// Clip groups.
    pub const CLIP_GROUP: Self = Self(1 << 10);
    /// Clip groups and the layers that clip ([`Node::clips`]).
    pub const CLIPS: Self = Self(1 << 11);
    /// Objects marked as a clipping path ([`Node::is_clipping_path`]).
    pub const CLIPPING_PATH: Self = Self(1 << 12);
    /// Type objects.
    pub const TEXT: Self = Self(1 << 13);
    /// Images.
    pub const IMAGE: Self = Self(1 << 14);
    /// Placed documents.
    pub const PLACED: Self = Self(1 << 15);
    /// Objects that stand for a slice ([`Node::sliced`]).
    pub const SLICED: Self = Self(1 << 16);
    /// Objects that text wraps around.
    pub const WRAP: Self = Self(1 << 17);
    /// Paths with an open subpath that Join can take.
    pub const OPEN_PATH: Self = Self(1 << 18);
    /// Objects that hold graph data or are marked as graph series groups. The series mark is unchecked, so this kind
    /// can only rule out the presence of graph parts.
    pub const GRAPH: Self = Self(1 << 19);
    /// Objects with more than a basic appearance ([`vectorcraft_doc::Appearance::is_basic`]).
    pub const NOT_BASIC: Self = Self(1 << 20);
    /// Objects that Expand Appearance may change. Paths and compound paths count as it takes them outside a clipping
    /// path, groups, layers and type always, and other objects with a fill, a stroke or an effect of their own.
    pub const MAY_EXPAND: Self = Self(1 << 21);
    /// All objects but the layers that do not clip, are no Shaper Group, and have no fill, stroke or effect of their own.
    pub const NOT_PLAIN_LAYER: Self = Self(1 << 22);
    /// All objects but the paths with nothing to expand: no live shape, no stroke, no effect and only flat fills.
    pub const NOT_FLAT_PATH: Self = Self(1 << 23);
    /// Paths other than guides, and objects that hold one at any depth.
    pub const HOLDS_PATH: Self = Self(1 << 24);
    /// Objects with a brush on a stroke, hidden strokes included, and objects that hold one at any depth.
    pub const HOLDS_BRUSH: Self = Self(1 << 25);
    /// Type objects, and objects that hold one at any depth.
    pub const HOLDS_TEXT: Self = Self(1 << 26);

    /// The kinds that depend on all an object holds.
    const BY_CONTENTS: Self = Self(Self::HOLDS_PATH.0 | Self::HOLDS_BRUSH.0 | Self::HOLDS_TEXT.0);

    /// The kinds that `n` is of, but for those that depend on all it holds ([`Self::BY_CONTENTS`]).
    fn of(n: &Node) -> Self {
        let extras = n.extras();
        Self::REPEAT.when(pattern::is_repeat(n))
            | Self::INTERTWINE.when(is_intertwine(n))
            | Self::OBJECTS_ON_PATH.when(is_objects_on_path(n))
            | Self::BLEND.when(matches!(n.kind, NodeKind::Blend { .. }))
            | Self::ENVELOPE.when(matches!(n.kind, NodeKind::Envelope { .. }))
            | Self::MESH.when(matches!(n.kind, NodeKind::Mesh(_)))
            | Self::COMPOUND.when(matches!(n.kind, NodeKind::Compound { .. }))
            | Self::COMPOUND_SHAPE.when(n.is_compound_shape())
            | Self::MOCKUP.when(mockup::parts(n).is_some())
            | Self::GROUP.when(matches!(n.kind, NodeKind::Group { .. }))
            | Self::CLIP_GROUP.when(matches!(n.kind, NodeKind::Group { clip: true, .. }))
            | Self::CLIPS.when(n.clips())
            | Self::CLIPPING_PATH.when(n.is_clipping_path())
            | Self::TEXT.when(matches!(n.kind, NodeKind::Text(_)))
            | Self::IMAGE.when(matches!(n.kind, NodeKind::Image(_)))
            | Self::PLACED.when(matches!(n.kind, NodeKind::PlacedDocument(_)))
            | Self::SLICED.when(n.sliced().is_some())
            | Self::WRAP.when(is_wrap_object(n))
            | Self::OPEN_PATH.when(matches!(&n.kind, NodeKind::Path { path, .. } if path.subpaths.iter().any(joinable_subpath)))
            | Self::GRAPH.when(extras.graph.is_some() || extras.series_index.is_some())
            | Self::NOT_BASIC.when(!n.appearance.is_basic())
            | Self::MAY_EXPAND.when(may_expand(n))
            | Self::NOT_PLAIN_LAYER.when(!is_plain_layer(n))
            | Self::NOT_FLAT_PATH.when(!is_flat_path(n))
    }

    /// The kinds that depend on all an object holds ([`Self::BY_CONTENTS`]) that `c` makes itself and every object around
    /// it.
    fn by_content(c: &Node) -> Self {
        let text = matches!(c.kind, NodeKind::Text(_));
        Self::HOLDS_PATH.when(is_drawn_path(c)) | Self::HOLDS_BRUSH.when(has_brushed_stroke(c)) | Self::HOLDS_TEXT.when(text)
    }

    /// These kinds when `is`, else none.
    fn when(self, is: bool) -> Self {
        if is { self } else { Self::default() }
    }

    fn meets(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for ObjectKinds {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Is `n` a layer that does nothing to what it holds: it does not clip, is no Shaper Group, and has no fill, stroke or
/// effect of its own?
fn is_plain_layer(n: &Node) -> bool {
    let unpainted = n.appearance.items.is_empty() && n.appearance.effects.is_empty();
    unpainted && matches!(n.kind, NodeKind::Layer { clip: false, .. }) && n.extras().shaper.is_none()
}

/// Is `n` a path that is no guide?
fn is_drawn_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. })
}

fn has_brushed_stroke(n: &Node) -> bool {
    n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some()))
}

/// Is `n` of [`ObjectKinds::MAY_EXPAND`]?
fn may_expand(n: &Node) -> bool {
    match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => expandable_except(n, &[]),
        NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Text(_) => true,
        _ => !n.appearance.items.is_empty() || !n.appearance.effects.is_empty(),
    }
}

/// The kinds of the objects of a selection, and of those that hold them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Survey {
    /// The kinds of the selected objects, but for those that depend on all an object holds ([`Contents`]).
    own: ObjectKinds,
    /// The kinds of the objects that hold one of them, up to its layer. The kinds that depend on all an object holds
    /// are not looked up there: an object that holds another counts as one of them.
    above: ObjectKinds,
    /// Whether a selected id names no object.
    missing: bool,
}

impl Survey {
    fn of(d: &Document, objects: &[NodeId]) -> Self {
        let mut survey = Self::default();
        let mut find = d.nearest_finder();
        // The objects that hold the last one, from the innermost: `above` has their kinds, and most neighbors are in them too.
        let mut holders: Vec<NodeId> = vec![];
        for id in objects {
            let mut depth = 0;
            find.nearest(*id, |n| {
                if depth == 0 {
                    #[cfg(test)]
                    LOOKED_AT.set(LOOKED_AT.get() + 1);
                    survey.own = survey.own | ObjectKinds::of(n);
                } else if holders.get(depth - 1) != Some(&n.id) {
                    holders.truncate(depth - 1);
                    holders.push(n.id);
                    survey.above = survey.above | ObjectKinds::of(n) | ObjectKinds::BY_CONTENTS;
                }
                depth += 1;
                false
            });
            survey.missing |= depth == 0;
        }
        survey
    }
}

/// The kinds of the selected objects that depend on all an object holds ([`ObjectKinds::BY_CONTENTS`]), as far as the
/// questions so far asked for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Contents {
    /// The kinds of which it is known whether a selected object is one.
    settled: ObjectKinds,
    /// The kinds of them that a selected object is of.
    found: ObjectKinds,
}

impl Contents {
    /// Whether one of `objects` is of any of `kinds`.
    fn meet(&mut self, d: &Document, objects: &[NodeId], kinds: ObjectKinds) -> bool {
        let open = kinds.without(self.settled);
        if !open.is_empty() {
            self.look_for(d, objects, open);
        }
        self.found.meets(kinds)
    }

    /// Walks through `objects` and all they hold until it has met each of `kinds`, as a large group often has a path first.
    /// A walk that reaches the end settles the other kinds too.
    fn look_for(&mut self, d: &Document, objects: &[NodeId], kinds: ObjectKinds) {
        let mut found = self.found;
        let mut note = |c: &Node| {
            #[cfg(test)]
            LOOKED_AT.set(LOOKED_AT.get() + 1);
            found = found | ObjectKinds::by_content(c);
            if kinds.without(found).is_empty() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        };
        let mut find = d.nearest_finder();
        let met = objects.iter().any(|id| {
            let mut met = false;
            find.nearest(*id, |n| {
                met = n.try_walk(&mut note).is_break();
                true
            });
            met
        });
        self.found = found;
        self.settled = if met { self.settled | found } else { ObjectKinds::BY_CONTENTS };
    }
}

/// What the questions so far found out about a selection: the selected objects and the document version they belong to.
/// The document is held weakly, so its address is not reused while this is kept, and an edit in place moves it.
struct Known {
    doc: Weak<Document>,
    objects: Vec<NodeId>,
    survey: Option<Survey>,
    contents: Contents,
}

impl Known {
    /// Nothing but what is selected in `st`.
    fn of(st: &DocState) -> Self {
        Self { doc: Arc::downgrade(&st.doc), objects: st.selection.objects.clone(), survey: None, contents: Contents::default() }
    }

    fn survey(&mut self, d: &Document) -> Survey {
        *self.survey.get_or_insert_with(|| Survey::of(d, &self.objects))
    }

    /// Whether a selected object is of any of `kinds`.
    fn selects(&mut self, d: &Document, kinds: ObjectKinds) -> bool {
        let others = kinds.without(ObjectKinds::BY_CONTENTS);
        !others.is_empty() && self.survey(d).own.meets(others) || self.contents.meet(d, &self.objects, kinds.without(others))
    }
}

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    static KNOWN: RefCell<Option<Known>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many objects the walks over a selection looked at on this thread.
    static LOOKED_AT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Whether [`DocState::selects_none`] and the questions beside it rule nothing out on this thread ([`unsurveyed`]).
    static UNKNOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What `ask` gives when every check looks at the selected objects one by one.
#[cfg(test)]
fn unsurveyed<T>(ask: impl FnOnce() -> T) -> T {
    let before = UNKNOWN.replace(true);
    let answer = ask();
    UNKNOWN.set(before);
    answer
}

/// Whether `test` holds of what is [`Known`] about the selection of `st`. It is kept on this thread until the document or
/// the selected objects change.
fn is_known(st: &DocState, test: impl FnOnce(&mut Known) -> bool) -> bool {
    #[cfg(test)]
    if UNKNOWN.get() {
        return false;
    }
    KNOWN.with_borrow_mut(|kept| {
        let current = |known: &Known| known.doc.as_ptr() == Arc::as_ptr(&st.doc) && known.objects == st.selection.objects;
        if !kept.as_ref().is_some_and(current) {
            *kept = Some(Known::of(st));
        }
        kept.as_mut().is_some_and(test)
    })
}

/// Questions about the kinds of the selected objects. What a walk over them finds is kept for the next question. The
/// checks that tell whether a command can run ask these first, and look at the objects one by one only when one of the
/// kinds is there.
impl DocState {
    /// Whether no selected object is of any of `kinds`.
    pub fn selects_none(&self, kinds: ObjectKinds) -> bool {
        is_known(self, |known| !known.selects(&self.doc, kinds))
    }

    /// Whether no selected object is in an object of any of `kinds`, at any depth. Every object that holds a selected one
    /// counts as [`ObjectKinds::HOLDS_PATH`], [`ObjectKinds::HOLDS_BRUSH`] and [`ObjectKinds::HOLDS_TEXT`].
    pub fn within_none(&self, kinds: ObjectKinds) -> bool {
        is_known(self, |known| !known.survey(&self.doc).above.meets(kinds))
    }

    /// Whether no selected object is of any of `kinds` or in an object that is ([`Self::within_none`]).
    pub fn touches_none(&self, kinds: ObjectKinds) -> bool {
        is_known(self, |known| !known.survey(&self.doc).above.meets(kinds) && !known.selects(&self.doc, kinds))
    }

    /// Whether each selected object is drawn with its own stack: none is in a compound path or a compound shape, which
    /// draws its members with its own. False while a target circle is chosen in the Layers panel, and when a selected
    /// id names no object.
    pub fn draws_own_stacks(&self) -> bool {
        let own_stacks = |known: &mut Known| {
            let survey = known.survey(&self.doc);
            !survey.missing && !survey.above.meets(ObjectKinds::COMPOUND | ObjectKinds::COMPOUND_SHAPE)
        };
        self.selection.target.is_none() && is_known(self, own_stacks)
    }
}

#[cfg(test)]
mod tests;
