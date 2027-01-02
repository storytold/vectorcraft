use std::collections::HashMap;

use super::extras::{Extras, ImageMarks};
use super::ids::{LayerColor, NodeId};
use super::kind::NodeKind;
use super::live_shape::{LiveShape, Scaling, moves_only};
use super::opacity::Knockout;
use super::{Affine, Appearance, Arc, BlendMode, EnvelopeKind, FillRule, Node, PathData, Point, Rect, RepeatSpec, SYMBOL_SQUARE, Shape, SymbolBoxes};
use crate::brush_room::Reshaping;
use crate::pattern::MaskScope;
use craft_geom::Vec2;

/// Do `effects` hold a visible 3D effect?
pub(crate) fn three_d(effects: &[crate::Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id.starts_with("threeD."))
}

/// The shared art that the transforms of one edit have transformed: the art of the opacity masks that
/// objects share, and blend keys. Each is transformed once for each transform and stays shared. On a
/// separation plate, the source keys of a blend ([`crate::BlendSpec::plate_source_keys`]) hold the
/// keys of the blends inside them, and those blends' own source keys are the same shared nodes.
/// One value serves every object of the edit, whatever the transform of each is
/// ([`Node::transform_with`]).
#[derive(Debug, Default)]
pub struct TransformedMasks {
    /// What the transforms scale, each once ([`Scaling::same_choices`]).
    scalings: Vec<Scaling>,
    /// Whether the transform is inside a blend's source keys.
    in_sources: bool,
    /// Whether [`crate::pattern::place_unlinked_masks`] stops when the work on this thread is canceled.
    stops: bool,
    /// Each shared art with its changed copy. The art is held so that its address stays its own.
    made: HashMap<ArtChange, (Arc<Node>, Arc<Node>)>,
    /// Whether shared mask art in a scope has masks that placement moves. Holding the art keeps its address stable.
    unlinked: HashMap<(*const Node, MaskScope), (Arc<Node>, bool)>,
    /// Each art that [`Self::snap`] was given, with its snapped copy.
    snapped: HashMap<ArtChange, (Arc<Node>, Option<SnappedArt>)>,
}

/// The snapped copy of an opacity mask's art ([`TransformedMasks::snap`]).
#[derive(Clone, Debug)]
pub struct SnappedArt {
    pub art: Arc<Node>,
    /// Whether the snap moved geometry or rounded a painted stroke.
    pub moved: bool,
}

/// A change of the art at an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ArtChange {
    art: *const Node,
    change: MaskChange,
    /// The coefficients of the transform.
    by: [u64; 6],
    /// What the transform scales: its place in [`TransformedMasks::scalings`], and the pattern
    /// frame and stroke scale, which can be other ones for each object.
    scaling: usize,
    pattern_frame: Option<[u64; 6]>,
    stroke_scale: Option<u64>,
}

fn bits(a: Affine) -> [u64; 6] {
    a.as_coeffs().map(f64::to_bits)
}

/// What a transform does to shared art.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MaskChange {
    /// [`Node::transform`].
    Transform,
    /// Transforms the art of the unlinked masks in it, which is in the scope given.
    Unlinked(MaskScope),
    /// Moves the pattern tiles in it, which is in the scope given.
    Tiles(MaskScope),
    /// Moves the pattern tiles on the characters in it, which is in the scope given.
    CharacterTiles(MaskScope),
    /// Snaps the objects in it ([`TransformedMasks::snap`]).
    Snap,
    /// Follows the snap of the object it masks, drawn through the frame with these coefficients.
    Follow([u64; 6]),
}

impl TransformedMasks {
    /// A record with which [`crate::pattern::place_unlinked_masks`] stops when the work on this
    /// thread is canceled ([`crate::cancel::check`]), which leaves the art partly placed.
    pub fn stopping_when_canceled() -> Self {
        Self { stops: true, ..Self::default() }
    }

    /// Whether the walk that has this record is to stop.
    pub(crate) fn is_stopped(&self) -> bool {
        self.stops && crate::cancel::check().is_err()
    }

    /// Whether placement moves an opacity mask inside this mask's art.
    pub(crate) fn has_unlinked_masks(&mut self, art: &Arc<Node>, outer: MaskScope) -> bool {
        if Arc::strong_count(art) == 1 {
            return self.holds_unlinked_masks(art, outer);
        }
        let key = (Arc::as_ptr(art), outer);
        if let Some((_, has_masks)) = self.unlinked.get(&key) {
            return *has_masks;
        }
        let has_masks = self.holds_unlinked_masks(art, outer);
        if !self.is_stopped() {
            self.unlinked.insert(key, (art.clone(), has_masks));
        }
        has_masks
    }

    fn holds_unlinked_masks(&mut self, n: &Node, outer: MaskScope) -> bool {
        if self.is_stopped() {
            return false;
        }
        let scope = outer.at(n);
        n.extras().mask.as_ref().is_some_and(|mask| !scope.moves(mask) || self.has_unlinked_masks(&mask.art, scope.mask_art()))
            || n.children().into_iter().flatten().any(|child| self.holds_unlinked_masks(child, scope))
    }

    /// The key of `change` to `art` by `a` with `sc`.
    fn key(&mut self, art: &Arc<Node>, change: MaskChange, a: Affine, sc: &Scaling) -> ArtChange {
        let scaling = self.scalings.iter().position(|s| s.same_choices(sc)).unwrap_or_else(|| {
            self.scalings.push(*sc);
            self.scalings.len() - 1
        });
        let (pattern_frame, stroke_scale) = (sc.pattern_frame.map(bits), sc.stroke_scale.map(f64::to_bits));
        ArtChange { art: Arc::as_ptr(art), change, by: bits(a), scaling, pattern_frame, stroke_scale }
    }

    /// Transform `art`, or take its transformed copy when this edit has made one.
    pub(crate) fn transform(&mut self, art: &mut Arc<Node>, a: Affine, sc: &Scaling) {
        self.change(art, MaskChange::Transform, a, sc, |n, made| n.transform_scaled(a, sc, made));
    }

    /// Change `art` by `make`, which does what `change` says for the transform `a`, or take the copy
    /// that this edit has changed so.
    pub(crate) fn change(&mut self, art: &mut Arc<Node>, change: MaskChange, a: Affine, sc: &Scaling, make: impl FnOnce(&mut Node, &mut Self)) {
        let key = self.key(art, change, a, sc);
        if let Some((_, copy)) = self.made.get(&key) {
            *art = copy.clone();
            return;
        }
        // Nothing else can hold art that is not shared.
        let shared = (Arc::strong_count(art) > 1).then(|| art.clone());
        make(Arc::make_mut(art), self);
        if let Some(original) = shared {
            self.made.insert(key, (original, art.clone()));
        }
    }

    /// Move the pattern tiles on the characters in `art`, the art of an opacity mask in the scope
    /// `scope`, by `make`, which moves them by `m`, or take the copy that this edit has changed so.
    pub fn move_character_tiles(&mut self, art: &mut Arc<Node>, scope: MaskScope, m: Affine, make: impl FnOnce(&mut Node, &mut Self)) {
        self.change(art, MaskChange::CharacterTiles(scope), m, &Scaling::default(), make);
    }

    /// The copy of `art`, the art of an opacity mask drawn through `frame`, that `make` snaps with
    /// `sc`, or the one that this edit has made: `None` when the snap leaves the art as it is.
    pub fn snap(
        &mut self,
        art: &Arc<Node>,
        frame: Affine,
        sc: &Scaling,
        make: impl FnOnce(&Arc<Node>, &mut Self) -> Option<SnappedArt>,
    ) -> Option<SnappedArt> {
        let key = self.key(art, MaskChange::Snap, frame, sc);
        if let Some((_, made)) = self.snapped.get(&key) {
            return made.clone();
        }
        let made = make(art, self);
        self.snapped.insert(key, (art.clone(), made.clone()));
        made
    }

    /// Change `art`, the art of a linked opacity mask, by `make` as its object, drawn through
    /// `frame`, snaps by `m`, or take the copy that this edit has changed so.
    pub fn follow_snap(&mut self, art: &mut Arc<Node>, m: Affine, frame: Affine, sc: &Scaling, make: impl FnOnce(&mut Node, &mut Self)) {
        self.change(art, MaskChange::Follow(bits(frame)), m, sc, make);
    }
}

impl Node {
    pub fn new(id: NodeId, kind: NodeKind) -> Self {
        Self {
            id,
            name: None,
            visible: true,
            locked: false,
            opacity: 1.0,
            blend: BlendMode::Normal,
            isolate: false,
            knockout: Knockout::Neutral,
            knockout_shape: false,
            appearance: Appearance::default().into(),
            kind,
            bbox_angle: 0.0,
            extras: Extras::default(),
        }
    }

