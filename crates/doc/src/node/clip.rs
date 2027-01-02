use super::kind::NodeKind;
use super::{Appearance, Arc, BezPath, FillRule, Node, NodeId, ObjectAttributes, Outliner, Rect, shapes};
use crate::appearance::effects_leave_pixels;
use crate::live::{Hooks, MAX_GENERATED, expanded_clip_group, expanded_with_placed_frames, is_live, with_generation_budget};
use std::collections::HashSet;

/// Unites filled regions (each under its own fill rule) into one path filled non-zero. Booleans
/// live above this crate (`craft-pathops`), so callers supply it.
pub type Uniter<'a> = &'a dyn Fn(&[(BezPath, FillRule)]) -> BezPath;

/// Intersects filled regions and returns the resulting path and its fill rule. Booleans live
/// above this crate (`craft-pathops`), so callers supply it.
pub type Intersector<'a> = &'a dyn Fn(&[(BezPath, FillRule)]) -> (BezPath, FillRule);

/// The filled shapes of an area, each with its fill rule.
pub type ClipShapes = Vec<(BezPath, FillRule)>;

/// The area that an object clips to ([`Node::clip_area`]), as unions and overlaps of filled shapes. It
/// holds each shape once, however the overlaps are nested, and takes no booleans to make.
#[derive(Clone, Debug)]
pub enum ClipArea<T = ClipShapes> {
    /// What any of these shapes covers: nothing without a shape.
    Shapes(T),
    /// What any of these areas covers.
    Union(Vec<Self>),
    /// Where all of these areas overlap: nowhere without an area.
    Overlap(Vec<Self>),
}

impl<T> ClipArea<T> {
    /// Whether a place that lies in the shapes that `covers` holds for lies in this area.
    pub fn holds(&self, covers: &dyn Fn(&T) -> bool) -> bool {
        match self {
            Self::Shapes(shapes) => covers(shapes),
            Self::Union(areas) => areas.iter().any(|area| area.holds(covers)),
            Self::Overlap(areas) => !areas.is_empty() && areas.iter().all(|area| area.holds(covers)),
        }
    }

    /// Calls `visit` with the shapes of each part of this area, in order.
    pub fn each_shapes<'a>(&'a self, visit: &mut dyn FnMut(&'a T)) {
        match self {
            Self::Shapes(shapes) => visit(shapes),
            Self::Union(areas) | Self::Overlap(areas) => areas.iter().for_each(|area| area.each_shapes(visit)),
        }
    }

    /// This area with what `change` makes of the shapes of each part, in order.
    pub fn map<U>(self, change: &mut dyn FnMut(T) -> U) -> ClipArea<U> {
        match self {
            Self::Shapes(shapes) => ClipArea::Shapes(change(shapes)),
            Self::Union(areas) => ClipArea::Union(areas.into_iter().map(|area| area.map(change)).collect()),
            Self::Overlap(areas) => ClipArea::Overlap(areas.into_iter().map(|area| area.map(change)).collect()),
        }
    }

    /// This area with references to the shapes of each part.
    pub fn borrowed(&self) -> ClipArea<&T> {
        match self {
            Self::Shapes(shapes) => ClipArea::Shapes(shapes),
            Self::Union(areas) => ClipArea::Union(areas.iter().map(Self::borrowed).collect()),
            Self::Overlap(areas) => ClipArea::Overlap(areas.iter().map(Self::borrowed).collect()),
        }
    }
}

impl<S> ClipArea<Vec<S>> {
    /// The union of `areas`, with the shapes that are in no overlap together in one part.
    pub fn union_of(areas: impl IntoIterator<Item = Self>) -> Self {
        fn add<S>(area: ClipArea<Vec<S>>, shapes: &mut Vec<S>, overlaps: &mut Vec<ClipArea<Vec<S>>>) {
            match area {
                ClipArea::Shapes(more) => shapes.extend(more),
                ClipArea::Union(areas) => areas.into_iter().for_each(|area| add(area, shapes, overlaps)),
                ClipArea::Overlap(_) => overlaps.push(area),
            }
        }
        let (mut shapes, mut areas_of_overlap) = (vec![], vec![]);
        areas.into_iter().for_each(|area| add(area, &mut shapes, &mut areas_of_overlap));
        if areas_of_overlap.is_empty() {
            return Self::Shapes(shapes);
        }
        if !shapes.is_empty() {
            areas_of_overlap.push(Self::Shapes(shapes));
        }
        Self::Union(areas_of_overlap)
    }
}

/// What the region of a clipping path takes from the crates above this one
/// ([`Node::clip_outline_with`]).
#[derive(Clone, Copy, Default)]
pub struct ClipHooks<'a> {
    /// Type as its glyph outlines.
    pub text: Outliner<'a>,
    /// The art of a live object with the geometry effects left on it applied, innermost first
    /// (`None` when it has none). Without this hook, they do not reshape the region.
    pub live_effects: Outliner<'a>,
    /// An object in an envelope with Distort Appearance, as [`Hooks::clip_appearance`] gives it: with
    /// its geometry effects applied before the envelope bends it. Without this hook, they stay on the
    /// bent art.
    pub bent_effects: Outliner<'a>,
    /// Charge generated live artwork, or check cancellation with zero. After refusal, keep returning false.
    pub reserve: Option<&'a dyn Fn(usize) -> bool>,
}

impl Node {
    /// The filled regions this object clips to as the clipping path of a clip group, in document
    /// space, each with its fill rule: a path, a compound path (with its holes), the frame of an
    /// image or a placed document (also in a live object), text outlined by `text` (glyph outlines
    /// need the font engine, above this crate), the visible members of a group (their union) and
    /// the clipping path of a nested clip group. Live objects are evaluated first, without the live
    /// art in them that adds nothing: hidden members, what a nested clip group clips and opacity
    /// masks. Guides and symbol instances add nothing. A group that clips by its members' overlap
    /// ([`crate::NodeExtras::clip_intersect`]) is clipped to by [`Self::clip_area`], not by these
    /// shapes alone.
    pub fn clip_shapes(&self, text: Outliner) -> Vec<(BezPath, FillRule)> {
        self.clip_shapes_with(ClipHooks { text, ..Default::default() })
    }

    fn clip_shapes_with(&self, hooks: ClipHooks) -> Vec<(BezPath, FillRule)> {
        let mut out = vec![];
        self.push_clip_shapes(hooks, &mut out);
        out
    }

    /// Does `found` hold for an object in the source of live object `self` whose art can add to the
    /// region that `self` clips to? Hidden objects count, as the steps of a blend can show them. The
    /// art that a nested clip group clips does not.
    pub fn live_clip_source_has(&self, found: &dyn Fn(&Node) -> bool) -> bool {
        let members: &[std::sync::Arc<Node>] = match &self.kind {
            NodeKind::Group { clip: true, .. } => self.clipping_path().map_or(&[], std::slice::from_ref),
            _ => self.children().map_or(&[], Vec::as_slice),
        };
        members.iter().any(|c| found(c) || c.live_clip_source_has(found))
    }

    /// Can effects in the art of live object `self` reshape the region it clips to: does `found`
    /// hold for an object in its source ([`Self::live_clip_source_has`]), or is it or an object in it
    /// a distorted Repeater, whose copies take the effects of its boundary?
    pub fn live_clip_has_effects(&self, found: &dyn Fn(&Node) -> bool) -> bool {
        let distorted = |n: &Node| matches!(&n.kind, NodeKind::Repeat(r) if r.distorted());
        distorted(self) || self.live_clip_source_has(&|c| distorted(c) || found(c))
    }

    /// Whether this object, as a clipping path, clips to where its members overlap: a plain group
    /// made a clipping path by Make Clipping Mask ([`crate::NodeExtras::clip_intersect`]), directly
    /// or as the clipping path of a nested clip group.
    pub fn clips_by_overlap(&self) -> bool {
        match &self.kind {
            NodeKind::Group { clip: false, .. } => self.extras().clip_intersect,
            NodeKind::Group { clip: true, .. } => self.clipping_path().is_some_and(|c| c.clips_by_overlap()),
            _ => false,
        }
    }

    /// Whether the region this object clips to takes booleans to measure because it clips to where
    /// members overlap ([`Self::clips_by_overlap`]) or a member of it does, at any depth of the groups
    /// and layers that shape its region. Such a member adds its own overlap to the region.
    pub fn holds_clip_overlap(&self) -> bool {
        self.clips_by_overlap() || self.clip_members().any(|c| c.holds_clip_overlap())
    }