    pub fn path(id: NodeId, path: PathData, appearance: Appearance) -> Self {
        let mut n = Self::new(id, NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false });
        n.appearance = appearance.into();
        n
    }

    /// The type path of type `self` as the path object it draws as, behind the characters: its
    /// frame or path in document space, with the type path's own fills and strokes
    /// ([`crate::TextObject::type_path_appearance`]) and this node's id. In the art of a symbol
    /// instance that images are placed of, it counts them as the type does ([`ImageMarks`]). None for
    /// anything else, for type in perspective, and for a type path without stored paint, visible Crop
    /// Marks or another effect that draws without paint.
    pub fn type_path_shape(&self) -> Option<Node> {
        let NodeKind::Text(t) = &self.kind else { return None };
        if self.extras().perspective.is_some() {
            return None;
        }
        let ap = t.type_path_appearance()?;
        let mut frame = Node::path(self.id, t.type_path_outline()?, ap.clone());
        if let Some(paths) = &self.extras().mounted_stroke_path {
            frame.extras_mut().mounted_stroke_path = Some(paths.clone());
        }
        // The other marks are of the type's own effects, which the frame does not have.
        if let Some(marks) = self.extras().image_marks.as_deref().filter(|marks| marks.symbol_images > 0) {
            let around = ImageMarks { draws: marks.draws, images: marks.images, symbol_images: marks.symbol_images, ..Default::default() };
            frame.extras_mut().image_marks = Some(Box::new(around));
        }
        Some(frame)
    }

    /// Separate drawable type-path artwork from the characters for export preparation.
    /// The enclosing group owns the source identity, transparency and effects, but for a visible
    /// Pathfinder effect with no 3D faces to combine ([`Self::take_effects_on_pieces`]). The
    /// characters keep that one, which combines them and not the frame
    /// ([`Self::combines_letters`]). Frame effects enclose only the path.
    pub fn separate_type_path(&self) -> Option<Node> {
        let frame = self.type_path_shape()?;
        let mut text = self.type_piece();
        let NodeKind::Text(t) = &mut text.kind else { return None };
        t.type_path_paint = None;
        Some(self.group_of_type_pieces(vec![Arc::new(frame), Arc::new(text)]))
    }

    /// Type `self` as a member of the group that takes its place ([`Self::group_of_type_pieces`]):
    /// without the name, transparency, attributes and object effects that the group carries.
    pub fn type_piece(&self) -> Node {
        let mut text = self.clone();
        text.name = None;
        text.opacity = 1.0;
        text.blend = BlendMode::Normal;
        text.isolate = false;
        let combines = self.combines_letters();
        text.appearance.effects.retain(|e| combines && !e.goes_on_art());
        text.extras_mut().mask = None;
        text.extras_mut().attrs = None;
        text
    }

    /// The group of `pieces` of type `self` that takes its place, with its identity, transparency
    /// and effects ([`Self::take_effects_on_pieces`]).
    pub fn group_of_type_pieces(&self, pieces: Vec<Arc<Node>>) -> Node {
        let mut group = self.clone();
        group.kind = NodeKind::Group { children: pieces, clip: false };
        // The pieces still composite as one element inside a knockout group.
        group.knockout = Knockout::Off;
        group.appearance = Appearance::default().into();
        group.take_effects_on_pieces(self);
        group
    }

    /// The effects that a plain group carries when it takes the place of this object, which is no
    /// group or layer: the ones that go on its art ([`Appearance::effects_on_art`]), or all of them
    /// when it has 3D faces ([`Node::has_faces`]) for a Pathfinder effect to combine.
    pub fn effects_as_group(&self) -> Vec<crate::Effect> {
        if self.has_faces() { self.appearance.effects.clone() } else { self.appearance.effects_on_art() }
    }

    /// Give this group, which takes the place of `from`, the effects of `from` in place of its own
    /// ([`Self::effects_as_group`]). With a 3D effect on `from` itself the group is marked so that a
    /// Pathfinder effect among them combines only faces ([`crate::NodeExtras::object_pieces`]). A
    /// document does not save the mark: a group stored in one is settled first
    /// (`settle_object_pieces` of the effects crate).
    pub fn take_effects_as_group(&mut self, from: &Node) {
        self.appearance.effects = from.effects_as_group();
        let combines = !self.appearance.effects.iter().all(crate::Effect::goes_on_art);
        let marked = combines && three_d(&self.appearance.effects);
        if self.extras().object_pieces != marked {
            self.extras_mut().object_pieces = marked;
        }
    }

    /// The effects that a group of flat pieces of this object, which is no group or layer, carries:
    /// type as its outlines, a symbol instance as its art, pattern tiles or a type path's frame. A
    /// visible 3D effect on the object itself builds faces from the pieces, and the Pathfinder effects
    /// of any object but a symbol instance then combine those, listed before or after it, so the group
    /// carries all of the object's effects. Otherwise it carries the ones that go on its art
    /// ([`Appearance::effects_on_art`]): with a 3D effect only on a fill or stroke, the group would
    /// combine the flat pieces before their faces are built.
    pub(crate) fn effects_on_pieces(&self) -> Vec<crate::Effect> {
        if three_d(&self.appearance.effects) { self.effects_as_group() } else { self.appearance.effects_on_art() }
    }

    /// Give this group of flat pieces the effects of `from`, the object they are pieces of: all of
    /// them with a visible 3D effect on the object itself, otherwise the ones that go on its art
    /// ([`Appearance::effects_on_art`]). The group is marked so that a Pathfinder effect among them
    /// combines only faces ([`crate::NodeExtras::object_pieces`]).
    pub(crate) fn take_effects_on_pieces(&mut self, from: &Node) {
        self.appearance.effects.clear();
        self.add_effects_on_pieces(from);
    }

    /// [`Self::take_effects_on_pieces`] after the effects that this group has already.
    pub(crate) fn add_effects_on_pieces(&mut self, from: &Node) {
        let effects = from.effects_on_pieces();
        if !effects.iter().all(crate::Effect::goes_on_art) {
            self.extras_mut().object_pieces = true;
        }
        self.appearance.effects.extend(effects);
    }

    /// Does this group hold the flat pieces of one object, with a visible 3D effect still to build
    /// faces from them ([`crate::NodeExtras::object_pieces`])?
    pub fn awaits_faces(&self) -> bool {
        self.extras().object_pieces && three_d(&self.appearance.effects)
    }

    /// Is this type with a visible Pathfinder effect that combines its letters? With a 3D effect it
    /// combines the faces of the type instead ([`Node::has_faces`]), and a clipping path clips by all
    /// its letters. The outlines of the type are then the shapes the effect leaves, so the group of
    /// those outlines does not carry it ([`crate::Effect::goes_on_art`]). An effect that leaves the
    /// letters as they are does not combine them ([`crate::Effect::leaves_members`]).
    pub fn combines_letters(&self) -> bool {
        self.would_combine_letters() && !self.is_clipping_path()
    }

    /// [`Node::combines_letters`], whether or not this is a clipping path.
    pub(crate) fn would_combine_letters(&self) -> bool {
        matches!(self.kind, NodeKind::Text(_)) && self.appearance.effects.iter().any(|e| !e.goes_on_art() && !e.leaves_members()) && !self.has_faces()
    }

    /// Would a visible Pathfinder effect on this object combine the members of the group that takes its
    /// place? On a group or layer that is no clip group it combines the members. On a clip group it does
    /// nothing, on its 3D art either. Any other object gives it faces to combine when it has 3D faces
    /// ([`Node::has_faces`]), shows no image, which no 3D effect builds faces from, and holds no more
    /// objects than a 3D effect takes ([`Node::shows_image_in`], with the symbols and placed documents of
    /// `doc`). The letters of type are combined before that group is made ([`Node::combines_letters`]).
    pub(crate) fn runs_pathfinder(&self, doc: Option<&crate::Document>) -> bool {
        self.runs_pathfinder_looking(doc).0
    }

    /// [`Node::runs_pathfinder`], and the art of the symbols and placed documents of `doc` that the
    /// answer depends on.
    pub(crate) fn runs_pathfinder_looking(&self, doc: Option<&crate::Document>) -> (bool, Vec<super::shown_image::Looked>) {
        match self.kind {
            NodeKind::Group { clip, .. } => (!clip, Vec::new()),
            NodeKind::Layer { .. } => (true, Vec::new()),
            _ if !self.has_faces() => (false, Vec::new()),
            _ => {
                let image = self.shows_image_in(doc);
                (!image.shows, image.looked)
            }
        }
    }

    /// Can a visible 3D effect build faces from this object, which is no group or layer? That is
    /// one on a path, a compound path or type, or on a visible fill or stroke of it, and one on a
    /// live object itself: a blend, an envelope, a repeat, a gradient mesh, an Intertwine group or a
    /// placed document, but for the crossed box that Outline mode shows for that
    /// ([`crate::placed_document::Crossed`]). Other objects have no faces. Those of a symbol
    /// instance are not counted: its Pathfinder effects do nothing, on its 3D art either
    /// ([`crate::symbol_overrides::drop_instance_pathfinder`]).
    pub fn has_faces(&self) -> bool {
        let on_object = three_d(&self.appearance.effects);
        match self.kind {
            NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => {
                on_object || self.appearance.items.iter().any(|i| i.visible() && three_d(i.effects()))
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Mesh(_) | NodeKind::Intertwine { .. } => on_object,
            NodeKind::PlacedDocument(_) => on_object && !crate::placed_document::crossed(),
            _ => false,
        }
    }

    pub fn group(id: NodeId, children: Vec<Arc<Node>>) -> Self {
        Self::new(id, NodeKind::Group { children, clip: false })
    }

    pub fn layer(id: NodeId, name: &str, color: LayerColor) -> Self {
        let mut n = Self::new(
            id,
            NodeKind::Layer {
                color,
                template: false,
                printable: true,
                children: vec![],
                clip: false,
                preview: true,
                dim_images: None,
                dim_all_art: false,
            },
        );
        n.name = Some(name.to_string());
        n
    }

    pub fn children(&self) -> Option<&Vec<Arc<Node>>> {
        match &self.kind {
            NodeKind::Layer { children, .. }
            | NodeKind::Group { children, .. }
            | NodeKind::Compound { children, .. }
            | NodeKind::Blend { children, .. }
            | NodeKind::Envelope { content: children, .. }
            | NodeKind::Repeat(RepeatSpec { source: children, .. })
            | NodeKind::Intertwine { children } => Some(children),
            _ => None,
        }
    }

    pub fn children_mut(&mut self) -> Option<&mut Vec<Arc<Node>>> {
        match &mut self.kind {
            NodeKind::Layer { children, .. }
            | NodeKind::Group { children, .. }
            | NodeKind::Compound { children, .. }
            | NodeKind::Blend { children, .. }
            | NodeKind::Envelope { content: children, .. }
            | NodeKind::Repeat(RepeatSpec { source: children, .. })
            | NodeKind::Intertwine { children } => Some(children),
            _ => None,
        }
    }

    /// Does this object or layer move with its artboard? Locked and hidden ones only with
    /// `locked_and_hidden` (Selection & Anchor Display › Move Locked and Hidden Artwork with
    /// Artboard).
    pub fn rides_with_artboard(&self, locked_and_hidden: bool) -> bool {
        locked_and_hidden || (!self.locked && self.visible)
    }

    pub fn is_layer(&self) -> bool {
        matches!(self.kind, NodeKind::Layer { .. })
    }

    /// A ruler guide ([`NodeKind::RulerGuide`]).
    pub fn is_ruler_guide(&self) -> bool {
        matches!(self.kind, NodeKind::RulerGuide { .. })
    }

    /// A guide of either kind: a ruler guide, or a path made into a guide.
    pub fn is_guide(&self) -> bool {
        matches!(self.kind, NodeKind::RulerGuide { .. } | NodeKind::Path { guide: true, .. })
    }

    /// Whether this object is a guide, or holds shown objects (a group, a compound path, a live object)
    /// that are all guides or hold only guides. The boundary of a Repeater does not count. The clipping
    /// path of a clip group does, shown or not.
    pub fn holds_only_guides(&self) -> bool {
        if self.is_guide() {
            return true;
        }
        let (boundary, clip) = (self.repeater_boundary(), self.clipping_path_index());
        let counts = |i: usize, c: &Node| (c.visible || Some(i) == clip) && Some(c.id) != boundary;
        let mut held = self.children().into_iter().flatten().enumerate().filter(|(i, c)| counts(*i, c)).map(|(_, c)| c).peekable();
        held.peek().is_some() && held.all(|c| c.holds_only_guides())
    }

    /// This object without the paths made into guides among the members of its groups, layers,
    /// Intertwine groups and compound paths, at any depth, for measuring the art around them while
    /// Lock Guides or Hide Guides leaves them out (#8538). The clipping path of a clip group or
    /// layer and the original shapes of a Shaper group stay, guides or not, so the object keeps
    /// its structure. `None` when it holds no such guide.
    pub fn without_guides(&self) -> Option<Node> {
        let (NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Intertwine { children }
        | NodeKind::Compound { children, .. }) = &self.kind
        else {
            return None;
        };
        let keep = if self.clips() { self.clipping_path_index() } else { self.extras().shaper.is_some().then_some(0) };
        let mut changed = false;
        let mut out = Vec::with_capacity(children.len());
        for (i, c) in children.iter().enumerate() {
            if Some(i) != keep && matches!(c.kind, NodeKind::Path { guide: true, .. }) {
                changed = true;
            } else if let Some(stripped) = c.without_guides() {
                changed = true;
                out.push(Arc::new(stripped));
            } else {
                out.push(c.clone());
            }
        }
        if !changed {
            return None;
        }
        let mut n = self.clone();
        if let Some(c) = n.children_mut() {
            *c = out;
        }
        Some(n)
    }

    /// A template layer (Layer Options → Template).
    pub fn is_template(&self) -> bool {
        matches!(self.kind, NodeKind::Layer { template: true, .. })
    }

    /// Does this object leave no paint of its own on the page: hidden, a template layer, or at 0%
    /// opacity? It can still give a clipping path, a contour or a knockout its shape.
    pub fn draws_nothing(&self) -> bool {
        !self.visible || self.is_template() || self.opacity <= 0.0
    }

    /// Whether a view that hides template layers (`templates`) or guides (`guides`) leaves this
    /// object out: a template layer while templates are hidden, or a path made into a guide while
    /// guides are hidden. The canvas draws ruler guides apart from the art.
    pub fn hidden_by_view(&self, templates: bool, guides: bool) -> bool {
        (templates && self.is_template()) || (guides && matches!(self.kind, NodeKind::Path { guide: true, .. }))
    }

    /// The art objects of this container: its children, looking through sublayers, which are not
    /// objects (bottom first). With `editable`, only the visible, unlocked objects in visible,
    /// unlocked, non-template sublayers.
    pub fn layer_art(&self, editable: bool) -> Vec<NodeId> {
        fn visit(n: &Node, editable: bool, out: &mut Vec<NodeId>) {
            for c in n.children().into_iter().flatten() {
                if c.is_ruler_guide() || (editable && (!c.visible || c.locked || c.is_template())) {
                    continue;
                }
                if c.is_layer() {
                    visit(c, editable, out);
                } else {
                    out.push(c.id);
                }
            }
        }
        let mut out = vec![];
        visit(self, editable, &mut out);
        out
    }

    pub fn is_container(&self) -> bool {
        self.children().is_some()
    }

    /// Full opacity, Normal blending, no isolation, knockout or opacity mask (the Layers panel
    /// fills an object's target circle otherwise).
    pub fn has_default_transparency(&self) -> bool {
        self.opacity >= 1.0
            && self.blend == BlendMode::Normal
            && !self.isolate
            && self.knockout == Knockout::Neutral
            && !self.knockout_shape
            && self.extras().mask.is_none()
    }

    /// Kind name as the Layers panel / Properties panel shows it.
    pub fn kind_label(&self) -> &'static str {
        match &self.kind {
            NodeKind::Layer { .. } => "Layer",
            NodeKind::Group { clip: true, .. } => "Clip Group",
            NodeKind::Group { .. } if self.extras().objects_on_path.is_some() => "Objects on Path",
            NodeKind::Group { .. } if self.extras().compound_shape => "Compound Shape",
            NodeKind::Group { .. } if crate::mockup::parts(self).is_some() => "Mockup",
            NodeKind::Group { .. } => "Group",
            NodeKind::Path { live: Some(l), .. } => l.label(),
            NodeKind::Path { guide: true, .. } => "Guide",
            NodeKind::Path { .. } => "Path",
            NodeKind::Compound { .. } => "Compound Path",
            NodeKind::Text(_) => "Type",
            NodeKind::Image(_) => "Image",
            NodeKind::SymbolInstance { .. } => "Symbol",
            NodeKind::Blend { .. } => "Blend",
            NodeKind::Envelope { .. } => "Envelope",
            NodeKind::Mesh(_) => "Mesh",
            NodeKind::Repeat(r) => r.kind.label(),
            NodeKind::PlacedDocument(_) => "Placed Document",
            NodeKind::Intertwine { .. } => "Intertwine",
            NodeKind::RulerGuide { .. } => "Guide",
        }
    }

    /// Name shown in the Layers panel: explicit name or `<Kind>`.
    pub fn display_name(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        match &self.kind {
            NodeKind::Text(t) => {
                let s: String = t.plain_text().chars().take(32).collect();
                if s.is_empty() { "<Text>".into() } else { s }
            }
            _ => format!("<{}>", self.kind_label()),
        }
    }

    /// [`Self::display_name`], or its XML id when Preferences › Units › Identify Objects By is XML ID.
    pub fn identify_label(&self, xml_id: bool) -> String {
        let name = self.display_name();
        if xml_id { crate::xml_id::from_object_name(&name) } else { name }
    }

    /// Path data for path nodes.
    pub fn path_data(&self) -> Option<&PathData> {
        match &self.kind {
            NodeKind::Path { path, .. } => Some(path),
            _ => None,
        }
    }

    /// How many anchors this object itself stores, without those of its members, Intertwine areas and
    /// opacity mask: a path's with its uncut outline, the frame or path of type with the outlines it
    /// wraps around, a blend's spine, the outline or points of an envelope, the points of a gradient
    /// mesh, and the reshaped outline a Repeater keeps of its boundary.
    pub fn own_anchors(&self) -> usize {
        use crate::live::EnvelopeKind;

        match &self.kind {
            NodeKind::Path { path, live, .. } => {
                let uncut = match live.as_deref() {
                    Some(LiveShape::Path { base, .. }) => base.anchor_count(),
                    _ => 0,
                };
                path.anchor_count().saturating_add(uncut)
            }
            NodeKind::Text(t) => {
                let own = match &t.kind {
                    crate::TextKind::Point => 0,
                    crate::TextKind::Area { frame: path } | crate::TextKind::OnPath { path, .. } => path.anchor_count(),
                };
                t.wrap.iter().map(|w| w.path.anchor_count()).fold(own, usize::saturating_add)
            }
            NodeKind::Blend { spec, .. } => spec.spine.as_ref().map_or(0, |p| p.anchor_count()),
            NodeKind::Mesh(m) => m.points.len(),
            NodeKind::Envelope { kind, .. } => match &**kind {
                EnvelopeKind::Mesh { points, handles, .. } => points.len().saturating_add(handles.len()),
                EnvelopeKind::TopObject { path, .. } => path.anchor_count(),
                EnvelopeKind::Warp { .. } => 0,
            },
            NodeKind::Repeat(r) => match &r.kind {
                crate::RepeatKind::Repeater(g) => g.boundary_outline_anchors(),
                _ => 0,
            },
            _ => 0,
        }
    }

    /// The path whose anchors the anchor tools edit, in document space: a path's, or the path of
    /// type on a path outside perspective (Add, Delete and Anchor Point tools, Pen + Alt). None for
    /// type that follows another object's path ([`crate::TextObject::fitted`]): that path is the one to edit.
    pub fn anchor_path(&self) -> Option<std::borrow::Cow<'_, PathData>> {
        match &self.kind {
            NodeKind::Path { path, .. } => Some(std::borrow::Cow::Borrowed(path)),
            NodeKind::Text(t) if self.extras().perspective.is_none() && t.fitted.is_none() => t.type_path().map(std::borrow::Cow::Owned),
            _ => None,
        }
    }

    pub fn path_data_mut(&mut self) -> Option<&mut PathData> {
        match &mut self.kind {
            NodeKind::Path { path, .. } => Some(path),
            _ => None,
        }
    }

    /// The path a path's or compound path's own strokes follow (a compound's members' together).
    pub fn stroke_path(&self) -> Option<craft_geom::BezPath> {
        match &self.kind {
            NodeKind::Path { path, .. } => Some(path.to_bezpath()),
            NodeKind::Compound { children, .. } => Some(presized_bezpath(children.iter().filter_map(|c| c.path_data()))),
            _ => None,
        }
    }

    /// Whether a stroke this path or compound path paints with has its end arrowhead on a subpath
    /// before the last ([`crate::StrokeLayer::end_arrow_subpath`]).
    pub fn has_end_arrow_before_last(&self) -> bool {
        let mut named = self.appearance.painted_strokes().filter(|s| s.end_arrow.is_some()).filter_map(|s| s.end_arrow_subpath).peekable();
        if named.peek().is_none() {
            return false;
        }
        let lines = |p: &PathData| p.subpaths.iter().filter(|sp| crate::arrow::has_line(sp)).count();
        let count: usize = match &self.kind {
            NodeKind::Path { path, .. } => lines(path),
            NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).map(lines).sum(),
            _ => 0,
        };
        named.any(|i| i < count.saturating_sub(1))
    }
}

/// Build one [`craft_geom::BezPath`] from `paths`, pre-allocating its element buffer up front.
pub(crate) fn presized_bezpath<'a>(paths: impl Iterator<Item = &'a PathData> + Clone) -> craft_geom::BezPath {
    // Sized up front: grown by doubling, the path of a compound path of hundreds of thousands of
    // anchors is copied into ever larger buffers, up to tens of MB, on every call.
    let subpaths = || paths.clone().flat_map(|pd| &pd.subpaths);
    let elements = subpaths().filter(|sp| !sp.anchors.is_empty()).map(|sp| 1 + sp.segment_count() + usize::from(sp.closed)).sum();
    let mut bp = craft_geom::BezPath::from_vec(Vec::with_capacity(elements));
    subpaths().for_each(|sp| sp.to_bezpath_into(&mut bp));
    bp
}

impl Node {
    /// How far the letters of the area type and type on a path in this object, at any depth, can
    /// stand from their frames and paths ([`crate::TextObject::letters_past_bounds`]), stretched as
    /// the cells of the Repeaters in it place them. With `symbols` the letters in the art of the
    /// symbols its instances show count too, stretched as the instances place it. Type and symbols in
    /// perspective are left out, as [`Self::reach_bounds`] measures them by their frame, path or art
    /// box.
    pub(crate) fn letters_past_bounds(&self, symbols: Option<&SymbolBoxes>) -> f64 {
        match &self.kind {
            NodeKind::Text(t) if self.projection().is_none() => t.letters_past_bounds(),
            NodeKind::SymbolInstance { .. } => symbols.map_or(0.0, |s| s.instance_letters_past(self)),
            NodeKind::Repeat(r) => match symbols {
                Some(s) => r.reach_of_copies(s, |n| n.letters_past_bounds(symbols)),
                None => r.reach_of_stretched_copies(|n| n.letters_past_bounds(None)),
            },
            _ => self.children().into_iter().flatten().map(|n| n.letters_past_bounds(symbols)).fold(0.0, f64::max),
        }
    }

    /// A quick box round everything the object can paint, for culling clicks: paths and compound
    /// paths grow their geometric bounds by the farthest their strokes can reach from any path
    /// ([`Appearance::outset`]) instead of measuring along their shape. A clip group's or a
    /// clipping layer's box takes in the region that the live geometry effects of its clipping
    /// path give it ([`crate::hit::set_clip_region`]). An image's box takes in
    /// the shapes its own fills and strokes paint ([`crate::hit::set_image_paint`]). Groups, layers
    /// without a clipping mask and Intertwine groups take in their members' boxes, grown by their
    /// own strokes. Symbol instances are measured as in [`Node::visual_bounds`], taking in the
    /// shapes their art paints with the geometry effects of their own fill or stroke
    /// ([`crate::hit::set_image_paint`]). A blend's box takes in where its spine can put its keys
    /// and steps. The box of area type or type on a path takes in the letters that stand out of the
    /// frame or away from the path ([`crate::TextObject::letters_box`]), and so do those of a blend
    /// and a Repeat of such type.
    pub fn reach_bounds(&self) -> Option<Rect> {
        self.reach(None)
    }

    /// [`Node::reach_bounds`] with symbol instances measured by their symbol's art box from
    /// `symbols`. An instance that only moves its art is measured as the art's visual box moved,
    /// and any other instance is measured as its geometric box ([`Node::geometric_bounds_with`])
    /// grown by the farthest a stroke in the art can reach. For an instance placed through 9-slice
    /// guides, that box also holds the art box placed by each cell's map
    /// ([`crate::NineSliceMap::placement_bounds`]). An instance whose art holds an instance of a
    /// symbol with 9-slice guides at any depth is measured as its art placed by its transform. An
    /// instance whose art holds a clipping path with live geometry effects also takes in the region
    /// they give it ([`crate::hit::set_clip_region`]): moved with the instance when it only moves its
    /// art, otherwise placed by it and grown by as far as the region reaches past the art, times √2
    /// and the larger of 1 and the Frobenius norm of the transform's linear part. An instance whose
    /// art holds area type or type on a path with letters that stand out of the frame or away from the
    /// path ([`crate::TextObject::letters_box`]) grows by as far as they can stand from it, times the
    /// most the instance stretches its art ([`SymbolBoxes::placed_stretch`]).
    pub fn reach_bounds_with(&self, symbols: &SymbolBoxes) -> Option<Rect> {
        symbols.quickly(|| self.reach(Some(symbols)))
    }