    /// The area this object clips to as the clipping path of a clip group, by its shapes
    /// ([`Self::clip_shapes`]). A group that clips by its members' overlap
    /// ([`Self::clips_by_overlap`]) gives the overlap of the areas of its visible members, which is
    /// empty when none is visible. Another group, or a layer, gives the union of the areas of its
    /// members, with the overlap of each member that clips by one, at any depth.
    pub fn clip_area(&self, text: Outliner) -> ClipArea {
        if !self.holds_clip_overlap() {
            return ClipArea::Shapes(self.clip_shapes(text));
        }
        if matches!(self.kind, NodeKind::Group { clip: true, .. }) {
            return self.clipping_path().map_or_else(|| ClipArea::Shapes(vec![]), |c| c.clip_area(text));
        }
        let members = self.clip_members().map(|c| c.clip_area(text));
        if self.clips_by_overlap() { ClipArea::Overlap(members.collect()) } else { ClipArea::union_of(members) }
    }

    /// [`Self::clip_shapes`] with everything `hooks` supplies.
    fn push_clip_shapes(&self, hooks: ClipHooks, out: &mut Vec<(BezPath, FillRule)>) {
        if hooks.reserve.is_some_and(|reserve| !reserve(0)) {
            return;
        }
        match &self.kind {
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } | NodeKind::SymbolInstance { .. } => {}
            NodeKind::Path { path, rule, .. } => out.push((path.to_bezpath(), *rule)),
            NodeKind::Compound { children, rule } => {
                let mut bp = BezPath::new();
                for p in children.iter().filter_map(|c| c.path_data()) {
                    bp.extend(p.to_bezpath());
                }
                out.push((bp, *rule));
            }
            NodeKind::Group { clip: true, .. } => {
                if let Some(c) = self.clipping_path() {
                    c.push_clip_shapes(hooks, out);
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                for c in children.iter().skip(usize::from(self.extras().shaper.is_some())).filter(|c| c.visible) {
                    c.push_clip_shapes(hooks, out);
                }
            }
            NodeKind::Text(_) => {
                if let Some(o) = hooks.text.and_then(|f| f(self)) {
                    o.push_clip_shapes(ClipHooks { text: None, ..hooks }, out);
                }
            }
            NodeKind::Image(im) => {
                // A distorted image's frame joins its corners.
                let frame = match self.image_frame().filter(|_| self.is_distorted_image()) {
                    Some(bp) => bp,
                    None => shapes::rectangle(Rect::new(0.0, 0.0, im.width as f64, im.height as f64)).transformed(im.xf).to_bezpath(),
                };
                out.push((frame, FillRule::NonZero));
            }
            NodeKind::PlacedDocument(p) => out.push((p.frame().to_bezpath(), FillRule::NonZero)),
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Mesh(_) | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
                self.push_live_clip_shapes(hooks, out)
            }
        }
    }

    /// A placed document as the path of its frame, which it clips by in a clipping path
    /// ([`Self::clip_shapes`]): with its id, name, transparency and object effects, and without
    /// fills and strokes, which a placed document does not paint there. `None` for other objects.
    pub fn placed_frame(&self) -> Option<Node> {
        let NodeKind::PlacedDocument(p) = &self.kind else { return None };
        let mut frame = self.clone();
        frame.kind = Node::path(self.id, p.frame(), Appearance::default()).kind;
        frame.appearance.items.clear();
        frame.appearance.contents_index = None;
        frame.set_clipping_path(self.is_clipping_path());
        Some(frame)
    }

    /// This object, a clipping path or art in one, with each placed document in it as a clip group of
    /// its art, clipped to its frame, so it clips by the frames and still holds the art. The placed
    /// document's effects are on it and on its frame, as they reshape both. Clip groups and live
    /// objects in this object stay as they are, but for the marked copy of a raised member
    /// ([`crate::NodeExtras::raised_copy`]), whose art changes as the member does. `None` when nothing
    /// changes.
    pub(crate) fn with_framed_placed_art(&self) -> Option<Node> {
        if let NodeKind::PlacedDocument(p) = &self.kind {
            let effects = self.appearance.effects.clone();
            let mut frame = Node::path(self.id, p.frame(), Appearance { effects, ..Default::default() });
            // The frame moves by the random shares that the document's id gives, under an id of its own.
            crate::random_transform::settle_own(&mut frame);
            frame.id = NodeId(0);
            frame.set_clipping_path(true);
            let children = vec![Arc::new(frame), Arc::new(self.clone())];
            let mut framed = Node::new(NodeId(0), NodeKind::Group { children, clip: true });
            framed.visible = self.visible;
            let mode = self.extras().shape_mode;
            if mode != Default::default() {
                framed.extras_mut().shape_mode = mode;
            }
            return Some(framed);
        }
        if (self.clips() && !self.extras().raised_copy) || !matches!(self.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            return None;
        }
        // The clipping path of a clip group is the area where the member is raised.
        let area = self.clipping_path_index();
        let mut out: Option<Node> = None;
        for (i, c) in self.children().into_iter().flatten().enumerate().filter(|(i, _)| area != Some(*i)) {
            if let Some(framed) = c.with_framed_placed_art()
                && let Some(slot) = out.get_or_insert_with(|| self.clone()).children_mut().and_then(|ch| ch.get_mut(i))
            {
                *slot = Arc::new(framed);
            }
        }
        out
    }

    /// This object, a clipping path or art in one, with each placed document that adds to its
    /// region ([`Self::clip_shapes`]) as the path of its frame ([`Self::placed_frame`]), for code
    /// that evaluates the object without knowing that it clips. A live object that holds a placed
    /// document becomes the group of the art it clips by, with its effects; an envelope's type is
    /// outlined by `text`. The placed documents in hidden members, in the source art of a Shaper
    /// group and in the marked copies of raised members ([`crate::NodeExtras::raised_copy`]) add nothing
    /// and become their frames last, with what is left of the budget that live art shares
    /// ([`MAX_GENERATED`]). A copy then still draws what its member draws
    /// ([`crate::intertwine::raised_runs`]). `None` when nothing changes.
    pub fn with_placed_frames(&self, text: Outliner) -> Option<Node> {
        let region = self.placed_frames_pass(text, true);
        // One budget for all of these, however many copies the live art has made of them.
        let rest = with_generation_budget(MAX_GENERATED, || region.as_ref().unwrap_or(self).placed_frames_pass(text, false));
        rest.or(region)
    }

    /// One pass of [`Self::with_placed_frames`], over the members that add to the region alone when
    /// `region_only` is set. In an object that takes its members as shapes, the copies of the raised
    /// members of an Intertwine are marked ([`crate::intertwine::MarkRaised`]).
    pub(crate) fn placed_frames_pass(&self, text: Outliner, region_only: bool) -> Option<Node> {
        if let Some(frame) = self.placed_frame() {
            return Some(frame);
        }
        if is_live(self) {
            let mut placed = false;
            self.walk(&mut |n| placed |= matches!(n.kind, NodeKind::PlacedDocument(_)));
            return placed.then(|| expanded_with_placed_frames(self, text, region_only));
        }
        let clip = self.clipping_path_index();
        // The art of a raised copy adds nothing to the region, but an operation compares it with its member.
        let copied = !region_only && self.extras().raised_copy;
        let only = clip.filter(|_| !copied);
        let source = self.extras().shaper.is_some();
        // A clip group clips by its clipping path, shown or hidden.
        let shapes = |i: usize, c: &Node| clip.is_some() || (c.visible && !(source && i == 0));
        let _marks = crate::intertwine::takes_shapes(self).then(crate::intertwine::MarkRaised::enter);
        let mut out: Option<Node> = None;
        for (i, c) in self.children().into_iter().flatten().enumerate().filter(|(i, _)| only.is_none_or(|clip| clip == *i)) {
            if region_only && !shapes(i, c) {
                continue;
            }
            if let Some(framed) = c.placed_frames_pass(text, region_only)
                && let Some(slot) = out.get_or_insert_with(|| self.clone()).children_mut().and_then(|ch| ch.get_mut(i))
            {
                *slot = Arc::new(framed);
            }
        }
        out
    }

    /// The shapes of live object `self`, evaluated one level at a time so that the live objects in
    /// its art are evaluated only where they add to the region. All of them count against one
    /// [`crate::live::MAX_GENERATED`]; one past it adds nothing
    /// ([`crate::live::generation_refusals`]).
    fn push_live_clip_shapes(&self, hooks: ClipHooks, out: &mut Vec<(BezPath, FillRule)>) {
        // The effects of type apply to its bent glyphs, as they do where it paints: they go on a
        // group of them. With Distort Appearance, `bent_effects` applies its geometry effects first.
        let text = |n: &Node| {
            let glyphs = hooks.text.and_then(|f| f(n))?;
            Some(if n.appearance.effects.is_empty() { glyphs } else { Node::group(n.id, vec![Arc::new(glyphs)]) })
        };
        let live = Hooks {
            outline: Some(&text),
            // The shapes that type clips to are on the plane of type in perspective already.
            on_plane: Some(&|_, _| true),
            clipping: true,
            appearance: hooks.bent_effects,
            clip_appearance: hooks.bent_effects,
            visible_appearance_only: true,
            without_masks: true,
            reserve: hooks.reserve,
            takes_shapes: Some(crate::intertwine::takes_shapes),
            ..Default::default()
        };
        with_generation_budget(MAX_GENERATED, || {
            if let Some(art) = expanded_clip_group(self, live)
                && hooks.reserve.is_none_or(|reserve| reserve(0))
            {
                let applied = hooks.live_effects.and_then(|f| f(&art));
                applied.as_ref().unwrap_or(&art).push_clip_shapes(hooks, out);
            }
        });
    }

    /// The box of the region this object clips to as the clipping path of a clip group: the union of
    /// the boxes `measure` gives the objects that supply its shapes ([`Self::clip_shapes`]). `None`
    /// when nothing does, as for a clipping path of symbol instances alone. A live object that clips
    /// only in part ([`Self::clips_in_part`]) is measured by the shapes it clips by.
    pub(crate) fn clip_shapes_box(&self, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
        self.union_of_clip_sources(&|n| match n.evaluated_clip() {
            Some(shapes) => shapes.sources.iter().fold(None, |acc, n| craft_geom::union_opt(acc, measure(n))),
            None => measure(n),
        })
    }

    /// [`Self::clip_shapes_box`] of the geometric boxes `measure` gives. The shapes of the live
    /// objects that clip only in part have theirs measured already.
    pub(super) fn clip_geometric_box(&self, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
        self.union_of_clip_sources(&|n| match n.evaluated_clip() {
            Some(shapes) => shapes.bounds,
            None => measure(n),
        })
    }

    /// The union of the boxes `measure` gives the objects that supply the shapes this object clips to.
    fn union_of_clip_sources(&self, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
        match self.clip_sources() {
            Some(sources) => sources.into_iter().fold(None, |acc, n| craft_geom::union_opt(acc, measure(n))),
            None if self.has_clip_shapes() => measure(self),
            None => None,
        }
    }

    /// The objects in this group or layer that supply the shapes it clips to
    /// ([`Self::clip_shapes`]), at any depth of the groups and layers in it. `None` for any other
    /// object, which supplies its own.
    pub(crate) fn clip_sources(&self) -> Option<Vec<&Arc<Node>>> {
        fn push<'a>(holder: &'a Node, out: &mut Vec<&'a Arc<Node>>) {
            for c in holder.clip_members() {
                if matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                    push(c, out);
                } else if c.has_clip_shapes() {
                    out.push(c);
                }
            }
        }
        matches!(self.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }).then(|| {
            let mut out = vec![];
            push(self, &mut out);
            out
        })
    }

    /// The objects that a walk over art measures in place of this object when it is the clipping path
    /// of a clip group: the members of a group or layer that supply its shapes
    /// ([`Self::clip_shapes`]), at any depth, or this object itself. A nested clip group is given
    /// whole, to be measured by its own clipping path. None when nothing clips: the clipped art is
    /// then hidden. For a group that clips by its members' overlap ([`Self::clips_by_overlap`]) these
    /// are the objects of every member, not their overlap.
    pub fn clip_objects(self: &Arc<Self>) -> Vec<&Arc<Node>> {
        if matches!(self.kind, NodeKind::Group { clip: true, .. }) {
            return vec![self];
        }
        match self.clip_sources() {
            Some(sources) => sources,
            None if !self.has_clip_shapes() => vec![],
            None => vec![self],
        }
    }

    /// The members of this group or layer that shape the region it clips to: the visible ones after
    /// a Shaper group's source art, or a clip group's clipping path, shown or hidden. None for other
    /// objects.
    pub fn clip_members(&self) -> impl Iterator<Item = &Arc<Node>> {
        let members: &[Arc<Node>] = match &self.kind {
            NodeKind::Group { clip: true, .. } => self.clipping_path().map(std::slice::from_ref).unwrap_or_default(),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                children.get(usize::from(self.extras().shaper.is_some())..).unwrap_or_default()
            }
            _ => &[],
        };
        let nested = matches!(self.kind, NodeKind::Group { clip: true, .. });
        members.iter().filter(move |c| nested || c.visible)
    }

    /// Whether this object supplies a shape to the region it clips to ([`Self::clip_shapes`]).
    /// Guides, symbol instances and the hidden objects in a live object supply none. Live objects
    /// can also supply generated shapes.
    pub fn has_clip_shapes(&self) -> bool {
        let any = |nodes: &[Arc<Node>]| nodes.iter().any(|c| c.visible && c.has_clip_shapes());
        match &self.kind {
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } | NodeKind::SymbolInstance { .. } => false,
            NodeKind::Group { .. } | NodeKind::Layer { .. } => self.clip_members().any(|c| c.has_clip_shapes()),
            // Blend steps can generate ordinary paths from guides and show hidden members.
            NodeKind::Blend { children, .. } => children.len() > 1 || any(children),
            NodeKind::Envelope { content, .. } => any(content),
            NodeKind::Intertwine { children } => {
                any(children) || children.iter().any(|c| c.visible && crate::intertwine::tier_areas(c).next().is_some())
            }
            // A clipped Repeater clips to its boundary.
            NodeKind::Repeat(r) => any(r.repeated()) || matches!(&r.kind, crate::RepeatKind::Repeater(g) if g.clipped),
            _ => true,
        }
    }

    /// The region this object clips to as one path and fill rule ([`Self::clip_shapes`]), shared
    /// by the renderer and the SVG and PDF writers so every output clips alike. One shape keeps its
    /// own rule; several are united by `unite` (filled non-zero). A group that clips by its
    /// members' overlap ([`Self::clip_area`]) has each member's shapes united that way, and the
    /// members' regions intersected by `intersect` under the rule it returns. So has one that is a
    /// member of the group or layer that clips, at any depth ([`Self::holds_clip_overlap`]): its overlap
    /// is one of the shapes. `None` when there is nothing to clip by, including disjoint members. The
    /// clipped art is then hidden.
    pub fn clip_outline(&self, text: Outliner, unite: Uniter, intersect: Intersector) -> Option<(BezPath, FillRule)> {
        self.clip_outline_with(ClipHooks { text, ..Default::default() }, unite, intersect)
    }

    /// [`Self::clip_outline`] with everything `hooks` supplies: the geometry effects in the live
    /// objects it clips by can reshape the region too.
    pub fn clip_outline_with(&self, hooks: ClipHooks, unite: Uniter, intersect: Intersector) -> Option<(BezPath, FillRule)> {
        if matches!(self.kind, NodeKind::Group { clip: true, .. }) {
            return self.clipping_path()?.clip_outline_with(hooks, unite, intersect);
        }
        let refused = || hooks.reserve.is_some_and(|reserve| !reserve(0));
        if !self.clips_by_overlap() {
            let mut shapes = vec![];
            self.push_clip_regions(hooks, unite, intersect, &mut shapes);
            if refused() || shapes.len() < 2 {
                return shapes.pop().filter(|_| !refused());
            }
            return Some((unite(&shapes), FillRule::NonZero));
        }
        let mut regions = self.clip_members().map(|c| c.clip_outline_with(hooks, unite, intersect)).collect::<Option<Vec<_>>>()?;
        if refused() || regions.len() < 2 {
            return regions.pop().filter(|_| !refused());
        }
        let (overlap, rule) = intersect(&regions);
        (!overlap.elements().is_empty()).then_some((overlap, rule))
    }

    /// Add to `out` the shapes this object clips by ([`Self::clip_shapes_with`]), with the overlap of
    /// each member that clips by one ([`Self::clips_by_overlap`]) as one shape.
    fn push_clip_regions(&self, hooks: ClipHooks, unite: Uniter, intersect: Intersector, out: &mut Vec<(BezPath, FillRule)>) {
        if self.clips_by_overlap() {
            out.extend(self.clip_outline_with(hooks, unite, intersect));
        } else if self.holds_clip_overlap() {
            self.clip_members().for_each(|c| c.push_clip_regions(hooks, unite, intersect, out));
        } else {
            self.push_clip_shapes(hooks, out);
        }
    }

    /// What this object paints as the clipping path of a clip group, shared by the renderer and
    /// the SVG and PDF writers: its fills, painted behind the clipped art, and its strokes, painted
    /// over it (unclipped). Each part is this object keeping only those appearance items (type:
    /// also only its characters' fills or strokes). The fills keep the strokes as hidden strokes
    /// when Outline Stroke, Warp, or Twist measures them. A type path is returned
    /// separately as background artwork, outside the glyph clip, when a fill or stroke of it paints or
    /// its Crop Marks draw around it. `None` where it paints nothing, as right after Make Clipping
    /// Mask. When a Transform effect of the object, or of a fill or stroke
    /// that paints, scales strokes or moves patterns, the parts are ordinary art, without the mark of
    /// a clipping path, so the effect draws them as it draws any path. Only paths, compound paths and
    /// type paint as clipping paths, and so does a group of the pieces a clipping path's fills and
    /// strokes draw ([`crate::NodeExtras::clip_pieces`]), even after effects around it split or copy
    /// those pieces into groups: each part is then that group keeping only the pieces of those fills
    /// or strokes. Type in such a group paints its own parts there, as it does as a clipping path. No
    /// part has the object's text wrap options, which go with the region it clips to.
    /// The parts of type leave out a Pathfinder effect that would combine their letters
    /// ([`Self::combines_letters`]). A stroke of no weight paints when an effect of its own creates
    /// pixels without painted input ([`crate::AppearanceItem::paints_without_input`]). Visible Crop
    /// Marks of a path, compound path, type or group of pieces draw over the clipped art too: with its
    /// strokes, or alone when none paints. Those of a group go around all its pieces.
    pub fn clip_paint(&self) -> ClipPaint {
        self.clip_paint_on(false)
    }

    /// [`Self::clip_paint`]. In a document separated for one plate (`plate`), an overprinting fill or
    /// stroke without a paint counts as one that paints: it puts no ink on that plate
    /// ([`crate::PatternDef::stand_in_paint`]).
    pub(crate) fn clip_paint_on(&self, plate: bool) -> ClipPaint {
        self.clip_paint_with(plate, false, false)
    }

    /// [`Self::clip_paint`] for output that keeps hidden objects when `hidden`: the frame or type path of
    /// hidden type, and the Crop Marks of a hidden piece ([`crate::NodeExtras::clip_pieces`]), are given
    /// too, as hidden art like the fills and strokes.
    pub fn clip_paint_kept(&self, hidden: bool) -> ClipPaint {
        self.clip_paint_with(false, hidden, false)
    }

    /// [`Self::clip_paint_on`] with `plate`, for output that keeps hidden objects when `hidden`
    /// ([`Self::clip_paint_kept`]). `boxed` tells that the marks of a group around this object go around it,
    /// so its strokes keep its measured fills ([`measured_fills`]) as they do with Crop Marks of its own.
    fn clip_paint_with(&self, plate: bool, hidden: bool, boxed: bool) -> ClipPaint {
        if matches!(self.kind, NodeKind::Group { clip: false, .. }) && self.extras().clip_pieces {
            let whole = self.with_whole_pieces();
            let whole = whole.as_ref().unwrap_or(self);
            let paints = |fill: bool| self.clip_part_paints(fill, plate);
            let pieces = |fill: bool| pieces_of(whole, PiecePass { fill, plate, boxed: false, hidden }, RowReaders::default());
            let stroke = if paints(false) { pieces(false) } else { marks_of(whole, false, false, hidden) }.map(pieces_as_art);
            let fill = paints(true).then(|| pieces(true)).flatten().map(pieces_as_art);
            let background = backgrounds_of(whole, plate, hidden).map(pieces_as_art).map(|mut n| {
                if fill.is_some() || stroke.is_some() {
                    n.name = None;
                    n.extras_mut().attrs = None;
                }
                n
            });
            return ClipPaint { background, fill, stroke };
        }
        if !matches!(self.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) {
            return ClipPaint::default();
        }
        let item = |fill: bool, i: &crate::appearance::AppearanceItem| item_paints(fill, i, plate);
        let as_art =
            transforms_paint(&self.appearance.effects) || self.appearance.items.iter().any(|i| item(i.is_fill(), i) && transforms_paint(i.effects()));
        let part = |fill: bool| {
            self.clip_part_paints(fill, plate).then(|| {
                let mut n = if fill { self.only_fills() } else { self.only_strokes() };
                if as_art {
                    n.set_clipping_path(false);
                }
                if n.extras().wrap.is_some() {
                    n.extras_mut().wrap = None;
                }
                // Type clips by all its letters, so its paint is not combined either, also once it is art
                // of its own without the mark of a clipping path.
                if n.would_combine_letters() {
                    n.appearance.effects = n.appearance.effects_on_art();
                }
                if fill {
                    leave_marks_to_strokes(&mut n, self);
                } else if boxed || self.appearance.has_crop_marks() {
                    keep_measured_fills(&mut n, self);
                }
                n
            })
        };
        let (fill, stroke) = (part(true), part(false).or_else(|| self.clip_marks(as_art, false)));
        let draws = |n: &Node| {
            n.appearance.has_crop_marks()
                || effects_leave_pixels(&n.appearance.effects, true)
                || n.appearance.items.iter().any(|i| item(i.is_fill(), i))
        };
        let background = self.type_path_shape().filter(|frame| (self.visible || hidden) && draws(frame)).map(|mut frame| {
            if !self.effects_on_pieces().is_empty() {
                let mut outer = Node::group(self.id, vec![std::sync::Arc::new(frame)]);
                outer.take_effects_on_pieces(self);
                // The type's own Crop Marks draw once, over the clipped art.
                if stroke.as_ref().is_some_and(|s| s.appearance.has_crop_marks()) {
                    remove_visible_crop_marks(&mut outer);
                }
                frame = outer;
            }
            frame.visible = self.visible;
            frame.opacity = self.opacity;
            frame.blend = self.blend;
            frame.isolate = self.isolate;
            frame.knockout_shape = self.knockout_shape;
            frame.locked = self.locked;
            frame.extras_mut().mask = self.extras().mask.clone();
            // With no character artwork, this is the only surviving owner of the
            // source identity, including after geometry baking gives pieces fresh ids.
            if fill.is_none() && stroke.is_none() {
                frame.name = self.name.clone();
                frame.extras_mut().attrs = self.extras().attrs.clone();
                frame.extras_mut().slice = self.slice_for_art();
            }
            frame
        });
        ClipPaint { background, fill, stroke }
    }

    /// The `stroke` part of [`Self::clip_paint`] of a path, compound path or type with visible Crop
    /// Marks and no stroke that paints: an object that draws only the marks, where an object that does
    /// not clip has them. It keeps the effects that change the shape of this one, as marks listed after
    /// a Transform effect that makes copies go around the copies. The strokes that paint of a path or
    /// compound path, which [`Self::clip_crop_marks`] leaves out, stay as hidden strokes that count in
    /// its visual bounds ([`crate::StrokeLayer::measure_for_marks`]), and its fills stay hidden when a
    /// fill or stroke has an effect of its own that changes its shape, or when a contour fill reaches past
    /// the object. A stroked object in perspective uses its visual box, and so does
    /// type, including the reach of its type path's paint. That of type that keeps the type its marks go
    /// around ([`crate::NodeExtras::marks_around`]) is the box of the latter. With `as_art`, it is ordinary
    /// art without the mark of a clipping path. With `boxed`, for the marks of a group around this object
    /// to go around, it is there without visible Crop Marks too, and of an image or another object that
    /// clips by its frame or its art, the visual box. `None` for a guide or symbol instance, which clip
    /// nothing, for another object without visible Crop Marks, and for type without a box or where the
    /// shapes of the art are taken ([`crate::marks::MarkedFramesLeftOut`]).
    fn clip_marks(&self, as_art: bool, boxed: bool) -> Option<Node> {
        let shape = matches!(self.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        let is_type = matches!(self.kind, NodeKind::Text(_));
        let marked = (shape || is_type) && self.appearance.has_crop_marks();
        if !self.can_clip() || !(boxed || marked) {
            return None;
        }
        let mut n = self.only_strokes();
        let stroked = shape && self.strokes_as_clip();
        if shape && (!stroked || self.extras().perspective.is_none()) {
            if stroked {
                hide_measured_strokes(&mut n.appearance, true);
            }
            keep_measured_fills(&mut n, self);
        } else {
            if is_type && crate::marks::MarkedFramesLeftOut::on() {
                return None;
            }
            // Type without its paint keeps the type that the marks go around.
            let painted = self.extras().marks_around.clone().filter(|_| is_type);
            let measured = painted.as_deref().unwrap_or(self);
            if matches!(&measured.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some())) {
                n.extras_mut().marks_around = Some(std::sync::Arc::new(measured.clone()));
            } else if n.extras().marks_around.is_some() {
                n.extras_mut().marks_around = None;
            }
            let frame = shapes::rectangle(measured.visual_bounds()?);
            n.kind = Node::path(self.id, frame, Appearance::default()).kind;
            n.appearance.items.clear();
            n.appearance.contents_index = None;
            // The fills and strokes of the groups around an image do not paint it.
            if matches!(self.kind, NodeKind::Image(_)) {
                n.extras_mut().operand_instance = true;
            }
            // The box has the perspective already.
            if n.extras().perspective.is_some() {
                n.extras_mut().perspective = None;
            }
        }
        keep_marks_and_shape(&mut n);
        n.set_clipping_path(self.is_clipping_path() && !as_art);
        if n.extras().wrap.is_some() {
            n.extras_mut().wrap = None;
        }
        Some(n)
    }

    /// The visible Crop Marks that [`Self::clip_paint`] draws over the clipped art, without the strokes
    /// there: all that a group of a clipping path's pieces draws over the art when it has no region to
    /// clip to. They go around what the strokes paint too. `None` when there are none.
    pub fn clip_crop_marks(&self) -> Option<Node> {
        if matches!(self.kind, NodeKind::Group { .. }) {
            if !self.extras().clip_pieces {
                return None;
            }
            let whole = self.with_whole_pieces();
            return marks_of(whole.as_ref().unwrap_or(self), false, true, false).map(pieces_as_art);
        }
        self.clip_marks(false, false)
    }

    /// This group of a clipping path's pieces, in which each group with a visible effect that changes its
    /// shape keeps a copy of itself with all its pieces ([`crate::NodeExtras::measured_as`]). The
    /// effect then has the same reference box for the region, the fills and the strokes of the pieces.
    /// The copy leaves out guides and symbol instances because they clip nothing. The copy of a group with
    /// Pathfinder effects has them too: they combine its pieces before that effect runs. Compound shapes
    /// keep no copy. Returns `None` when every group that needs a copy already has one or no group needs
    /// one.
    pub fn with_whole_pieces(&self) -> Option<Node> {
        fn needs(n: &Node) -> bool {
            let effects = &n.appearance.effects;
            n.extras().measured_as.is_none() && effects.iter().any(|e| e.visible && reshapes_path(&e.id)) && !n.is_compound_shape()
        }
        fn holds(n: &Node) -> bool {
            matches!(&n.kind, NodeKind::Group { children, clip: false } if needs(n) || children.iter().any(|c| holds(c)))
        }
        fn keep_whole(n: &mut Node) {
            let whole = needs(n).then(|| {
                let mut whole = pieces_as_art(n.clone());
                leave_out_unclipping(&mut whole);
                Arc::new(whole)
            });
            for c in n.children_mut().into_iter().flatten().filter(|c| holds(c)) {
                keep_whole(Arc::make_mut(c));
            }
            if whole.is_some() {
                n.extras_mut().measured_as = whole;
            }
        }
        holds(self).then(|| {
            let mut n = self.clone();
            keep_whole(&mut n);
            n
        })
    }

    /// Whether this object, as a clipping path or a piece of one, can clip: guides and symbol instances do
    /// not.
    fn can_clip(&self) -> bool {
        !matches!(self.kind, NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } | NodeKind::SymbolInstance { .. })
    }

    /// What this clipping path draws over the clipped art, of `strokes`, the [`ClipPaint::stroke`] of its
    /// paint. `has_region` tells whether it has a region to clip to and is called only for a group of a
    /// clipping path's pieces with strokes: without a region, such a group draws its Crop Marks alone
    /// ([`Self::clip_crop_marks`]).
    pub fn strokes_over_clip(&self, strokes: Option<Node>, has_region: impl FnOnce() -> bool) -> Option<Node> {
        let pieces = matches!(self.kind, NodeKind::Group { .. });
        if strokes.is_some() && pieces && !has_region() { self.clip_crop_marks() } else { strokes }
    }

    /// Whether this object paints a fill or a stroke as the clipping path of a clip group: whether
    /// [`Self::clip_paint`] gives a `fill` or a `stroke` for more than its Crop Marks, without copying
    /// the object.
    pub fn paints_as_clip(&self) -> bool {
        self.clip_part_paints(true, false) || self.strokes_as_clip()
    }

    /// Whether a stroke of this object paints as the clipping path of a clip group. The `stroke` that
    /// [`Self::clip_paint`] gives can also hold Crop Marks alone.
    pub fn strokes_as_clip(&self) -> bool {
        self.clip_part_paints(false, false)
    }

    /// Whether this object, one of the pieces of a clipping path
    /// ([`crate::NodeExtras::clip_pieces`]), is in the part that [`Self::clip_paint`] paints over the
    /// clipped art and paints strokes there.
    pub(crate) fn paints_strokes_as_piece(&self) -> bool {
        pieces_paint(self, false, false)
    }

    /// Whether [`Self::clip_paint_on`] gives the part of this object's fills (`fill`) or of its strokes.
    fn clip_part_paints(&self, fill: bool, plate: bool) -> bool {
        let items = || self.appearance.items.iter().any(|i| item_paints(fill, i, plate));
        match &self.kind {
            NodeKind::Group { clip: false, .. } => self.extras().clip_pieces && pieces_paint(self, fill, plate),
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => items(),
            NodeKind::Text(t) => {
                let run =
                    |r: &crate::text::TextRun| if fill { !r.style.fill.is_none() } else { !r.style.stroke.is_none() && r.style.stroke_width > 0.0 };
                items() || t.runs.iter().any(run)
            }
            _ => false,
        }
    }

    /// Whether this object clips as type does as a clipping path, with frames or type paths that paint
    /// behind the clipped art ([`ClipPaint::background`]) and characters that become outlines: type,
    /// or a group of a clipping path's pieces ([`crate::NodeExtras::clip_pieces`]) that holds type,
    /// such as the frames of one story.
    pub fn clips_as_type(&self) -> bool {
        match &self.kind {
            NodeKind::Text(_) => true,
            NodeKind::Group { clip: false, .. } => self.extras().clip_pieces && holds_type(self),
            _ => false,
        }
    }

    /// This path, compound path or type with only its fills: without its strokes, its characters'
    /// strokes and its type path. When a visible Outline Stroke effect of the object or of a fill
    /// takes its settings from the strokes, they stay as hidden strokes without effects, and the
    /// characters keep the weight of their strokes for it
    /// ([`crate::NodeExtras::hidden_text_strokes`]). Warps and Twists of the object that use stroke
    /// bounds keep the painted strokes and those weights for measurement in the same way. So do the
    /// live-effect plug-ins of the object and of a fill, which are given the object's fills and strokes.
    /// Those of the object are given the paints of the characters' strokes too
    /// ([`crate::NodeExtras::hidden_text_paints`]). Type placed
    /// unevenly keeps neither: Outline Stroke outlines a 1 pt stroke there, stroke bounds take in
    /// no strokes, and plug-ins are given none, as for the region the type clips to. Under a plug-in
    /// effect, a hidden stroke counts for a measure
    /// ([`crate::appearance::StrokeLayer::measure_in_clip_fill`]) only when a Warp or Twist of the object
    /// takes it.
    pub fn only_fills(&self) -> Node {
        self.fills_alone(RowReaders::default().and_on(self).plugin)
    }

    /// [`Self::only_fills`], with whether a plug-in effect is on the object or on a group of clipping pieces
    /// around it that has no Outline Stroke effect. A stroke that is hidden for the measure of the region
    /// goes under a plug-in effect of such a group, which would be given it.
    fn fills_alone(&self, plugin: bool) -> Node {
        use crate::appearance::AppearanceItem;
        let outlines = |effects: &[crate::Effect]| reads_rows(effects) || effects.iter().any(|e| e.visible && e.id == "path.outlineStroke");
        let even = !matches!(&self.kind, NodeKind::Text(t) if !crate::text::is_similarity(t.xf));
        let of_object = even && outlines(&self.appearance.effects);
        let keep = of_object || even && self.appearance.items.iter().any(|i| i.is_fill() && outlines(i.effects()));
        let measured = |e: &crate::Effect| {
            (e.id == "distort.twist" || e.id.starts_with("warp.")) && crate::random_transform::flag(&e.params, "strokeBounds", false)
        };
        let measures_strokes = even && self.appearance.effects.iter().any(|e| e.visible && measured(e));
        let mut n = self.clone();
        for i in (0..n.appearance.items.len()).rev() {
            let AppearanceItem::Stroke(s) = &mut n.appearance.items[i] else { continue };
            s.measure_in_clip_fill &= measures_strokes || !plugin;
            s.measure_in_clip_fill |= measures_strokes && s.visible && s.opacity > 0.0 && s.width > 0.0 && !s.paint.is_none();
            if keep || s.measure_in_clip_fill {
                s.visible = false;
                s.plate_source = None;
                s.effects.clear();
            } else {
                n.appearance.remove_item(i);
            }
        }
        if even && reads_rows(&self.appearance.effects) {
            n.keep_text_paints(false);
        }
        // The fills of type that has them already keep the weights they have.
        let kept = self.extras().hidden_text_strokes;
        let mut weights = false;
        if let NodeKind::Text(t) = &mut n.kind {
            t.type_path_paint = None;
            weights = (of_object || measures_strokes) && !kept && t.runs.iter().any(|r| r.style.has_stroke());
            for r in &mut t.runs {
                if weights && !r.style.has_stroke() {
                    r.style.stroke_width = 0.0;
                }
                r.style.stroke = vectorcraft_color::Paint::None;
                r.style.stroke_plate_source = None;
            }
        }
        if weights {
            n.extras_mut().hidden_text_strokes = true;
        }
        n
    }

    /// This path, compound path or type with only its strokes: without its fills, its characters'
    /// fills and its type path. When a visible live-effect plug-in of the object or of a stroke is
    /// given the fills with the strokes, they stay as hidden fills without effects, but not on type
    /// placed unevenly, as for the region it clips to. A plug-in of the object is given the paints of the
    /// characters' fills too ([`crate::NodeExtras::hidden_text_paints`]).
    pub fn only_strokes(&self) -> Node {
        use crate::appearance::AppearanceItem;
        let even = !matches!(&self.kind, NodeKind::Text(t) if !crate::text::is_similarity(t.xf));
        let of_stroke = || self.appearance.items.iter().any(|i| !i.is_fill() && reads_rows(i.effects()));
        let keep = even && (reads_rows(&self.appearance.effects) || of_stroke());
        let mut n = self.clone();
        for i in (0..n.appearance.items.len()).rev() {
            // The row of open subpaths is no fill that a plug-in is given.
            let open = crate::open_fills::is_open_row(&n.appearance.items[i]);
            let AppearanceItem::Fill(f) = &mut n.appearance.items[i] else { continue };
            if keep && !open {
                f.visible = false;
                f.plate_source = None;
                f.effects.clear();
            } else {
                n.appearance.remove_item(i);
            }
        }
        if even && reads_rows(&self.appearance.effects) {
            n.keep_text_paints(true);
        }
        if let NodeKind::Text(t) = &mut n.kind {
            t.type_path_paint = None;
            for r in &mut t.runs {
                r.style.fill = vectorcraft_color::Paint::None;
                r.style.fill_plate_source = None;
            }
        }
        n
    }

    /// Keep the paints of the characters' fills (`fill`) or strokes for the plug-ins of this type
    /// ([`crate::NodeExtras::hidden_text_paints`]), beside those it keeps already. Does nothing to other
    /// objects.
    fn keep_text_paints(&mut self, fill: bool) {
        let NodeKind::Text(t) = &self.kind else { return };
        let mut kept = self.extras().hidden_text_paints.clone();
        kept.resize_with(t.runs.len(), Default::default);
        for (run, kept) in t.runs.iter().zip(&mut kept) {
            let (paint, kept) = if fill { (&run.style.fill, &mut kept.fill) } else { (&run.style.stroke, &mut kept.stroke) };
            if !paint.is_none() {
                kept.clone_from(paint);
            }
        }
        self.extras_mut().hidden_text_paints = kept;
    }
}