    /// The box of [`Node::reach_bounds`], or of [`Node::reach_bounds_with`] when `symbols` is given.
    pub(crate) fn reach(&self, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        match &self.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                let o = self.appearance.outset();
                self.geometric(symbols).map(|b| b.inflate(o, o))
            }
            // The members' reach, grown by the container's own strokes.
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
                let o = self.appearance.outset();
                children
                    .iter()
                    .skip(usize::from(self.extras().shaper.is_some()))
                    .fold(None, |acc, c| craft_geom::union_opt(acc, c.reach(symbols)))
                    .map(|b| b.inflate(o, o))
            }
            NodeKind::Intertwine { children } => children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, c.reach(symbols))),
            // The frame and each shape the image's own fills and strokes paint.
            NodeKind::Image(_) => self.with_own_paint(self.geometric(symbols), symbols),
            // Keys and steps placed on a spine, turned to it with Align to Path, can reach past the
            // keys and the spine.
            NodeKind::Blend { children, spec } => {
                let o = self.letters_past_bounds(symbols);
                craft_geom::union_opt(self.visual(symbols), crate::blend::rail_reach(children, spec, symbols)).map(|b| b.inflate(o, o))
            }
            // The copies are measured by the frames and paths of the type in them. A Repeater can
            // scale its copies, their letters with them.
            NodeKind::Repeat(_) => {
                let o = self.letters_past_bounds(symbols);
                self.visual(symbols).map(|b| b.inflate(o, o))
            }
            // The live geometry effects of a clipping path can move or grow the region it clips to
            // past its plain shape ([`crate::hit::set_clip_region`]), and the letters of clipping type can
            // stand out of its frame or away from its path.
            NodeKind::Layer { children, clip: true, .. } | NodeKind::Group { children, clip: true } => {
                let region = split_clipping_path(children).and_then(|(clip, _)| {
                    let past = clip.letters_past_bounds(symbols);
                    let letters = (past > 0.0).then(|| clip.geometric(symbols)).flatten().map(|b| b.inflate(past, past));
                    craft_geom::union_opt(crate::hit::reshaped_clip_box(clip), letters)
                });
                craft_geom::union_opt(self.visual(symbols), region)
            }
            // The live geometry effects of the clipping paths in the art can draw it past its box,
            // and the box takes in each shape the art paints with the geometry effects of the
            // instance's own fill or stroke. The visual box holds the frames and paths of the type in
            // the art, and the letters can stand out of them.
            NodeKind::SymbolInstance { symbol, xf } => {
                let letters = self.letters_past_bounds(symbols);
                let drawn = self.visual(symbols).map(|b| b.inflate(letters, letters));
                let Some((s, art, region)) = symbols.and_then(|s| {
                    let a = s.art(symbol)?;
                    Some((s, a, a.reshaped?))
                }) else {
                    return self.with_own_paint(drawn, symbols);
                };
                let map = s.document().symbol_slice_map_of(symbol, art.frame, *xf);
                let placed = if moves_only(*xf) && map.is_none() {
                    xf.transform_rect_bbox(region)
                } else {
                    // An effect can reach a fixed distance past the art or a distance in proportion
                    // to its size, as `SymbolBoxes::effects_reach` estimates it.
                    let g = art.geometric;
                    let all = region.union(g);
                    let past = [g.x0 - region.x0, region.x1 - g.x1, g.y0 - region.y0, region.y1 - g.y1].into_iter().fold(0.0_f64, f64::max);
                    let [a, b, c, d, _, _] = xf.as_coeffs();
                    let grow = past * std::f64::consts::SQRT_2 * (a * a + b * b + c * c + d * d).sqrt().max(1.0);
                    map.map_or_else(|| xf.transform_rect_bbox(all), |m| m.placement_bounds(all)).inflate(grow, grow)
                };
                let o = self.appearance.outset();
                self.with_own_paint(craft_geom::union_opt(drawn, self.projected(Some(placed)).map(|b| b.inflate(o, o))), symbols)
            }
            // The letters can stand out of area type's frame or away from the path of type on a
            // path, with inline graphics among them whose strokes paint past their room. Type in
            // perspective is measured by its projected frame or path alone.
            NodeKind::Text(t) if self.projection().is_none() => {
                let inline_outset = symbols.map_or(0.0, |s| s.inline_outset(t));
                let o = self.appearance.outset().max(t.char_paint_reach()).max(inline_outset);
                craft_geom::union_opt(self.visual(symbols), t.letters_box().map(|b| t.xf.transform_rect_bbox(b).inflate(o, o)))
            }
            _ => self.visual(symbols),
        }
    }

    /// `start` grown by each shape the node's own fills and strokes paint
    /// ([`crate::hit::set_image_paint`]), a stroke's grown by the farthest it can reach from its
    /// shape.
    fn with_own_paint(&self, start: Option<Rect>, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        crate::hit::image_paint(symbols.map(SymbolBoxes::document), self).iter().fold(start, |acc, (bp, _, item)| {
            let o = if let crate::AppearanceItem::Stroke(s) = item { s.reach() } else { 0.0 };
            craft_geom::union_opt(acc, (!bp.elements().is_empty()).then(|| bp.bounding_box().inflate(o, o)))
        })
    }

    /// Geometric bounds (no stroke), recursively. Clip groups are bounded by the shapes their
    /// clipping path clips to ([`Node::clip_box`]). A symbol instance is measured as its transform
    /// applied to the 20 × 20 square around the origin that symbols made in the app keep their art
    /// in ([`Node::geometric_bounds_with`] measures its art).
    pub fn geometric_bounds(&self) -> Option<Rect> {
        self.geometric(None)
    }

    /// [`Node::geometric_bounds`] with each symbol instance measured by its artwork from `symbols`.
    /// An instance is measured as the square when its symbol
    /// is missing, when its symbol or a symbol nested in its art holds an instance of itself, and
    /// when symbols nest 32 deep in its art.
    pub fn geometric_bounds_with(&self, symbols: &SymbolBoxes) -> Option<Rect> {
        self.geometric(Some(symbols))
    }

    /// [`Node::geometric_bounds_with`] with each envelope, those in groups, blends and repeats too,
    /// measured where it draws the art of the symbol instances in it. That can be past the envelope's
    /// own shape, which [`Node::geometric_bounds_with`] measures. Without such an envelope the two are
    /// the same.
    pub fn drawn_geometric_bounds_with(&self, symbols: &SymbolBoxes) -> Option<Rect> {
        if !crate::live::holds_enveloped_instances(self) {
            return self.geometric_bounds_with(symbols);
        }
        crate::live::geometric_with_drawn_envelopes(self, symbols)
    }

    /// [`Node::geometric_bounds_with`] the symbols of `doc` for art that shows a symbol instance, and
    /// [`Node::geometric_bounds`] for any other art and without a document
    /// ([`crate::Document::symbol_boxes_for`]).
    pub fn geometric_bounds_in(&self, doc: Option<&crate::Document>) -> Option<Rect> {
        match doc.and_then(|doc| doc.symbol_boxes_for(self)) {
            Some(symbols) => self.geometric_bounds_with(&symbols),
            None => self.geometric_bounds(),
        }
    }

    /// Children that contribute to a container's editing bounds. A live trace retains a hidden bitmap for
    /// re-tracing/release; only source-image views measure that bitmap. Selection highlights outline
    /// [`Node::drawn_children`].
    pub fn editing_children(&self) -> &[Arc<Node>] {
        let children = self.children().map(Vec::as_slice).unwrap_or_default();
        let trace_source = !self.trace_view().shows_source() && self.trace_source().is_some_and(|n| !n.visible);
        let skip = usize::from(self.extras().shaper.is_some() || trace_source);
        children.get(skip..).unwrap_or_default()
    }

    /// The children a selection highlight outlines: [`Node::editing_children`] without the hidden
    /// members, which the canvas does not draw. An Image Trace object's hidden source image stays
    /// when the object's view shows it, and every path of a compound path stays, since the compound
    /// path draws all of them.
    pub fn drawn_children(&self) -> impl Iterator<Item = &Arc<Node>> {
        let members = !matches!(self.kind, NodeKind::Compound { .. });
        let source = self.trace_source().filter(|_| self.trace_view().shows_source());
        self.editing_children().iter().filter(move |c| !members || c.visible || source.is_some_and(|s| Arc::ptr_eq(s, c)))
    }

    /// The first child of an Image Trace object when it is an image: the bitmap the trace keeps.
    pub(crate) fn trace_source(&self) -> Option<&Arc<Node>> {
        self.extras().trace.as_ref()?;
        self.children()?.first().filter(|n| matches!(n.kind, NodeKind::Image(_)))
    }

    /// The box of [`Node::geometric_bounds`], or of [`Node::geometric_bounds_with`] when `symbols`
    /// is given.
    pub(crate) fn geometric(&self, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        let union = |nodes: &[Arc<Node>]| nodes.iter().fold(None, |acc, c| craft_geom::union_opt(acc, c.geometric(symbols)));
        match &self.kind {
            NodeKind::Path { path, .. } => {
                let cut = if symbols.is_some_and(SymbolBoxes::measures_frames) { self.extras().slicing_box } else { None };
                cut.or_else(|| path.bounds())
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                split_clipping_path(children).and_then(|(c, _)| c.clip_box(symbols))
            }
            NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } => self
                .editing_children()
                .iter()
                .filter(|c| c.visible || !matches!(self.kind, NodeKind::Layer { .. }))
                .fold(None, |acc, c| craft_geom::union_opt(acc, c.geometric(symbols))),
            NodeKind::Text(t) => self.projected_type_box().or_else(|| t.bounds()),
            // A distorted image is bounded by its corners.
            NodeKind::Image(_) if self.is_distorted_image() => {
                self.image_corners().map(|q| q[1..].iter().fold(Rect::from_points(q[0], q[0]), |r, p| r.union_pt(*p)))
            }
            NodeKind::Image(im) => Some(im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, im.width as f64, im.height as f64))),
            NodeKind::SymbolInstance { symbol, xf } => {
                // At the work limit this is an estimate of rebuilt live layouts.
                let bounds = symbols.map_or_else(|| xf.transform_rect_bbox(SYMBOL_SQUARE), |s| s.instance_geometric(self, symbol, *xf));
                let shown = symbols.and_then(|s| s.shown_by_paint(self, symbol, *xf, Affine::IDENTITY, false));
                let bounds = match symbols {
                    Some(symbols) if symbols.measures_drawn_envelopes() => symbols.with_shrunk_grids(symbol, *xf, bounds),
                    _ => bounds,
                };
                self.projected(craft_geom::union_opt(Some(bounds), shown))
            }
            NodeKind::Blend { children, spec } => craft_geom::union_opt(union(children), spec.spine.as_ref().and_then(|s| s.bounds())),
            NodeKind::Envelope { content, kind, frame, options, .. } => match symbols {
                Some(symbols) if symbols.measures_drawn_envelopes() => crate::live::envelope_drawn_bounds(content, kind, **frame, *options, symbols),
                _ => crate::live::envelope_bounds(content, kind, **frame, *options),
            },
            NodeKind::Mesh(m) => m.bounds(),
            // Measure copies where the repeat draws them. Template also uses these symbol
            // boxes to fit each named source by its own artwork.
            NodeKind::Repeat(r) => match symbols {
                None => r.bounds(None),
                Some(symbols) if symbols.measures_drawn_envelopes() => r.drawn_copies_bounds(symbols),
                Some(symbols) if symbols.measures_exact_geometry() => r.bounds_in_frame(symbols, Affine::IDENTITY, false),
                Some(symbols) if r.template_layout() => r.template_bounds(symbols, Affine::IDENTITY, 0.0),
                Some(symbols) => r.copies_bounds(|| union(r.repeated()), symbols),
            },
            NodeKind::PlacedDocument(p) => Some(p.bounds()),
            // The members drawn over the others are drawn where they are.
            NodeKind::Intertwine { children } => union(children),
            // A ruler guide runs across the canvas (or an artboard): it adds nothing to a box.
            NodeKind::RulerGuide { .. } => None,
        }
    }

    /// The box of what a path, or the paths of a compound path, draw before the strokes' reach
    /// ([`PathData::drawn_bounds`]): lone anchors of closed subpaths count only with `dots`. Other
    /// members of a compound path count by their geometric box. `None` when nothing is drawn.
    fn drawn(&self, symbols: Option<&SymbolBoxes>, dots: bool) -> Option<Rect> {
        match &self.kind {
            NodeKind::Path { path, .. } => path.drawn_bounds(dots),
            NodeKind::Compound { .. } => self.editing_children().iter().fold(None, |acc, c| craft_geom::union_opt(acc, c.drawn(symbols, dots))),
            _ => self.geometric(symbols),
        }
    }

    /// Visual bounds: what the object paints, its strokes included (paths and compound paths
    /// measure theirs along their own shape, see [`Appearance::stroked_bounds`]). An image is
    /// measured by its frame. A symbol instance is measured as in [`Node::geometric_bounds`],
    /// grown by its own strokes' reach ([`Node::visual_bounds_with`] measures its art).
    pub fn visual_bounds(&self) -> Option<Rect> {
        self.visual(None)
    }

    /// [`Node::visual_bounds`] with symbol instances measured by their symbol's art from
    /// `symbols`, the strokes in it included. An instance that only moves its art is measured as
    /// the art's visual box moved. Any other instance is measured as its art transformed by it with
    /// the strokes at their own weight, as the renderer draws it, and never smaller than its
    /// geometric box ([`Node::geometric_bounds_with`]). Instances inside symbol art are measured as
    /// in [`Node::reach_bounds_with`]. In boxes made by [`SymbolBoxes::with_brush_art`], the box of
    /// an instance whose art holds brushed strokes grows by as far as their brush art can paint. In
    /// boxes made by [`SymbolBoxes::without_art_strokes`], an instance is measured as its art's
    /// geometric box placed by its transform, grown by its own strokes. With
    /// [`SymbolBoxes::with_exact_geometry`], these boxes follow oblique and rebuilt outlines.
    /// At the work limit, the rectangle is an estimate and can miss edges of rebuilt artwork.
    pub fn visual_bounds_with(&self, symbols: &SymbolBoxes) -> Option<Rect> {
        self.visual(Some(symbols))
    }

    /// A box round a group or layer without a clipping path, from boxes round its
    /// [`Node::editing_children`], grown by the farthest its own paint can reach from any path
    /// ([`Appearance::outset`]): for boxes measured where the members' shapes are not at hand.
    /// [`Node::visual_of_measured_members`] measures the paint along the members.
    pub fn visual_of_members(&self, members: impl Iterator<Item = Option<Rect>>) -> Option<Rect> {
        // The container's own paints draw around its members.
        let o = self.appearance.outset();
        members.fold(None, craft_geom::union_opt).map(|b| b.inflate(o, o))
    }

    /// The visual box of a group or layer without a clipping path, from its
    /// [`Node::editing_children`] paired with their visual boxes: for a walk that measures the
    /// members as well. The container's own paint is measured along the shape of each member
    /// path and compound path, at any depth in its groups. It paints nothing around images, symbol
    /// instances, guides and hidden members. Other members' boxes grow by the farthest the paint
    /// can reach ([`Appearance::outset`]), measured with `symbols` as in
    /// [`Node::visual_bounds_with`].
    pub fn visual_of_measured_members<'a>(
        &self,
        members: impl Iterator<Item = (&'a Node, Option<Rect>)>,
        symbols: Option<&SymbolBoxes>,
    ) -> Option<Rect> {
        let draws = self.paints_past_members();
        members.fold(None, |acc, (c, b)| {
            let own = if draws { c.paints_of_container(&self.appearance, Some(b), symbols) } else { None };
            craft_geom::union_opt(craft_geom::union_opt(acc, b), own)
        })
    }

    /// Whether the fills and strokes of this group or layer can paint past its members' own boxes.
    fn paints_past_members(&self) -> bool {
        self.appearance.fill_outset() > 0.0 || self.appearance.painted_strokes().next().is_some()
    }

    /// The members of a group or layer whose visual box is the union of their visual boxes and
    /// nothing else ([`Node::visual_of_measured_members`]): `None` with a clipping path, with paint
    /// of its own that can reach past the members, and for other objects.
    pub(crate) fn united_members(&self) -> Option<&[Arc<Node>]> {
        let plain = matches!(self.kind, NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. });
        (plain && !self.paints_past_members()).then(|| self.editing_children())
    }

    /// The box the paints of `appearance`, the appearance of a group or layer that holds this
    /// object, paint along it, measured with `symbols` as in [`Node::visual_bounds_with`]: the box
    /// [`Node::visual_of_measured_members`] takes in for this member besides its own visual box.
    pub fn painted_by_container(&self, appearance: &Appearance, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        if appearance.fill_outset() == 0.0 {
            appearance.painted_strokes().next()?;
        }
        self.paints_of_container(appearance, None, symbols)
    }

    /// The box the paints of `appearance`, a container's, paint along this member, whose visual
    /// box is `measured` when known: along the shape of a path or compound path, as it measures its
    /// own paint ([`Appearance::stroked_bounds`]); along the members of a group or layer without
    /// a clipping path that is not a compound shape; nothing for a hidden member, a guide, an image,
    /// a symbol instance or art that stands for one ([`crate::NodeExtras::operand_instance`]), which the
    /// container paint does not cover; and the member's visual box grown by the farthest the paint can
    /// reach ([`Appearance::outset`]) for anything else.
    fn paints_of_container(&self, appearance: &Appearance, measured: Option<Option<Rect>>, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        if !self.visible || self.is_guide() || self.extras().operand_instance {
            return None;
        }
        match &self.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.stroked_by(appearance, symbols),
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } if !self.is_compound_shape() => {
                self.editing_children().iter().fold(None, |acc, c| craft_geom::union_opt(acc, c.paints_of_container(appearance, None, symbols)))
            }
            NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => None,
            _ => {
                let o = appearance.outset();
                measured.unwrap_or_else(|| self.visual(symbols)).map(|b| b.inflate(o, o))
            }
        }
    }

    /// The visual box of this path or compound path painted with `appearance`,
    /// measured along its shape ([`Appearance::stroked_bounds`]).
    fn stroked_by(&self, appearance: &Appearance, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        // A lone anchor is drawn only as the dot of a round or projecting cap on a closed subpath.
        let dots = appearance.measured_strokes().any(|s| matches!(s.cap, crate::LineCap::Round | crate::LineCap::Square));
        let b = self.drawn(symbols, dots).or_else(|| self.geometric(symbols))?;
        Some(appearance.stroked_bounds(b, || self.stroke_path().unwrap_or_default()))
    }

    /// The visual box of this member of a compound path or compound shape, which paints it with
    /// `appearance`: a path or compound path along its shape, and another object as its geometric box
    /// grown by the farthest the paint can reach ([`Appearance::outset`]).
    pub(crate) fn visual_bounds_painted_by(&self, appearance: &Appearance, symbols: &SymbolBoxes) -> Option<Rect> {
        if matches!(self.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            return self.stroked_by(appearance, Some(symbols));
        }
        let o = appearance.outset();
        self.geometric(Some(symbols)).map(|b| b.inflate(o, o))
    }

    /// The geometric box of the region this object clips to as a clipping path. A clip group uses
    /// its clipping path's box. A group that clips by its members' overlap, or a group or layer
    /// that holds one ([`Node::holds_clip_overlap`]), uses the measured region when available
    /// ([`crate::hit::set_clip_region`]). Otherwise an overlap group uses the box shared by all
    /// its clipping members, and an enclosing group or layer uses the union of its clipping
    /// members' boxes ([`Node::clip_members`]). Other objects use the union of their clipping
    /// shapes' geometric boxes ([`Node::clip_shapes`]). Symbol instances, guides and hidden
    /// members add nothing, including in a blend, envelope, Repeat or Intertwine group unless
    /// it is too large to evaluate for its box. `None` means the clipped art is hidden.
    pub fn clip_box(&self, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        match &self.kind {
            NodeKind::Group { clip: true, .. } => return self.clipping_path()?.clip_box(symbols),
            _ if self.holds_clip_overlap() => {}
            _ => return self.clip_geometric_box(&|n| n.geometric(symbols)),
        }
        if let Some(measured) = crate::hit::overlap_clip_box(self) {
            return measured;
        }
        let mut boxes = self.clip_members().map(|c| c.clip_box(symbols));
        if !self.clips_by_overlap() {
            return boxes.fold(None, craft_geom::union_opt);
        }
        let first = boxes.next()??;
        boxes.try_fold(first, |acc, b| shared_box(acc, b?))
    }

    /// Whether this object, as the clipping path of a clip group, can paint strokes past the region
    /// it clips to ([`Node::clip_paint`]): the group's visual box then takes in its visual box.
    pub(crate) fn strokes_past_clip(&self) -> bool {
        matches!(self.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) || self.extras().clip_pieces
    }

    /// Returns the character stroke margins by axis, or zero for objects other than type.
    /// Projected type uses the margins of its strokes as drawn through the projection.
    pub fn char_stroke_outsets(&self) -> Vec2 {
        let NodeKind::Text(t) = &self.kind else { return Vec2::ZERO };
        match self.projection() {
            Some(h) => t.projected_char_stroke_outsets(&h),
            None => t.char_stroke_outsets(),
        }
    }

    /// The box of [`Node::visual_bounds`], or of [`Node::visual_bounds_with`] when `symbols` is
    /// given. Type path strokes contribute only outside perspective, where the type path draws.
    pub(crate) fn visual(&self, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
        #[cfg(any(test, feature = "visual-box-count"))]
        crate::art_bounds::VISUAL_BOXES.with(|c| c.set(c.get() + 1));
        match &self.kind {
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                // A clipping path that paints (see `clip_paint`) strokes over the clip edge.
                let (clip, _) = split_clipping_path(children)?;
                if clip.strokes_past_clip() { clip.visual(symbols) } else { clip.clip_box(symbols) }
            }
            NodeKind::Intertwine { children } => children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, c.visual(symbols))),
            NodeKind::Layer { .. } | NodeKind::Group { .. } => {
                self.visual_of_measured_members(self.editing_children().iter().map(|c| (c.as_ref(), c.visual(symbols))), symbols)
            }
            NodeKind::Blend { children, spec } => {
                let painted: Vec<Option<Rect>> = children.iter().map(|c| c.visual(symbols)).collect();
                let measure = |n: &Node, visual: bool| if visual { n.visual(symbols) } else { n.geometric(symbols) };
                let uneven = crate::blend::uneven_reach((children, spec), &painted, symbols, Affine::IDENTITY, &measure);
                let b = painted.into_iter().fold(uneven, craft_geom::union_opt);
                let steps = crate::live::blend_step_room(children, symbols);
                let mut o = crate::live::max_outset_turned(children, symbols, spec.turns_steps()) + steps;
                // A key that is a single point takes the strokes of the object it pairs with, so the
                // steps next to it, and those placed on the spine, draw those strokes past it.
                let without_steps = crate::blend::pairs_without_steps(children, spec);
                let b = children.windows(2).enumerate().fold(b, |acc, (i, w)| match w {
                    [x, y] => {
                        let pad = crate::blend::point_pair_pad(x, y, symbols);
                        if pad > 0.0 && without_steps(i) {
                            return acc;
                        }
                        o = o.max(pad);
                        craft_geom::union_opt(acc, crate::blend::point_pair_reach(x, y, symbols))
                    }
                    _ => acc,
                });
                let b = b.map(|b| b.inflate(steps, steps));
                craft_geom::union_opt(b, spec.spine.as_ref().and_then(|s| s.bounds()).map(|r| r.inflate(o, o)))
            }
            NodeKind::Envelope { content, kind, frame, options, .. } => {
                let o = crate::live::max_outset_enveloped(content, symbols);
                let b = match symbols {
                    Some(symbols) => crate::live::envelope_drawn_bounds(content, kind, **frame, *options, symbols),
                    None => self.geometric(None),
                };
                b.map(|b| b.inflate(o, o))
            }
            NodeKind::Repeat(r) if symbols.is_some_and(SymbolBoxes::measures_exact_geometry) => r.bounds_in_frame(symbols?, Affine::IDENTITY, true),
            NodeKind::Repeat(r) => {
                let strokes = crate::live::max_outset_reshaped(r.repeated(), symbols, r.turns_copies(), Reshaping::of(self));
                let o = strokes + r.outlined_letters_past(symbols);
                let b = match symbols {
                    Some(symbols) => crate::live::geometric_with_drawn_envelopes(self, symbols),
                    None => self.geometric(None),
                };
                b.map(|b| b.inflate(o, o))
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.stroked_by(&self.appearance, symbols),
            NodeKind::SymbolInstance { symbol, xf } => {
                let art = symbols.and_then(|s| Some((s, s.art(symbol)?)));
                let repainted = art.and_then(|(s, _)| s.repainted_visual(self, symbol, *xf));
                let rebuilt = art.filter(|_| repainted.is_none()).and_then(|(s, art)| {
                    let scaled = s.art_strokes() && crate::symbol_overrides::scales_art_strokes(self);
                    if scaled { Some(s.stroke_scaled_visual(self, symbol, *xf, art, Affine::IDENTITY)) } else { s.rebuilt_visual(symbol, *xf, art) }
                });
                let b = repainted.or(rebuilt).unwrap_or_else(|| match art {
                    Some((s, art)) if !s.art_strokes() => s.instance_box(self, symbol, art, *xf),
                    // A symbol drawn at other than its natural size goes through its 9-slice guides.
                    Some((s, art)) if moves_only(*xf) && s.document().symbol_slice_map_of(symbol, art.frame, *xf).is_none() => {
                        xf.transform_rect_bbox(art.visual)
                    }
                    Some((s, art)) => {
                        let visual =
                            (!s.geometric_work_limit_hit()).then(|| s.placed_visual(symbol, *xf).or_else(|| s.sliced_visual(symbol, *xf))).flatten();
                        match visual {
                            Some(v) => v.union(s.instance_box(self, symbol, art, *xf)),
                            None => s.placement_bounds_estimate(symbol, art, *xf, Affine::IDENTITY, Some(1.0)),
                        }
                    }
                    None => xf.transform_rect_bbox(SYMBOL_SQUARE),
                });
                let o = self.appearance.outset() + symbols.map_or(0.0, |s| s.scaled_brush_pad(self, symbol, *xf, Default::default));
                let shown = symbols.filter(|_| repainted.is_none()).and_then(|s| s.painted_visual(self, symbol, *xf));
                self.projected(craft_geom::union_opt(Some(b), shown)).map(|b| b.inflate(o, o))
            }
            NodeKind::Text(t) => {
                // Character paint can extend past the glyphs. The type path has its own paint.
                // Projected type draws as outlines in document space, where contour distances
                // keep their length instead of scaling with the type.
                let path_outset = if self.extras().perspective.is_none() { t.type_path_outset() } else { 0.0 };
                let char_outset = if self.projection().is_some() { t.outlined_char_paint_outset() } else { t.char_fill_paint_outset() };
                let inline_outset = symbols.map_or(0.0, |s| s.inline_outset(t));
                let object_outset = self.appearance.outset().max(path_outset).max(char_outset).max(inline_outset);
                let chars = self.char_stroke_outsets();
                self.geometric(symbols).map(|b| b.inflate(object_outset.max(chars.x), object_outset.max(chars.y)))
            }
            // An image is measured by its frame, without its own fills and strokes.
            NodeKind::Image(_) => self.geometric(symbols),
            _ => {
                let o = self.appearance.outset();
                self.geometric(symbols).map(|b| b.inflate(o, o))
            }
        }
    }

    /// Apply an affine transform to the geometry (and gradients) of this node and its descendants.
    /// `scaling` says what else scales by the transform's mean scale (a bool: stroke weights
    /// only, see [`Scaling`]).
    pub fn transform(&mut self, a: Affine, scaling: impl Into<Scaling>) {
        self.transform_with(a, scaling, &mut TransformedMasks::default());
    }

    /// [`Self::transform`] for one object of an edit that transforms several: `masks` is for all of
    /// them, and those that share an opacity mask and take the same transform go on sharing it.
    pub fn transform_with(&mut self, a: Affine, scaling: impl Into<Scaling>, masks: &mut TransformedMasks) {
        let sc = scaling.into();
        if sc.start_corner_axes {
            // Keys that the blends in this node draw turned.
            self.start_corner_axes(Affine::IDENTITY, Some((a, sc.repeater_extent)));
        }
        self.transform_scaled(a, &sc, masks);
    }

    /// Keep the Global Edit grid frame with an affine geometry change.
    pub fn transform_mesh_grid(&mut self, a: Affine) {
        if let Some((id, frame)) = self.extras().mesh_grid {
            let frame = a.with_translation(Vec2::ZERO) * frame;
            self.extras_mut().mesh_grid = (frame.is_finite() && frame.inverse().is_finite()).then_some((id, frame));
        }
    }

    /// The path of the child an Objects on Path group's objects are attached to.
    fn on_path_data(&self) -> Option<&PathData> {
        let r = self.extras().objects_on_path.as_deref()?;
        self.children()?.iter().find(|c| c.id == r.path)?.path_data()
    }

    /// Moves what `a` moves in the node's extras: a dimension's measurement, a flare's center and
    /// end point, the place a generator's art is drawn again at, with what `sc` scales, the axes a
    /// graph's art is drawn along (also when the boxes keep their angles, as in a shear), the box
    /// a path stands for between 9-slice guides, the box and the art that its gradients follow, the
    /// group whose bounds its effects use, the object that a Repeat measures in place of this one, and
    /// the transform an open parametric slice keeps in its object data.
    fn transform_extras(&mut self, a: Affine, sc: &Scaling, masks: &mut TransformedMasks) {
        let Some(e) = self.extras_if_any() else { return };
        if let Some(graph) = &mut e.graph {
            graph.transform_axes(a);
        }
        if let Some(dimension) = &mut e.dimension {
            dimension.transform(a);
        }
        if let Some(flare) = &mut e.flare {
            flare.transform(a);
        }
        if let Some(generated) = &mut e.generated {
            generated.transform(a, sc);
        }
        if let Some(attrs) = &mut e.attrs {
            crate::shape_data::transform(&mut attrs.data, a);
        }
        for b in [&mut e.slicing_box, &mut e.gradient_box].into_iter().flatten() {
            *b = a.transform_rect_bbox(*b);
        }
        if let Some(art) = &mut e.gradient_art {
            Arc::make_mut(art).transform(a, true);
        }
        for whole in [&mut e.measured_as, &mut e.laid_out_as].into_iter().flatten() {
            Arc::make_mut(whole).transform_scaled(a, sc, masks);
        }
    }

    /// Whether this node uses a port frame for its path geometry.
    fn uses_port_frame(&self) -> bool {
        matches!(self.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && matches!(self.live_shape(), None | Some(LiveShape::Path { .. } | LiveShape::Line { .. }))
    }

    fn transform_port_frame(&mut self, a: Affine) {
        let [xx, yx, xy, yy, _, _] = a.as_coeffs();
        if !self.uses_port_frame() || (self.extras().port_frame.is_none() && (xx, yx, xy, yy) == (1.0, 0.0, 0.0, 1.0)) {
            return;
        }
        let frame = self.extras().port_frame.unwrap_or_else(|| self.box_port_frame());
        let [xx, yx, xy, yy, _, _] = (a * frame).as_coeffs();
        let next = Affine::new([xx, yx, xy, yy, 0.0, 0.0]);
        let mut delta = self.extras().port_segment_delta;
        if delta.is_none() && (a.determinant() == 0.0 || !next.inverse().is_finite()) {
            delta = crate::connector::port_segment_delta(self, frame);
        }
        let mut extras = self.extras_mut();
        extras.port_frame = Some(next);
        extras.port_segment_delta = delta;
    }

    /// Give a live shape that `a` turns into a plain path ([`transform_live_path`]) the port frame of the shape,
    /// moved by `a`, so the ports stay on its sides. A transform that flattens the shape leaves no such frame.
    fn keep_live_port_frame(&mut self, a: Affine) {
        let Some(LiveShape::Rectangle { xf, .. } | LiveShape::Ellipse { xf, .. } | LiveShape::Polygon { xf, .. } | LiveShape::Star { xf, .. }) =
            self.live_shape()
        else {
            return;
        };
        let [xx, yx, xy, yy, _, _] = (a * *xf).as_coeffs();
        let next = Affine::new([xx, yx, xy, yy, 0.0, 0.0]);
        if !flattens(next) {
            self.extras_mut().port_frame = Some(next);
        }
    }

    /// Whether the node has a port frame that is, within rounding, the frame of its bounding box. The node has the same
    /// ports without it until its box turns: ports without a frame turn with the box, and a frame holds them.
    pub(crate) fn has_plain_port_frame(&self) -> bool {
        const ROUNDING: f64 = 1e-12;
        self.extras().port_segment_delta.is_none()
            && self.extras().port_frame.is_some_and(|frame| {
                let along_box = self.box_port_frame().as_coeffs();
                frame.as_coeffs().into_iter().zip(along_box).all(|(is, plain)| (is - plain).abs() <= ROUNDING)
            })
    }

    /// Set a plain port frame ([`Self::has_plain_port_frame`]) to the frame of the bounding box without its rounding, so
    /// that a path put back has the ports it had. A transform calls it; code that then sets the box angle calls it again.
    pub fn settle_port_frame(&mut self) {
        let along_box = self.box_port_frame();
        if self.has_plain_port_frame() && self.extras().port_frame != Some(along_box) {
            self.extras_mut().port_frame = Some(along_box);
        }
    }

    /// The frame that a node without a port frame takes its ports from: the axes of its bounding box.
    pub(crate) fn box_port_frame(&self) -> Affine {
        crate::orient::OrientedBox { angle: self.bbox_angle, rect: Rect::ZERO }.to_doc()
    }

    /// Transform blend keys and spine, keeping stored contour winding consistent with reflections.
    /// The source keys and the stored keys of a placed copy go first: they hold the source keys of the
    /// blends inside the live keys, which then take the transformed ones from `placed`.
    fn transform_blend(children: &mut [Arc<Node>], spec: &mut crate::BlendSpec, a: Affine, sc: &Scaling, placed: &mut TransformedMasks) {
        let in_sources = std::mem::replace(&mut placed.in_sources, true);
        for c in spec.plate_source_keys.iter_mut().chain(&mut spec.stored_keys) {
            placed.transform(c, a, sc);
        }
        placed.in_sources = in_sources;
        for c in children.iter_mut() {
            if in_sources {
                placed.transform(c, a, sc);
            } else {
                Arc::make_mut(c).transform_scaled(a, sc, placed);
            }
        }
        if let Some(s) = &mut spec.spine {
            s.transform(a);
        }
        if a.determinant() < 0.0 {
            // A reflection changes both drawn windings without moving their starts.
            for contour in spec.matches.iter_mut().flat_map(|pair| &mut pair.contours) {
                // Keep malformed signs invalid, including i8::MIN.
                contour.winding = contour.winding.map(|signs| signs.map(i8::wrapping_neg));
            }
        }
    }

    /// Scale this node's own strokes and effects under `a` as `sc` says ([`Scaling::stroke_factor`]).
    /// A Grid Repeater that resizes only its boundary keeps the size of its copies, and its own
    /// strokes and effects keep theirs, as an area type frame's do when only the frame resizes.
    fn scale_strokes_and_effects(&mut self, a: Affine, sc: &Scaling) {
        let Some(k) = sc.stroke_factor(a) else { return };
        if matches!(&self.kind, NodeKind::Repeat(spec) if spec.resizes_boundary_alone(a, sc.repeater_extent)) {
            return;
        }
        self.appearance.scale_strokes(k);
        if let Some(f) = sc.effects {
            self.appearance.scale_effects(k, f);
        }
        if sc.symbol_art_strokes {
            self.scale_art_strokes(k);
        }
    }

    /// Transform geometry and paint, including type path paint, with the requested scaling policy.
    /// A graph scales its art and masks whole, the Repeaters in them included.
    /// `placed` has the shared mask art and the plate source keys this transform has reached so far.
    pub(crate) fn transform_scaled(&mut self, a: Affine, sc: &Scaling, placed: &mut TransformedMasks) {
        #[cfg(test)]
        super::NODES_TRANSFORMED.with(|c| c.set(c.get() + 1));
        let whole = sc.with_repeaters_whole();
        let sc = if self.extras().graph.is_some() { &whole } else { sc };
        self.transform_port_frame(a);
        self.transform_extras(a, sc, placed);
        // The path the objects are attached to, before it is transformed.
        let on_path_before = self.on_path_data().cloned();
        // A distorted image's placement nearest its corners, before they are transformed (`None`
        // within when its stored corners are refused, and `None` for anything else).
        let image_before = self.extras().image_quad.is_some().then(|| crate::image_quad::nearest_affine(self));
        if !self.is_layer() && !sc.keep_box_angle {
            self.bbox_angle = crate::orient::transformed_angle(self.bbox_angle, a);
        }
        self.settle_port_frame();
        // Type and symbols in perspective keep looking the same, moved by `a`.
        self.transform_projection(a);
        // Refitting an unplaced gradient only reproduces moves and uniform scales.
        if !keeps_gradient_fit(a) && !(sc.keep_fit_when_flat && flattens(a)) {
            self.pin_gradients();
        }
        let k = Scaling::factor(a);
        self.scale_strokes_and_effects(a, sc);
        // Only through `DerefMut` when there is something to change: the appearance is shared
        // copy-on-write (`Shared`), and a move must not copy what it leaves as it is.
        if self.appearance.drawing_gradients().next().is_some() {
            self.appearance.transform_gradients(a);
        }
        crate::placed_document::move_brush_spaces(self, a, sc);
        if self.appearance.has_svg_filter() {
            self.appearance.transform_svg_filters(a);
        }
        if crate::open_fills::has_part_paths(&self.appearance) {
            crate::open_fills::transform_part_paths(&mut self.appearance, a);
        }
        if sc.patterns {
            crate::pattern::transform_pattern_paints(self, sc.pattern_motion(a));
        }
        if sc.stretch_corners && self.live_shape().is_some_and(|l| l.stretches_corners(a)) {
            self.keep_live_port_frame(a);
        }
        match &mut self.kind {
            NodeKind::Path { path, live, .. } => transform_live_path(path, live, a, sc),
            NodeKind::Layer { children, .. }
            | NodeKind::Group { children, .. }
            | NodeKind::Compound { children, .. }
            | NodeKind::Intertwine { children } => {
                for c in children.iter_mut() {
                    Arc::make_mut(c).transform_scaled(a, sc, placed);
                }
            }
            NodeKind::Text(t) => {
                t.transform_type_path_paint(a, sc);
                t.transform(a);
                // Character strokes scale with the type: undo that when strokes keep their weight.
                if sc.keep_type_strokes
                    && let Some(k) = k.filter(|k| *k > 1e-12)
                {
                    t.scale_char_strokes(1.0 / k);
                }
            }
            NodeKind::Image(im) => im.xf = a * im.xf,
            NodeKind::PlacedDocument(p) => p.xf = a * p.xf,
            NodeKind::SymbolInstance { xf, .. } => *xf = a * *xf,
            NodeKind::Blend { children, spec } => Self::transform_blend(children, spec, a, sc, placed),
            NodeKind::Envelope { content, kind, frame, options, .. } => {
                *options = options.moved(a * **frame, content, **frame);
                for c in content.iter_mut() {
                    Arc::make_mut(c).transform_scaled(a, sc, placed);
                }
                **frame = crate::live::envelope_frame(a * **frame);
                // A move or a stretch along the page leaves the content as upright as it was: axes would only
                // turn it in the turned copies of a Repeat around the envelope.
                if sc.start_corner_axes && crate::live::envelope_frame(a) != Affine::IDENTITY {
                    kind.start_axes(Affine::IDENTITY);
                }
                match &mut **kind {
                    EnvelopeKind::Mesh { points, handles, .. } => {
                        for p in points.iter_mut() {
                            *p = a * *p;
                        }
                        // Handles are offsets: they take the linear part.
                        let [m0, m1, m2, m3, _, _] = a.as_coeffs();
                        let lin = Affine::new([m0, m1, m2, m3, 0.0, 0.0]);
                        for h in handles.iter_mut().flatten() {
                            *h = (lin * h.to_point()).to_vec2();
                        }
                    }
                    EnvelopeKind::TopObject { path, axes, .. } => {
                        *axes = axes.map(|x| x.turned(a));
                        path.transform(a);
                    }
                    EnvelopeKind::Warp { .. } => {}
                }
            }
            NodeKind::Mesh(m) => {
                m.transform(a);
                self.transform_mesh_grid(a);
            }
            NodeKind::Repeat(r) => r.transform_scaled(a, sc, placed),
            // A ruler guide stays where it is when the art around it (its layer) is transformed:
            // the guide commands move it.
            NodeKind::RulerGuide { .. } => {}
        }
        // The frames of the objects attached to a path move with them, and the distances along the
        // path follow the path as it is now (a live shape's path is regenerated).
        let on_path_after = on_path_before.as_ref().and_then(|_| self.on_path_data().cloned());
        if let Some(e) = self.extras_if_any()
            && let Some(on_path) = &mut e.objects_on_path
        {
            on_path.transform(a, on_path_before.as_ref().zip(on_path_after.as_ref()));
        }
        if let Some(m) = self.extras_if_any().and_then(|e| e.mask.as_mut())
            && m.linked
        {
            placed.transform(&mut m.art, a, sc);
        }
        if self.extras().graph.is_some() {
            for c in self.children_mut().into_iter().flatten() {
                crate::pattern::place_design_masks(Arc::make_mut(c), a, sc, placed);
            }
        }
        // The area where an Intertwine member is drawn over the others moves with it, and so do a
        // distorted image's corners.
        if let Some(e) = self.extras_if_any() {
            if let Some(area) = e.intertwine.as_mut() {
                area.transform(a);
            }
            for area in &mut e.intertwine_tiers {
                area.transform(a);
            }
            if let Some(q) = e.image_quad.as_mut() {
                for p in q.iter_mut() {
                    *p = a * *p;
                }
            }
        }
        // Corners that a scale squeezes past what a perspective map can place (or that were
        // refused already) leave the image placed by its transform: for valid corners, the
        // placement that was nearest them, transformed, rather than the rectangle it had before
        // it was distorted.
        if let Some(before) = image_before
            && self.image_quad().is_none()
        {
            if let (Some(near), NodeKind::Image(im)) = (before, &mut self.kind) {
                im.xf = a * near;
            }
            self.extras_mut().image_quad = None;
        }
    }

    /// Visit this node and all descendants depth first (paint order).
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Node)) {
        f(self);
        if let Some(ch) = self.children() {
            for c in ch {
                c.walk(f);
            }
        }
    }

    /// Visit source art, excluding the boundary of every nested Repeater.
    pub fn walk_art<'a>(&'a self, f: &mut impl FnMut(&'a Node)) {
        f(self);
        let children = match &self.kind {
            NodeKind::Repeat(r) => r.repeated(),
            _ => self.children().map_or(&[][..], |c| c.as_slice()),
        };
        for child in children {
            child.walk_art(f);
        }
    }

    /// [`Self::walk`] that ends at the first node for which `f` returns [`std::ops::ControlFlow::Break`]: no
    /// node after it is visited, and the break is returned.
    pub fn try_walk<'a, B>(&'a self, f: &mut impl FnMut(&'a Node) -> std::ops::ControlFlow<B>) -> std::ops::ControlFlow<B> {
        f(self)?;
        if let Some(ch) = self.children() {
            for c in ch {
                c.try_walk(f)?;
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Count of nodes in this subtree, ruler guides left out.
    pub fn count(&self) -> usize {
        let mut n = 0;
        self.walk(&mut |c| n += usize::from(!c.is_ruler_guide()));
        n
    }

    /// [`Self::count`], with the art of the opacity masks in the subtree (and theirs): what copying
    /// and transforming the subtree makes, as [`Self::walk`] doesn't go into masks. The art of a mask
    /// counts for each object that has the mask, and is walked once. At most [`usize::MAX`].
    pub fn count_with_masks(&self) -> usize {
        fn count(art: &Node, masks: &mut HashMap<*const Node, usize>) -> usize {
            let mut total = 0usize;
            art.walk(&mut |node| {
                total = total.saturating_add(usize::from(!node.is_ruler_guide()));
                if let Some(mask) = &node.extras().mask {
                    let key = Arc::as_ptr(&mask.art);
                    let nodes = if let Some(&nodes) = masks.get(&key) {
                        nodes
                    } else {
                        let nodes = count(&mask.art, masks);
                        masks.insert(key, nodes);
                        nodes
                    };
                    total = total.saturating_add(nodes);
                }
            });
            total
        }

        count(self, &mut HashMap::new())
    }

    /// Fix this node's unplaced gradients to their fit on its current bounds (before a transform
    /// or warp that refitting wouldn't reproduce). Type and symbol instances in perspective fit
    /// them to their flat bounds, as their art is drawn flat and then projected. Descendants pin
    /// their own when transformed.
    pub fn pin_gradients(&mut self) {
        if self.appearance.drawing_gradients().any(|g| !g.is_placed())
            && let Some(b) = self.flat_geometric_bounds()
        {
            self.appearance.pin_gradients(b);
        }
    }

    /// [`Node::geometric_bounds`], with type and symbol instances measured flat, before any
    /// projection they are drawn through.
    pub(crate) fn flat_geometric_bounds(&self) -> Option<Rect> {
        match &self.kind {
            NodeKind::Text(t) => t.bounds(),
            NodeKind::SymbolInstance { xf, .. } => Some(xf.transform_rect_bbox(SYMBOL_SQUARE)),
            _ => self.geometric_bounds(),
        }
    }

    /// The paint behind the Fill (or Stroke) proxy, the map from its space to the document and
    /// the box (in that space) an unplaced gradient fits. `item` (the Appearance panel's active
    /// item) stands in for the topmost fill or stroke when it is of the proxy's kind. Otherwise
    /// type objects use the first nonempty run (or their insertion style if empty) in text space,
    /// fitted to the layout bounds. Everything else paints its fill or stroke in the document,
    /// fitted to the geometric bounds. Strokes fit the box grown by half their weight. A colorized
    /// image shows its colorize paint as its fill.
    pub fn proxy_paint(&self, stroke: bool, item: Option<usize>) -> Option<(&vectorcraft_color::Paint, Affine, Rect)> {
        let item = self.appearance.item_of_kind(item, !stroke);
        if item.is_none()
            && !stroke
            && let Some(c) = self.extras().colorize.as_deref()
        {
            return Some((c, Affine::IDENTITY, self.geometric_bounds().unwrap_or(Rect::ZERO)));
        }
        if item.is_none()
            && let NodeKind::Text(t) = &self.kind
        {
            let st = t.proxy_style()?;
            let b = t.local_bounds();
            return Some(if stroke { (&st.stroke, t.xf, crate::appearance::stroke_paint_bounds(b, st.stroke_width)) } else { (&st.fill, t.xf, b) });
        }
        // An object without bounds (an empty path) still shows its paints, fitted to an empty box.
        let b = self.geometric_bounds().unwrap_or(Rect::ZERO);
        if stroke {
            self.appearance.stroke_at(item).map(|s| (&s.paint, Affine::IDENTITY, s.paint_bounds(b)))
        } else {
            self.appearance.fill_at(item).map(|f| (&f.paint, Affine::IDENTITY, b))
        }
    }

    /// The paint behind the Fill (or Stroke) proxy, the one [`Node::proxy_paint`] gives, without its
    /// map and box: the object is not measured, so a long path costs no more than a short one.
    pub fn proxy_paint_only(&self, stroke: bool, item: Option<usize>) -> Option<&vectorcraft_color::Paint> {
        let item = self.appearance.item_of_kind(item, !stroke);
        if item.is_none()
            && !stroke
            && let Some(c) = self.extras().colorize.as_deref()
        {
            return Some(c);
        }
        if item.is_none()
            && let NodeKind::Text(t) = &self.kind
        {
            let st = t.proxy_style()?;
            return Some(if stroke { &st.stroke } else { &st.fill });
        }
        if stroke { self.appearance.stroke_at(item).map(|s| &s.paint) } else { self.appearance.fill_at(item).map(|f| &f.paint) }
    }

    /// The gradient behind the Fill (or Stroke) proxy and its placement in document coordinates
    /// (see [`Node::proxy_paint`]): what the gradient annotator shows and edits.
    pub fn proxy_gradient(&self, stroke: bool, item: Option<usize>) -> Option<(&vectorcraft_color::GradientPaint, vectorcraft_color::GradientGeom)> {
        let (paint, to_doc, b) = self.proxy_paint(stroke, item)?;
        let vectorcraft_color::Paint::Gradient(g) = paint else { return None };
        let mut geom = g.resolve(b);
        if to_doc != Affine::IDENTITY {
            geom.transform(to_doc, g.gradient.kind);
        }
        Some((g, geom))
    }

    /// The freeform gradient behind the Fill (or Stroke) proxy, its points in document coordinates
    /// (the automatic ones while unplaced), and the length its spreads are fractions of there
    /// (see [`Node::proxy_paint`]): what the Gradient tool's freeform annotator shows and edits.
    pub fn proxy_freeform(&self, stroke: bool, item: Option<usize>) -> Option<(vectorcraft_color::Freeform, f64)> {
        let (paint, to_doc, b) = self.proxy_paint(stroke, item)?;
        let vectorcraft_color::Paint::Gradient(g) = paint else { return None };
        if g.gradient.kind != vectorcraft_color::GradientKind::Freeform {
            return None;
        }
        let mut f = g.freeform_on(b).into_owned();
        let mut scale = vectorcraft_color::freeform::spread_scale(b);
        if to_doc != Affine::IDENTITY {
            f.transform(to_doc);
            scale *= to_doc.determinant().abs().sqrt();
        }
        Some((f, scale))
    }
}

impl Node {
    /// Whether the children of this group or layer knock each other out, inside a group (or page)
    /// where that is `enclosing`.
    pub fn knocks_out(&self, enclosing: bool) -> bool {
        matches!(self.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && self.knockout.resolve(enclosing)
    }

    /// Whether the objects in this node knock each other out, inside a group (or page) where that
    /// is `enclosing`: as [`Self::knocks_out`] for a group or layer, and by the same rule for the
    /// steps of a blend. Those of any other object never do
    /// ([`crate::live::draws_as_one_element`]).
    pub fn members_knock_out(&self, enclosing: bool) -> bool {
        self.knocks_out(enclosing) || (matches!(self.kind, NodeKind::Blend { .. }) && self.knockout.resolve(enclosing))
    }

    /// A plain group or layer that is neutral to knockout and has no transparency or appearance
    /// of its own: inside a knockout group its children composite as the group's own children.
    pub fn passes_knockout_through(&self) -> bool {
        matches!(self.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { template: false, clip: false, .. })
            && self.has_default_transparency()
            && self.appearance.items.is_empty()
            && self.appearance.effects.is_empty()
    }

    /// The visible elements of a knockout group made of `children` (bottom first): neutral plain
    /// groups ([`Self::passes_knockout_through`]) contribute their children instead of themselves.
    pub fn knockout_elements(children: &[Arc<Node>]) -> Vec<&Arc<Node>> {
        fn push<'a>(children: &'a [Arc<Node>], out: &mut Vec<&'a Arc<Node>>) {
            for c in children.iter().filter(|c| c.visible && !c.is_ruler_guide()) {
                match c.children() {
                    Some(ch) if c.passes_knockout_through() => push(ch, out),
                    _ => out.push(c),
                }
            }
        }
        let mut out = Vec::with_capacity(children.len());
        push(children, &mut out);
        out
    }

    /// As a piece of a mesh-warped image ([`crate::NodeExtras::warp_piece`]), the art whose area is its
    /// knockout shape at full coverage: the art of its opacity mask (on and not inverted), or the
    /// clipping path of its clip group. `None` for other objects, whose knockout shape is what they
    /// paint.
    pub fn knockout_outline(&self) -> Option<&Arc<Node>> {
        let e = self.extras();
        if !e.warp_piece {
            return None;
        }
        if let Some(m) = e.mask.as_deref() {
            return (!m.disabled && !m.invert).then_some(&m.art);
        }
        match &self.kind {
            NodeKind::Group { clip: true, .. } => self.clipping_path(),
            _ => None,
        }
    }

    /// The outline ([`Self::knockout_outline`]) whose whole area this piece of a mesh-warped image knocks
    /// out as an element of a knockout group. `None` when its opacity and mask define its knockout shape
    /// ([`Self::knockout_shape`]): it then knocks out by its own alpha, as other objects do.
    pub fn knocked_out_outline(&self) -> Option<&Arc<Node>> {
        self.knockout_outline().filter(|_| !self.knockout_shape)
    }

    /// The image a piece of a mesh-warped image draws ([`Self::knockout_outline`]): the piece itself
    /// when an opacity mask cuts it, else the image its clip group clips, below or above its
    /// clipping path ([`split_clipping_path`]). `None` for other objects.
    pub fn warp_piece_image(&self) -> Option<&Node> {
        if !self.extras().warp_piece {
            return None;
        }
        match &self.kind {
            NodeKind::Image(_) => Some(self),
            NodeKind::Group { children, clip: true } => split_clipping_path(children)
                .and_then(|(_, mut clipped)| clipped.next())
                .map(|c| &**c)
                .filter(|c| matches!(c.kind, NodeKind::Image(_))),
            _ => None,
        }
    }

    /// Whether this is a clip group or a layer with a clipping mask: its clipping path
    /// ([`Self::clipping_path_index`]) clips the rest.
    /// A layer whose first child is a ruler guide holds no art, so a guide never clips it.
    pub fn clips(&self) -> bool {
        match &self.kind {
            NodeKind::Group { clip, .. } => *clip,
            NodeKind::Layer { clip, children, .. } => *clip && children.first().is_none_or(|c| !c.is_ruler_guide()),
            _ => false,
        }
    }

    /// Whether this object is marked as the clipping path of the clip group or clipping layer that
    /// holds it. A path keeps the mark in its kind, where files write it; other objects (compound
    /// paths, type, a group of the pieces a clipping path's effects draw) keep it in their extras,
    /// which files don't write. A path made from another object may carry the mark in either.
    pub fn is_clipping_path(&self) -> bool {
        matches!(self.kind, NodeKind::Path { clipping: true, .. }) || self.extras().clipping
    }

    /// Can an effect in the list `item` names (a fill's or stroke's, or the object's own for `None`)
    /// have [`ON_ART`](crate::appearance::ON_ART) on? Those of a whole path or compound path can, and
    /// a guide's or clipping path's can't.
    pub fn accepts_on_art(&self, item: Option<usize>) -> bool {
        item.is_none() && !self.is_clipping_path() && matches!(self.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
    }

    /// Mark this object as a clipping path, or take the mark off ([`Self::is_clipping_path`]).
    pub fn set_clipping_path(&mut self, on: bool) {
        let in_kind = if let NodeKind::Path { clipping, .. } = &mut self.kind {
            *clipping = on;
            true
        } else {
            false
        };
        let in_extras = on && !in_kind;
        if self.extras().clipping != in_extras {
            self.extras_mut().clipping = in_extras;
        }
    }

    /// The index among its children of this clip group's or clipping layer's clipping path: its
    /// first marked child ([`Self::is_clipping_path`]), else its first (bottom-most) child, as a
    /// clip group built in code or read from a file without marks has it. None when it doesn't
    /// clip or holds nothing.
    pub fn clipping_path_index(&self) -> Option<usize> {
        if !self.clips() {
            return None;
        }
        clipping_path_in(self.children()?)
    }

    /// [`Self::clipping_path_index`] when that clipping path only clips: it paints no fill or stroke
    /// ([`Self::paints_as_clip`]), so the inline graphics of its type do not draw.
    pub fn unpainted_clip_index(&self) -> Option<usize> {
        let at = self.clipping_path_index()?;
        (!self.children()?.get(at)?.paints_as_clip()).then_some(at)
    }

    /// This clip group's or clipping layer's clipping path ([`Self::clipping_path_index`]).
    pub fn clipping_path(&self) -> Option<&Arc<Node>> {
        self.children()?.get(self.clipping_path_index()?)
    }

    /// Whether its child `child` is this object's clipping path ([`Self::clipping_path`]), by id. It
    /// looks through the children only for a child that can be one: the first or a marked one.
    pub fn clips_by(&self, child: &Node) -> bool {
        let is_first = || self.children().and_then(|c| c.first()).is_some_and(|c| c.id == child.id);
        (child.is_clipping_path() || is_first()) && self.clipping_path().is_some_and(|c| c.id == child.id)
    }

    /// This object's children, bottom to top, with its clipping path ([`Self::clipping_path`]) below
    /// the members it clips, wherever it lies among them.
    pub fn children_over_clipping_path(&self) -> impl Iterator<Item = &Arc<Node>> {
        let at = self.clipping_path_index();
        let members = self.children().into_iter().flatten().enumerate();
        self.clipping_path().into_iter().chain(members.filter(move |(i, _)| Some(*i) != at).map(|(_, c)| c))
    }

    /// Where the ruler guides at the end of `children` (a layer's) begin: the index past the last
    /// child that is not one. Art goes below this index and ruler guides at or above it.
    pub fn guide_run_start(children: &[Arc<Node>]) -> usize {
        children.iter().rposition(|c| !c.is_ruler_guide()).map_or(0, |i| i + 1)
    }

    /// Remove the ruler guides of this layer and of its sublayers. Other nodes hold none. Only
    /// layers that hold one are copied.
    pub fn strip_ruler_guides(&mut self) {
        if let Some(held) = held_guides(self, &Self::is_ruler_guide) {
            strip_held(self, held);
        }
    }

    /// Call `f` on the position (along the axis it crosses) of each ruler guide of this layer and
    /// of its sublayers, with whether the guide is vertical (an angled guide's position is its
    /// distance from the origin, [`crate::Guide::angle`]). Only layers that hold one are copied.
    pub fn map_ruler_guide_positions(&mut self, f: &mut impl FnMut(bool, &mut f64)) {
        if let Some(held) = held_guides(self, &Self::is_ruler_guide) {
            map_held(self, held, &mut |vertical, pos, _| f(*vertical, pos));
        }
    }

    /// Whether this layer or one of its sublayers holds a ruler guide.
    pub fn holds_ruler_guides(&self) -> bool {
        self.is_layer() && self.children().is_some_and(|ch| ch.iter().any(|c| c.is_ruler_guide() || c.holds_ruler_guides()))
    }

    /// The index that an insert into `children` at `index` uses for `node`: art stays below the
    /// layer's ruler guides and a ruler guide goes among them.
    pub fn insert_index(children: &[Arc<Node>], index: usize, node: &Node) -> usize {
        let start = Self::guide_run_start(children);
        let i = index.min(children.len());
        if node.is_ruler_guide() { i.max(start) } else { i.min(start) }
    }

    /// Make this group or layer clip its children by its clipping path ([`Self::clipping_path_index`]),
    /// or stop it.
    pub fn set_clips(&mut self, on: bool) {
        if let NodeKind::Group { clip, .. } | NodeKind::Layer { clip, .. } = &mut self.kind {
            *clip = on;
            self.drop_marks_of_other_kinds();
        }
    }

    /// Gives the object `look` in place of its whole appearance. The raster effects of the new look run around
    /// each copy or all of them as its own effects say ([`crate::NodeExtras::copies_together`]).
    pub fn replace_look(&mut self, look: impl Into<crate::Shared<Appearance>>) {
        self.appearance = look.into();
        if self.extras().copies_together {
            self.extras_mut().copies_together = false;
        }
    }

    /// The separated clipping paint this group or layer excludes from its effect bounds.
    pub fn clip_paint_bounds(&self) -> Option<&crate::ClipPaintBounds> {
        if !matches!(self.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) {
            return None;
        }
        let bounds = self.extras().clip_paint_bounds.as_deref()?;
        self.children()?.iter().any(|child| child.id == bounds.clip && child.clips()).then_some(bounds)
    }

    /// Clear the marks that only another kind of node holds: [`crate::NodeExtras::clip_intersect`]
    /// off a node that is not a plain group, [`crate::NodeExtras::clip_wrapper`] and
    /// [`crate::NodeExtras::raised_copy`] off one that is not a clip group,
    /// [`crate::NodeExtras::clip_paint_bounds`] off a node that has no matching direct clipping child,
    /// [`crate::NodeExtras::image_quad`] and [`crate::NodeExtras::embedded_profile`] off one that is
    /// not an image, [`crate::NodeExtras::instance_art`] off one that is not a group,
    /// [`crate::NodeExtras::placed_around`] off one that is not a placed document, and
    /// [`crate::NodeExtras::art_stroke_scale`] off one that is not a symbol instance. The native reader clears the same marks by kind, and also
    /// checks an image's corners against its pixels. Call it after changing a node's kind in place.
    pub fn drop_marks_of_other_kinds(&mut self) {
        let plain_group = matches!(self.kind, NodeKind::Group { clip: false, .. });
        let clip_group = matches!(self.kind, NodeKind::Group { clip: true, .. });
        let image = matches!(self.kind, NodeKind::Image(_));
        let instance = matches!(self.kind, NodeKind::SymbolInstance { .. });
        let placed = matches!(self.kind, NodeKind::PlacedDocument(_));
        let e = self.extras();
        let valid_clip_bounds = self.clip_paint_bounds().is_some();
        let stray = (e.clip_intersect && !plain_group)
            || ((e.clip_wrapper || e.raised_copy) && !clip_group)
            || (e.clip_paint_bounds.is_some() && !valid_clip_bounds)
            || (!image && (e.image_quad.is_some() || e.embedded_profile))
            || (e.instance_art && !(plain_group || clip_group))
            || (!placed && e.placed_around.is_some())
            || (!instance && e.art_stroke_scale.is_some());
        if stray {
            let mut e = self.extras_mut();
            e.clip_intersect &= plain_group;
            e.clip_wrapper &= clip_group;
            e.raised_copy &= clip_group;
            e.instance_art &= plain_group || clip_group;
            if !valid_clip_bounds {
                e.clip_paint_bounds = None;
            }
            if !image {
                e.image_quad = None;
                e.embedded_profile = false;
            }
            if !placed {
                e.placed_around = None;
            }
            if !instance {
                e.art_stroke_scale = None;
            }
        }
    }

    /// Whether blending inside this object reaches the art below it unless the object isolates
    /// it: a blend mode other than Normal on a child (or, in a leaf, on a fill or stroke that has
    /// a paint), directly or through children that don't isolate their own blending, or on a fill or
    /// stroke with which a group or layer paints the shapes of its members. The art that
    /// symbol instances, inline graphics, placed documents and brushed strokes show is left out
    /// ([`Self::shows_named_art`]): [`Self::blends_through_in`] counts it.
    pub fn blends_through(&self) -> bool {
        self.blends_through_with(&mut |c| c.blends_through())
    }

    /// [`Self::blends_through`] in the document of `symbols`, where an instance and an inline graphic
    /// blend as their symbols' art does, a placed document as the art of its file and a brushed
    /// stroke as its brush's art ([`SymbolBoxes::shown_art_blends`]).
    pub fn blends_through_in(&self, symbols: &SymbolBoxes) -> bool {
        self.blends_through_with(&mut |c| c.blends_through_in(symbols)) || symbols.shown_art_blends(self)
    }

    /// [`Self::blends_through`], with `inner` answering it for the children (e.g. from a cache).
    pub fn blends_through_with(&self, inner: &mut dyn FnMut(&Arc<Node>) -> bool) -> bool {
        if self.type_path_shape().is_some_and(|shape| shape.blends_through()) {
            return true;
        }
        match self.children() {
            Some(ch) if !matches!(self.kind, NodeKind::Compound { .. }) => self.own_paint_blends() || Self::children_blend(ch, inner),
            _ => self.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none() && i.blend() != BlendMode::Normal),
        }
    }

    /// Whether this is a group or layer with a fill or stroke that draws in a blend mode other than Normal.
    /// Other containers do not draw their own fills and strokes. One that holds no shape to paint does not count
    /// ([`Self::painted_member_shapes`]).
    fn own_paint_blends(&self) -> bool {
        self.paints_member_shapes() && self.appearance.blends_on_members() && self.painted_member_shapes() > 0
    }

    /// The most shapes that a fill or stroke of this group or layer can paint, up to 2: 0 for one that holds only
    /// symbol instances and images, 1 for a single path. Anything that can make more shapes counts as 2: an
    /// effect, a clipping path, type, live objects and the fills and strokes of groups in it.
    pub(crate) fn painted_member_shapes(&self) -> usize {
        fn remade(n: &Node) -> bool {
            let look = &n.appearance;
            n.clips() || n.is_compound_shape() || !look.effects.is_empty() || look.items.iter().any(|i| !i.effects().is_empty())
        }
        fn shapes(n: &Node) -> usize {
            match &n.kind {
                _ if !n.visible => 0,
                _ if remade(n) => 2,
                NodeKind::Path { guide, .. } => usize::from(!guide),
                NodeKind::Compound { .. } => 1,
                NodeKind::SymbolInstance { .. } | NodeKind::Image(_) => 0,
                NodeKind::Group { .. } | NodeKind::Layer { .. } if n.appearance.items.is_empty() => members(n),
                _ => 2,
            }
        }
        fn members(n: &Node) -> usize {
            let mut found = 0;
            for c in n.children().into_iter().flatten() {
                found += shapes(c);
                if found > 1 {
                    return 2;
                }
            }
            found
        }
        if remade(self) { 2 } else { members(self) }
    }

    /// Whether the members of this group or layer give its fills and strokes a shape to paint. The visible ones
    /// do, at any depth of the groups in it, and for one that clips its clipping path, shown or hidden. Effects, and the
    /// fills and strokes of groups in it, give no shape of their own. Paths and compound paths without points, type of
    /// spaces and zero-width format controls alone that draws no underline, strikethrough, ruby or list marker, images,
    /// symbol instances and guides give none, but an instance in a compound shape does, and so does an image in a
    /// clipping path. Underlines and strikethroughs give none in a clipping path, in vertical type and in type on a path.
    /// An envelope, a Repeat, a blend and an Intertwine group give the shapes of the visible art in them, and the steps
    /// that a blend makes between two keys those of hidden art and guides in the two keys too. Images, symbol instances
    /// and clip groups count in these live objects as they do outside them. Outside a clipping path, the painted frame or
    /// path of type in such a live object is a shape as well. A clipped Repeater with art to copy gives its boundary, and
    /// an Intertwine group its raised areas.
    pub fn has_member_shapes(&self) -> bool {
        /// Whether type `n` in a live object gives a shape by what it draws: its characters, underlines and
        /// strikethroughs, or its painted frame or path. Crop Marks alone do not paint the frame.
        fn live_type_draws(n: &Node, text: &crate::TextObject) -> bool {
            let _frames = crate::marks::MarkedFramesLeftOut::enter();
            crate::blend::has_letter_shapes(text, true) || n.type_path_shape().is_some()
        }
        /// What the objects at a place are for.
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Role {
            /// The members of a group: images and symbol instances give no shape.
            Member,
            /// The members of a compound shape: symbol instances give a shape.
            CompoundMember,
            /// A clipping path: images give a shape, symbol instances give none, and type counts by its glyphs alone.
            ClippingPath,
        }
        /// Where an object is.
        #[derive(Clone, Copy)]
        struct Place {
            role: Role,
            /// In a live object, where type counts by all that it draws.
            live: bool,
            /// In the steps of a blend, which draw hidden objects and guides.
            steps: bool,
        }
        /// Whether `n` has a box that a Repeater can copy, also when it is hidden or a guide. Type has one even when it
        /// holds only spaces, and a clip group has that of the objects that its clipping path clips by.
        fn has_box(n: &Node) -> bool {
            match &n.kind {
                NodeKind::Path { path, .. } => !path.is_empty(),
                NodeKind::Group { .. } | NodeKind::Layer { .. } if n.clips() => {
                    n.clipping_path().is_some_and(|clip| clip.clip_objects().into_iter().any(|c| has_box(c)))
                }
                NodeKind::Group { .. }
                | NodeKind::Layer { .. }
                | NodeKind::Compound { .. }
                | NodeKind::Blend { .. }
                | NodeKind::Envelope { .. }
                | NodeKind::Repeat(_) => n.children().into_iter().flatten().any(|c| has_box(c)),
                _ => true,
            }
        }
        /// Whether the steps that `keys` blended with `spec` make give a shape at the place `at`: where there are steps
        /// between two keys and one of the two gives one, shown or hidden.
        fn steps_give(keys: &[Arc<Node>], spec: &crate::BlendSpec, at: Place) -> bool {
            let given: Vec<bool> = keys.iter().map(|key| gives(key, at)).collect();
            // Counting the steps measures the keys.
            given.contains(&true)
                && crate::blend::blend_steps(keys, spec).iter().zip(given.windows(2)).any(|(steps, pair)| *steps > 0 && pair.contains(&true))
        }
        /// Whether `n` gives a shape at the place `at`. Its own visibility does not count.
        fn gives(n: &Node, at: Place) -> bool {
            let inside = Place { live: true, steps: false, ..at };
            let shown = |nodes: &[Arc<Node>]| nodes.iter().any(|c| c.visible && gives(c, inside));
            match &n.kind {
                NodeKind::Path { path, guide, .. } => (at.steps || !*guide) && !path.is_empty(),
                NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).any(|path| !path.is_empty()),
                NodeKind::Text(text) if at.role == Role::ClippingPath => crate::blend::has_letter_shapes(text, false),
                NodeKind::Text(text) if at.live => live_type_draws(n, text),
                NodeKind::Text(text) => crate::blend::has_letter_shapes(text, true),
                NodeKind::Image(_) => at.role == Role::ClippingPath,
                NodeKind::SymbolInstance { .. } => at.role == Role::CompoundMember,
                NodeKind::Group { .. } | NodeKind::Layer { .. } => members(n, at),
                NodeKind::Blend { children, spec } if children.len() > 1 => {
                    let in_steps = Place { steps: true, ..inside };
                    // The steps of a blend around this one draw its hidden keys too.
                    if at.steps { children.iter().any(|c| gives(c, in_steps)) } else { shown(children) || steps_give(children, spec, in_steps) }
                }
                NodeKind::Blend { children, .. } | NodeKind::Envelope { content: children, .. } => shown(children),
                NodeKind::Intertwine { children } => {
                    shown(children) || children.iter().any(|c| c.visible && crate::intertwine::tier_areas(c).next().is_some())
                }
                // A clipped Repeater clips to its boundary when it has art to copy.
                NodeKind::Repeat(r) => shown(r.repeated()) || (r.clip_bounds().is_some() && r.repeated().iter().any(|c| has_box(c))),
                _ => n.has_clip_shapes(),
            }
        }
        /// Whether the members of group or layer `n` at the place `at` give a shape.
        fn members(n: &Node, at: Place) -> bool {
            if n.clips() {
                return n.clipping_path().is_some_and(|clip| gives(clip, Place { role: Role::ClippingPath, ..at }));
            }
            let at = if n.is_compound_shape() && at.role == Role::Member { Place { role: Role::CompoundMember, ..at } } else { at };
            if !at.steps {
                return n.clip_members().any(|c| gives(c, at));
            }
            // No step draws the art that a group keeps to be made again.
            let kept = usize::from(crate::blend::keeps_source(n));
            n.children().into_iter().flatten().skip(kept).any(|c| gives(c, at))
        }
        members(self, Place { role: Role::Member, live: false, steps: false })
    }

    /// Whether the fills and strokes of this object paint the shapes of its members: those of a group or layer do.
    pub(crate) fn paints_member_shapes(&self) -> bool {
        matches!(self.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
    }

    /// [`Self::blends_through`] of a group made of `children` (`inner` answers it for each child).
    pub fn children_blend(children: &[Arc<Node>], inner: &mut dyn FnMut(&Arc<Node>) -> bool) -> bool {
        children.iter().any(|c| c.visible && (c.blend != BlendMode::Normal || (!c.isolate && inner(c))))
    }
}

/// The box that `a` and `b` share, without an area where they only touch. None when they lie apart.
pub(crate) fn shared_box(a: Rect, b: Rect) -> Option<Rect> {
    let shared = Rect::new(a.x0.max(b.x0), a.y0.max(b.y0), a.x1.min(b.x1), a.y1.min(b.y1));
    (shared.x0 <= shared.x1 && shared.y0 <= shared.y1).then_some(shared)
}

/// The index of the clipping path among `children`, the members of a clip group or clipping layer:
/// the first marked member ([`Node::is_clipping_path`]), else the first (bottom-most) member, as a
/// clip group built in code or read from a file without marks has it. None when there are none.
pub fn clipping_path_in(children: &[Arc<Node>]) -> Option<usize> {
    if children.is_empty() {
        return None;
    }
    Some(children.iter().position(|c| c.is_clipping_path()).unwrap_or(0))
}

/// The members a clipping path clips, bottom to top ([`split_clipping_path`]).
pub type Clipped<'a> = std::iter::Chain<std::slice::Iter<'a, Arc<Node>>, std::slice::Iter<'a, Arc<Node>>>;

/// The clipping path among `children`, the members of a clip group or clipping layer
/// ([`clipping_path_in`]), and the members it clips, bottom to top. None when there are none.
pub fn split_clipping_path(children: &[Arc<Node>]) -> Option<(&Arc<Node>, Clipped<'_>)> {
    let (below, from) = children.split_at(clipping_path_in(children)?);
    let (clip, above) = from.split_first()?;
    Some((clip, below.iter().chain(above)))
}

/// The ruler guides a layer holds: its children that are one, by index in order (each with
/// nothing inside), and its sublayers holding one (with what they hold).
#[derive(Debug, Default)]
pub(crate) struct HeldGuides(Vec<(usize, HeldGuides)>);

/// The ruler guides, by `is_guide`, that `n` holds if it is a layer, or `None` when it holds
/// none. `is_guide` looks at each child of `n` and of its sublayers once.
pub(crate) fn held_guides(n: &Node, is_guide: &impl Fn(&Node) -> bool) -> Option<HeldGuides> {
    if !n.is_layer() {
        return None;
    }
    let held: Vec<_> = n
        .children()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, c)| if is_guide(c) { Some((i, HeldGuides::default())) } else { held_guides(c, is_guide).map(|h| (i, h)) })
        .collect();
    (!held.is_empty()).then_some(HeldGuides(held))
}

/// Remove the ruler guides of `layer` and of its sublayers that [`held_guides`] found (`held`).
/// Only the sublayers holding one are copied, and only those are visited.
pub(crate) fn strip_held(layer: &mut Node, held: HeldGuides) {
    let Some(ch) = layer.children_mut() else { return };
    let mut held = held.0.into_iter().peekable();
    let mut next = 0;
    ch.retain_mut(|c| {
        let at = next;
        next += 1;
        let Some((_, inner)) = held.next_if(|(i, _)| *i == at) else { return true };
        // A sublayer holds something; a ruler guide has nothing inside.
        if inner.0.is_empty() {
            return false;
        }
        strip_held(Arc::make_mut(c), inner);
        true
    });
}

/// Call `f` (whether it is vertical, its position, its angle) on each ruler guide of `layer` and
/// of its sublayers that [`held_guides`] found (`held`), in the order they lie in. Only the
/// sublayers holding one, and the guides, are copied, and only those sublayers are visited.
pub(crate) fn map_held(layer: &mut Node, held: HeldGuides, f: &mut impl FnMut(&mut bool, &mut f64, &mut f64)) {
    let Some(ch) = layer.children_mut() else { return };
    for (i, inner) in held.0 {
        let Some(c) = ch.get_mut(i) else { continue };
        if !inner.0.is_empty() {
            map_held(Arc::make_mut(c), inner, f);
        } else if let NodeKind::RulerGuide { vertical, pos, angle, .. } = &mut Arc::make_mut(c).kind {
            f(vertical, pos, angle);
        }
    }
}