/// Whether `effects` hold a visible live-effect plug-in, which is given all the fills and strokes of its
/// object and can take its shape from any of them.
fn reads_rows(effects: &[crate::Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id.starts_with("plugin."))
}

/// Whether `item` is a fill (`fill`) or a stroke (not `fill`) that paints. On a plate (`plate`,
/// [`Node::clip_paint_on`]) one that overprints without a paint does too. A stroke of no weight paints
/// when an effect of its own creates pixels without painted input
/// ([`crate::AppearanceItem::paints_without_input`]).
fn item_paints(fill: bool, item: &crate::appearance::AppearanceItem, plate: bool) -> bool {
    use crate::appearance::AppearanceItem;
    match item {
        AppearanceItem::Fill(f) => fill && f.visible && (!f.paint.is_none() || (plate && f.overprint)),
        AppearanceItem::Stroke(s) => {
            !fill && (s.visible && (!s.paint.is_none() || (plate && s.overprint)) && s.width > 0.0 || item.paints_without_input())
        }
    }
}

/// Whether one of the pieces that [`pieces_of`] keeps of `n` paints.
fn pieces_paint(n: &Node, fill: bool, plate: bool) -> bool {
    match &n.kind {
        NodeKind::Group { children, clip: false } => children.iter().any(|c| pieces_paint(c, fill, plate)),
        NodeKind::Text(_) => n.clip_part_paints(fill, plate),
        _ => n.appearance.items.iter().any(|i| item_paints(fill, i, plate)),
    }
}