impl Node {
    /// The Appearance panel's row for what this object's own fills and strokes paint around:
    /// "Contents" for a group or layer (its members) and for an image (its pixels), "Characters"
    /// for type; `None` for objects whose fills and strokes paint their own geometry.
    pub fn contents_label(&self) -> Option<&'static str> {
        match self.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Image(_) => Some("Contents"),
            NodeKind::Text(_) => Some("Characters"),
            _ => None,
        }
    }
}

impl Node {
    /// Whether this object shows any transparency, itself or anything inside it: object, fill or
    /// stroke opacity below 100%, a blend mode, an opacity mask, effects, transparent gradient
    /// stops (characters' fills and strokes included) or a colorized image that is not opaque
    /// ([`Self::colorize_opaque`]). Hidden objects show none, and neither do the paths of a compound
    /// path, which give it their outlines alone ([`Self::stroke_path`]).
    pub fn shows_transparency(&self) -> bool {
        self.shows_transparency_with(&|_| true)
    }

    /// [`Self::shows_transparency`], counting a colorized image by itself only when `colorize`
    /// accepts it, for files that write some colorized images in their colorize paint (EPS).
    pub fn shows_transparency_with(&self, colorize: &dyn Fn(&Node) -> bool) -> bool {
        let drawn = self.children().filter(|_| !matches!(self.kind, NodeKind::Compound { .. }));
        self.visible && (self.own_transparency(colorize) || drawn.is_some_and(|ch| ch.iter().any(|c| c.shows_transparency_with(colorize))))
    }

    /// [`Self::shows_transparency`] of the object alone, what it holds left out.
    pub fn shows_own_transparency(&self) -> bool {
        self.visible && self.own_transparency(&|_| true)
    }

    /// The object's own transparency, as [`Self::shows_transparency_with`] counts it.
    fn own_transparency(&self, colorize: &dyn Fn(&Node) -> bool) -> bool {
        let see_through = crate::coverage::paint_shows_below;
        let effects = |fx: &[crate::Effect]| fx.iter().any(|e| e.visible);
        self.opacity < 1.0
            || self.type_path_shape().is_some_and(|shape| shape.shows_transparency_with(colorize))
            || self.blend != BlendMode::Normal
            || self.extras().mask.as_ref().is_some_and(|m| !m.disabled)
            || matches!(&self.kind, NodeKind::Mesh(m) if m.points.iter().any(|p| p.opacity < 1.0))
            || (matches!(self.kind, NodeKind::Image(_)) && self.extras().colorize.is_some() && !self.colorize_opaque() && colorize(self))
            || effects(&self.appearance.effects)
            || self
                .appearance
                .items
                .iter()
                .any(|i| {
                    i.visible()
                        && ((!i.paint().is_none() && (i.opacity() < 1.0 || i.blend() != BlendMode::Normal || see_through(i.paint())))
                            // Symbol instances pass row effects to their art even without a row paint.
                            || ((!i.paint().is_none() || matches!(self.kind, NodeKind::SymbolInstance { .. })) && effects(i.effects())))
                })
            // Characters' own fills and strokes, which draw with the object.
            || matches!(&self.kind, NodeKind::Text(t) if t.runs.iter().any(|r| (!r.style.fill.is_none() && (r.style.fill_opacity < 1.0 || see_through(&r.style.fill)))
                || (r.style.has_stroke() && (r.style.stroke_opacity < 1.0 || see_through(&r.style.stroke)))))
    }
}