/// Do `effects` hold a visible Transform effect with Transform Patterns or Scale Strokes & Effects on?
fn transforms_paint(effects: &[crate::Effect]) -> bool {
    let on = |v: &serde_json::Value| v.as_bool().unwrap_or_else(|| v.as_f64().is_some_and(|v| v != 0.0));
    effects.iter().any(|e| e.visible && e.id == "distort.transform" && ["patterns", "strokes"].iter().any(|k| e.params.get(k).is_some_and(on)))
}

/// Is `id` that of an effect, built in or of a plug-in, that changes the shape of an object and does not
/// paint?
fn reshapes_path(id: &str) -> bool {
    crate::overprint::reshapes_only(id) || crate::hit::plugin_reshapes(id)
}

/// Is `n` type, or a plain group that holds some at any depth?
fn holds_type(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(_) => true,
        NodeKind::Group { children, clip: false } => children.iter().any(|c| holds_type(c)),
        _ => false,
    }
}

/// Part `n` of a group of a clipping path's pieces as an ordinary group, without the text wrap options.
fn pieces_as_art(mut n: Node) -> Node {
    n.extras_mut().clip_pieces = false;
    n.extras_mut().wrap = None;
    n
}

/// Remove the members of the plain group `n`, at any depth of its plain groups, that clip nothing
/// ([`Node::can_clip`]).
fn leave_out_unclipping(n: &mut Node) {
    fn holds(n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Group { children, clip: false } if children.iter().any(|c| !c.can_clip() || holds(c)))
    }
    let NodeKind::Group { children, clip: false } = &mut n.kind else { return };
    children.retain(|c| c.can_clip());
    for c in children.iter_mut().filter(|c| holds(c)) {
        leave_out_unclipping(Arc::make_mut(c));
    }
}

/// Is `n` a path, compound path or type with visible Crop Marks, shown or allowed to be `hidden`?
fn is_marked_piece(n: &Node, hidden: bool) -> bool {
    (n.visible || hidden)
        && matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_))
        && n.appearance.has_crop_marks()
}

/// Remove the object's visible Crop Marks.
fn remove_visible_crop_marks(n: &mut Node) {
    n.appearance.effects.retain(|e| !e.visible || e.id != crate::marks::CROP_MARKS);
}

/// Remove the visible Crop Marks of `fills`, the fills of `source`, whose marks go with its strokes. The raster
/// effects of both then run around the copies alike ([`crate::NodeExtras::copies_together`]). A stroke of no
/// weight counts only when its effects draw without it.
fn leave_marks_to_strokes(fills: &mut Node, source: &Node) {
    use crate::appearance::AppearanceItem;
    let look = &source.appearance;
    let draws = |i: &AppearanceItem| {
        let weightless = matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0);
        ((i.visible() || i.measure_for_marks()) && !i.paint().is_none() && !weightless) || i.paints_without_input()
    };
    let reshaped = |i: &AppearanceItem| draws(i) && i.effects().iter().any(|e| e.visible && reshapes_path(&e.id));
    if look.has_crop_marks() && look.items.iter().any(reshaped) {
        fills.extras_mut().copies_together = true;
    }
    remove_visible_crop_marks(fills);
}