/// Transform support shared by whole-object transforms and area-frame resizing.
impl crate::TextObject {
    /// Transform this type's type path paint by `a` before changing its geometry. What `sc` scales
    /// scales as on a path, and gradients move with the type path,
    /// pinned to the original geometry and stroke bounds before scaling the appearance when refitting
    /// would not follow `a`. SVG filter origins move with the type path.
    pub fn transform_type_path_paint(&mut self, a: Affine, sc: &Scaling) {
        if self.type_path_paint.is_none() {
            return;
        }
        // The frame's bounds are measured only when a gradient is pinned to them.
        let pin = !keeps_gradient_fit(a)
            && !(sc.keep_fit_when_flat && flattens(a))
            && self.type_path_paint.as_deref().is_some_and(|ap| ap.drawing_gradients().next().is_some());
        let frame = if pin { self.type_path_outline().and_then(|p| p.bounds()) } else { None };
        let Some(ap) = self.type_path_paint.as_deref_mut() else { return };
        if let Some(b) = frame {
            ap.pin_gradients(b);
        }
        if let Some(k) = sc.stroke_factor(a) {
            ap.scale_strokes(k);
            if let Some(f) = sc.effects {
                ap.scale_effects(k, f);
            }
        }
        if ap.drawing_gradients().next().is_some() {
            ap.transform_gradients(a);
        }
        if ap.has_svg_filter() {
            ap.transform_svg_filters(a);
        }
    }
}

/// Transform `path`, the outline of live shape `live` when it is one, by `a`. A shape whose corners the
/// transform reshapes cuts them again, so they stay circular, unless they stretch with the outline
/// ([`Scaling::stretch_corners`]).
fn transform_live_path(path: &mut PathData, live: &mut Option<Box<LiveShape>>, a: Affine, sc: &Scaling) {
    path.transform(a);
    if sc.stretch_corners && live.as_deref().is_some_and(|l| l.stretches_corners(a)) {
        *live = None;
    }
    let Some(l) = live else { return };
    let reshaped = l.transform(a);
    let kept = sc.keep_corners && Scaling::factor(a).is_some_and(|k| l.keep_corners(k));
    if reshaped || kept {
        *path = l.to_path();
    }
}

/// Is `a` a move plus a positive uniform scale (after which a refit gradient still matches)? The
/// terms are compared within 1e-12 of the scale (at least of 1). A scale of 0 or less, a turn, a
/// reflection and an uneven scale give false, and so does a map that flattens the object
/// ([`flattens`]), which callers that keep a fitted gradient there check apart.
pub fn keeps_gradient_fit(a: Affine) -> bool {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    let eps = 1e-12 * m0.abs().max(1.0);
    m0 > 0.0 && m1.abs() <= eps && m2.abs() <= eps && (m0 - m3).abs() <= eps
}

/// Does `a` flatten what it maps to a line or a point (its determinant 0, within 1e-12 of the
/// squares of its terms), or is it not finite?
pub fn flattens(a: Affine) -> bool {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    let norm = m0 * m0 + m1 * m1 + m2 * m2 + m3 * m3;
    !a.is_finite() || a.determinant().abs() <= 1e-12 * norm
}

impl Node {
    /// Whether a document point lies in this object's filled regions ([`Node::clip_shapes`]; true
    /// everywhere for objects without them, such as type, whose boxes stand in).
    pub fn contains_fn(&self) -> impl Fn(Point) -> bool + use<> {
        let shapes = self.clip_shapes(None);
        move |p| shapes.is_empty() || shapes.iter().any(|(bp, rule)| craft_geom::hit::fill_contains(bp, *rule, p))
    }
}