/// Group `n` with `kept` in place of its members; `None` without any.
fn with_members(n: &Node, kept: Vec<Arc<Node>>) -> Option<Node> {
    if kept.is_empty() {
        return None;
    }
    let mut m = n.clone();
    if let Some(ch) = m.children_mut() {
        *ch = kept;
    }
    Some(m)
}

/// `n`, a group of a clipping path's pieces or one of them, keeping only what the type in it paints
/// behind the glyph clip ([`ClipPaint::background`]); `None` when it holds no type that does. Hidden type
/// counts with `hidden` only. The visible Crop Marks of a group are not here but over the clipped art
/// ([`marks_of`]).
fn backgrounds_of(n: &Node, plate: bool, hidden: bool) -> Option<Node> {
    match &n.kind {
        _ if !(n.visible || hidden) => None,
        NodeKind::Text(_) => n.clip_paint_with(plate, hidden, false).background,
        NodeKind::Group { children, clip: false } => {
            let mut group = with_members(n, children.iter().filter_map(|c| backgrounds_of(c, plate, hidden).map(Arc::new)).collect())?;
            remove_visible_crop_marks(&mut group);
            Some(group)
        }
        _ => None,
    }
}

/// `n`, a group of a clipping path's pieces or one of them, with only its visible Crop Marks and the
/// effects that change its shape ([`Node::clip_marks`]). The marks of a group go around all its shown
/// pieces, so with them, or `boxed` for those of a group around `n`, it holds the pieces without marks
/// too, unpainted. A group in which only pieces have marks keeps its other effects on them, but for
/// those that paint without painted input, unless `alone` is set. The group's fills and strokes, which
/// would paint the shapes of the pieces, are left out, or hidden where marks go around them
/// ([`leave_measured_paint`]). With `hidden`, hidden pieces and groups give their own marks, as hidden
/// art, but those of a group around them do not go around them.
fn marks_of(n: &Node, boxed: bool, alone: bool, hidden: bool) -> Option<Node> {
    if !(n.visible || hidden) {
        return None;
    }
    let boxed = boxed && n.visible;
    let NodeKind::Group { children, clip: false } = &n.kind else { return n.clip_marks(false, boxed) };
    let boxed = boxed || n.appearance.has_crop_marks();
    let mut group = with_members(n, children.iter().filter_map(|c| marks_of(c, boxed, alone, hidden).map(Arc::new)).collect())?;
    leave_measured_paint(&mut group.appearance, boxed);
    if boxed || alone {
        keep_marks_and_shape(&mut group);
    } else {
        group.appearance.effects.retain(|e| !effects_leave_pixels(std::slice::from_ref(e), true));
    }
    Some(group)
}

/// Whether a shown piece of `n`, a group of a clipping path's pieces or one of them, paints in the
/// stroke pass. Hidden pieces count with `hidden`.
fn shown_strokes_paint(n: &Node, plate: bool, hidden: bool) -> bool {
    (n.visible || hidden)
        && match &n.kind {
            NodeKind::Group { children, clip: false } => children.iter().any(|c| shown_strokes_paint(c, plate, hidden)),
            _ => pieces_paint(n, false, plate),
        }
}

/// Whether `n`, a member of a group of a clipping path's pieces, is or holds a shown piece or group
/// that is in the stroke pass for its visible Crop Marks alone. Hidden ones count with `hidden`.
fn holds_marks_alone(n: &Node, plate: bool, hidden: bool) -> bool {
    (n.visible || hidden)
        && match &n.kind {
            NodeKind::Group { children, clip: false } => {
                n.appearance.has_crop_marks() && !shown_strokes_paint(n, plate, hidden)
                    || children.iter().any(|c| holds_marks_alone(c, plate, hidden))
            }
            _ => is_marked_piece(n, hidden) && !pieces_paint(n, false, plate),
        }
}

/// Hide the strokes of `look` that paint, with only those of their own effects that change their shape,
/// for Crop Marks to go around ([`crate::StrokeLayer::measure_for_marks`]). Its other fills and strokes
/// are removed, but with `given` the hidden fills that a plug-in is given ([`Node::only_strokes`]) stay.
fn hide_measured_strokes(look: &mut Appearance, given: bool) {
    use crate::appearance::AppearanceItem;
    look.contents_index = None;
    look.items.retain_mut(|item| match item {
        AppearanceItem::Stroke(s) if (s.visible || s.measure_for_marks) && !s.paint.is_none() => {
            s.visible = false;
            s.measure_for_marks = true;
            // Warps and Twists that use stroke bounds measure it too.
            s.measure_in_clip_fill = true;
            s.plate_source = None;
            s.effects.retain(|e| reshapes_path(&e.id));
            true
        }
        AppearanceItem::Fill(f) => given && !f.visible,
        AppearanceItem::Stroke(_) => false,
    });
}

/// The fills of `look` that paint, hidden for Crop Marks to go around
/// ([`crate::FillLayer::measure_for_marks`]), with only those of their own effects that change their
/// shape. None unless a fill or stroke that paints has such an effect or a contour fill reaches past the
/// object: all others paint along the shape of the object itself.
fn measured_fills(look: &Appearance) -> Vec<crate::appearance::AppearanceItem> {
    use crate::appearance::AppearanceItem;
    let paints = |item: &AppearanceItem| (item.visible() || item.measure_for_marks()) && !item.paint().is_none();
    let reshaped = |item: &AppearanceItem| item.effects().iter().any(|e| e.visible && reshapes_path(&e.id));
    if look.fill_outset() <= 0.0 && !look.items.iter().any(|item| paints(item) && reshaped(item)) {
        return vec![];
    }
    let measured = |item: &AppearanceItem| match item {
        AppearanceItem::Fill(f) if paints(item) => {
            let mut fill = f.clone();
            fill.visible = false;
            fill.measure_for_marks = true;
            fill.plate_source = None;
            fill.effects.retain(|e| reshapes_path(&e.id));
            Some(AppearanceItem::Fill(fill))
        }
        _ => None,
    };
    look.items.iter().filter_map(measured).collect()
}

/// Put the [`measured_fills`] of `source` in `n`, a copy of it without its fills or with those that a
/// plug-in is given, hidden ([`Node::only_strokes`]). A measured fill takes the place of its hidden copy.
fn keep_measured_fills(n: &mut Node, source: &Node) {
    let fills = measured_fills(&source.appearance);
    if fills.is_empty() {
        return;
    }
    let given = source.appearance.items.iter().filter(|i| i.is_fill() && !crate::open_fills::is_open_row(i));
    let mut unmeasured = given.map(|i| !((i.visible() || i.measure_for_marks()) && !i.paint().is_none()));
    n.appearance.items.retain(|i| !i.is_fill() || unmeasured.next().unwrap_or(true));
    n.appearance.items.extend(fills);
}

/// Take the fills and strokes of a group off its appearance `look`. When Crop Marks go around the group
/// (`boxed`), its strokes that paint and its [`measured_fills`] stay in it, hidden.
fn leave_measured_paint(look: &mut Appearance, boxed: bool) {
    let fills = if boxed { measured_fills(look) } else { vec![] };
    if boxed {
        hide_measured_strokes(look, false);
    } else {
        look.items.clear();
        look.contents_index = None;
    }
    look.items.extend(fills);
}

/// Leave object `n` only its Crop Marks and the effects that change its shape.
fn keep_marks_and_shape(n: &mut Node) {
    n.appearance.effects.retain(|e| e.id == crate::marks::CROP_MARKS || reshapes_path(&e.id));
}

/// Apply the group's fills and strokes only to members that paint in the stroke pass. The outer
/// group keeps the effects and transparency and includes the unpainted members for Crop Marks.
/// Split nested plain groups into painted members and boxes. A nested group stays whole when it
/// has visible Crop Marks of its own or a visible effect that changes its shape, so its marks and
/// bounds-relative effects use the bounds of all its members. One that paints stays whole with an opacity,
/// blend mode, isolation, knockout or opacity mask of its own too, so that the strokes and the marks in it
/// are composited once, together. When marks go around the group
/// (`boxed`), its paint is hidden on the boxes ([`leave_measured_paint`]), so that the marks go around
/// what it would paint there.
fn keep_paint_inside_marks(group: &mut Node, plate: bool, boxed: bool) {
    let NodeKind::Group { children, .. } = &mut group.kind else { return };
    if group.appearance.items.is_empty() {
        return;
    }
    let items = std::mem::take(&mut group.appearance.items);
    let contents_index = group.appearance.contents_index.take();
    let mut measured = Appearance { items: items.clone(), ..Appearance::default() };
    leave_measured_paint(&mut measured, boxed);
    let mut painted = vec![];
    let mut boxes = vec![];
    for child in std::mem::take(children) {
        split_marks_member(child, (plate, boxed), &mut painted, &mut boxes);
    }
    if !boxes.is_empty() && !measured.items.is_empty() {
        let mut around = Node::group(group.id, boxes);
        around.appearance = measured.into();
        boxes = vec![Arc::new(around)];
    }
    *children = boxes;
    if !painted.is_empty() {
        let mut inner = Node::group(group.id, painted);
        inner.appearance.items = items;
        inner.appearance.contents_index = contents_index;
        children.insert(0, Arc::new(inner));
    }
}

/// Put member `n` of a group with Crop Marks in `painted` when it paints in the stroke pass and in
/// `boxes` when it is there for the marks. Split a nested plain group between the two unless it is one that
/// [`keep_paint_inside_marks`] keeps whole. `plate` and `boxed` are those of that function.
fn split_marks_member(n: Arc<Node>, (plate, boxed): (bool, bool), painted: &mut Vec<Arc<Node>>, boxes: &mut Vec<Arc<Node>>) {
    if let NodeKind::Group { children, clip: false } = &n.kind
        && !n.appearance.has_crop_marks()
        && !n.appearance.effects.iter().any(|e| reshapes_path(&e.id) && e.visible)
        && (n.has_default_transparency() || !pieces_paint(&n, false, plate))
    {
        let mut painted_members = vec![];
        let mut box_members = vec![];
        for child in children {
            split_marks_member(Arc::clone(child), (plate, boxed), &mut painted_members, &mut box_members);
        }
        if let Some(group) = with_members(&n, painted_members) {
            painted.push(Arc::new(group));
        }
        if let Some(mut group) = with_members(&n, box_members) {
            leave_measured_paint(&mut group.appearance, boxed);
            keep_marks_and_shape(&mut group);
            boxes.push(Arc::new(group));
        }
    } else if pieces_paint(&n, false, plate) {
        let mut n = n;
        if matches!(n.kind, NodeKind::Group { .. }) {
            keep_group_paint_off_boxes(Arc::make_mut(&mut n), plate);
        }
        painted.push(n);
    } else {
        boxes.push(n);
    }
}

/// Mark the members of group `n`, at any depth, that do not paint in the stroke pass and are there for
/// Crop Marks, so that the fills and strokes of the groups around them do not paint them
/// ([`crate::NodeExtras::operand_instance`]). The marks go around that paint along them
/// ([`crate::NodeExtras::measured_piece`]), but for the frames of images, which it leaves out.
fn keep_group_paint_off_boxes(n: &mut Node, plate: bool) {
    let NodeKind::Group { children, clip: false } = &mut n.kind else { return };
    for c in children {
        if !pieces_paint(c, false, plate) {
            if !c.extras().operand_instance {
                let mut extras = Arc::make_mut(c).extras_mut();
                extras.operand_instance = true;
                extras.measured_piece = true;
            }
        } else if matches!(c.kind, NodeKind::Group { .. }) {
            keep_group_paint_off_boxes(Arc::make_mut(c), plate);
        }
    }
}

/// The visible effects on a clipping path's piece and on the groups around it that read its hidden rows.
#[derive(Clone, Copy, Default)]
struct RowReaders {
    /// A plug-in effect, which is given every row, or one of a fill or stroke.
    plugin: bool,
    /// An Outline Stroke effect, which takes its settings from a hidden stroke too.
    outlined: bool,
}

impl RowReaders {
    /// These and the effects on `n`, a piece or a group of pieces.
    fn and_on(self, n: &Node) -> Self {
        let any = |effects: &[crate::Effect], reads: fn(&str) -> bool| effects.iter().any(|e| e.visible && reads(&e.id));
        let plugin = |id: &str| id.starts_with("plugin.");
        let own = &n.appearance.effects;
        Self {
            plugin: self.plugin || any(own, plugin) || n.appearance.items.iter().any(|i| any(i.effects(), plugin)),
            outlined: self.outlined || any(own, |id| id == "path.outlineStroke"),
        }
    }
}

/// What [`pieces_of`] keeps of a group of a clipping path's pieces.
#[derive(Clone, Copy)]
struct PiecePass {
    /// The fills, or the strokes and Crop Marks.
    fill: bool,
    /// [`Node::clip_paint_on`].
    plate: bool,
    /// A group around the pieces has visible Crop Marks, which go around those that are shown.
    boxed: bool,
    /// Output keeps hidden art ([`Node::clip_paint_kept`]).
    hidden: bool,
}

/// `n`, a group of a clipping path's pieces or one of them, keeping only the pieces of its fills
/// (`fill`) or of its strokes, at every depth of the groups an effect put them in; `None` when it
/// holds none. Type keeps its own fills or strokes ([`Node::clip_paint_on`] with `plate`). A hidden
/// stroke beside a fill, whose width an effect around the pieces takes, makes no piece of a stroke. A
/// piece without a stroke that paints gives its visible Crop Marks ([`Node::clip_marks`]). The visible
/// Crop Marks of a group are with the strokes alone. When `boxed` is set for its members, hidden
/// members are left out, or with `hidden` only not gone around, and shown members without a stroke
/// that paints supply unpainted bounds.
/// The group's fills and strokes apply only to the painting members. A member that draws in the
/// opposite pass keeps only the rows for this pass, and those that its own effects read, hidden
/// ([`Node::only_fills`], [`Node::only_strokes`]). So does one with a plug-in effect of its own or on a
/// group around it (`around`): a plug-in of the group is given hidden rows too, so they go, unless an
/// Outline Stroke effect there needs the hidden stroke of a fill.
fn pieces_of(n: &Node, pass: PiecePass, around: RowReaders) -> Option<Node> {
    use crate::appearance::AppearanceItem;
    let PiecePass { fill, plate, boxed, hidden } = pass;
    if !fill && boxed && !(n.visible || hidden) {
        return None;
    }
    let boxed = boxed && n.visible;
    let around = around.and_on(n);
    match &n.kind {
        NodeKind::Group { children, clip: false } => {
            let boxed = boxed || (n.visible || hidden) && n.appearance.has_crop_marks();
            return group_pieces_of(n, children, PiecePass { boxed, ..pass }, around);
        }
        NodeKind::Text(_) => {
            let own = n.clip_paint_with(plate, hidden, boxed);
            return if fill { own.fill } else { own.stroke.or_else(|| n.clip_marks(false, boxed)) };
        }
        _ => {}
    }
    let items = &n.appearance.items;
    if !fill
        && (boxed || is_marked_piece(n, hidden))
        && !items.iter().any(|i| item_paints(false, i, plate))
        && let Some(marks) = n.clip_marks(false, boxed)
    {
        return Some(marks);
    }
    let filled = items.iter().any(AppearanceItem::is_fill);
    let held = |i: &AppearanceItem| match i {
        AppearanceItem::Fill(_) => fill,
        AppearanceItem::Stroke(s) => !fill && (s.visible || !filled),
    };
    if !items.iter().any(held) {
        return None;
    }
    let drawn = |i: &AppearanceItem| match i {
        AppearanceItem::Fill(f) => f.visible && (!f.paint.is_none() || (plate && f.overprint)),
        AppearanceItem::Stroke(s) => s.visible && (!s.paint.is_none() || (plate && s.overprint)),
    };
    let hidden_too = around.plugin && !(fill && around.outlined);
    let opposite_draws = items.iter().any(|i| i.is_fill() != fill && drawn(i));
    let leaves_rows_out = opposite_draws || hidden_too && items.iter().any(|i| i.is_fill() != fill);
    let mut piece = match (leaves_rows_out, fill) {
        (false, _) => n.clone(),
        (true, true) => n.fills_alone(hidden_too),
        (true, false) => n.only_strokes(),
    };
    // The marks of the piece and those of a group around it go around its fill too.
    if fill && is_marked_piece(n, hidden) {
        leave_marks_to_strokes(&mut piece, n);
    } else if !fill && opposite_draws && (boxed || is_marked_piece(n, hidden)) {
        keep_measured_fills(&mut piece, n);
    }
    Some(piece)
}

/// [`pieces_of`] of group `n` with `children`, for the same `pass`, and with the effects
/// on it and around it that read hidden rows (`around`). In the stroke pass, a
/// group in which no shown piece paints is there for Crop Marks alone ([`marks_of`]), without the effects
/// that would paint over the clipped art, and the group's own fills and strokes leave out the members
/// that are there for marks.
fn group_pieces_of(n: &Node, children: &[Arc<Node>], pass: PiecePass, around: RowReaders) -> Option<Node> {
    let PiecePass { fill, plate, boxed, hidden } = pass;
    if !fill && (n.visible || hidden) && !shown_strokes_paint(n, plate, hidden) {
        let marks = marks_of(n, boxed, false, hidden);
        if boxed || marks.is_some() {
            return marks;
        }
    }
    let mut group = with_members(n, children.iter().filter_map(|c| pieces_of(c, pass, around).map(Arc::new)).collect())?;
    if fill {
        remove_visible_crop_marks(&mut group);
    } else if boxed || !n.appearance.items.is_empty() && children.iter().any(|c| holds_marks_alone(c, plate, hidden)) {
        keep_paint_inside_marks(&mut group, plate, boxed);
    }
    Some(group)
}

/// What a clipping path paints ([`Node::clip_paint`]).
#[derive(Clone, Debug, Default)]
pub struct ClipPaint {
    /// A text frame or type path, painted once behind the glyph clip without clipping to it.
    pub background: Option<Node>,
    /// The clipping path with only its fills, and hidden strokes where an effect reads them
    /// ([`Node::only_fills`]): painted behind the clipped art (inside the clip).
    pub fill: Option<Node>,
    /// The clipping path with only its strokes, and hidden fills where Crop Marks go around them or a
    /// live-effect plug-in is given them ([`Node::only_strokes`]): painted over the clipped art, not
    /// clipped.
    pub stroke: Option<Node>,
}

impl ClipPaint {
    /// Keep only the link on each stroke object that also has a fill copy, which carries its name and attributes.
    pub fn keep_shared_stroke_links(&mut self) {
        fn keep_links(n: &mut Node, filled: &HashSet<NodeId>) {
            if filled.contains(&n.id) {
                n.name = None;
                if n.extras().attrs.is_some() {
                    n.edit_attrs(|a| *a = ObjectAttributes { url: std::mem::take(&mut a.url), image_map: a.image_map, ..Default::default() });
                }
            }
            for child in n.children_mut().into_iter().flatten() {
                keep_links(Arc::make_mut(child), filled);
            }
        }

        let (Some(fill), Some(stroke)) = (&self.fill, &mut self.stroke) else { return };
        let mut filled = HashSet::new();
        fill.walk(&mut |n| {
            filled.insert(n.id);
        });
        keep_links(stroke, &filled);
    }
}
