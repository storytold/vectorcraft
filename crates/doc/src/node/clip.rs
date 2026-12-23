use super::kind::NodeKind;
use super::{Arc, BezPath, FillRule, Node, Outliner, Rect, shapes};

/// Unites filled regions (each under its own fill rule) into one path filled non-zero. Booleans
/// live above this crate (`craft-pathops`), so callers supply it.
pub type Uniter<'a> = &'a dyn Fn(&[(BezPath, FillRule)]) -> BezPath;

/// Intersects filled regions (each under its own fill rule) into one path filled non-zero: what
/// all of them cover. Booleans live above this crate (`craft-pathops`), so callers supply it.
pub type Intersector<'a> = &'a dyn Fn(&[(BezPath, FillRule)]) -> BezPath;

/// What the region of a clipping path takes from the crates above this one
/// ([`Node::clip_outline_with`]).
#[derive(Clone, Copy, Default)]
pub struct ClipHooks<'a> {
    /// Type as its glyph outlines.
    pub text: Outliner<'a>,
    /// The art of a live object, or a path or compound path in it, with its geometry effects
    /// applied, innermost first (`None` when it has none). An envelope with Distort Appearance
    /// takes its paths and compound paths from here before it bends them; the effects left on the
    /// evaluated art apply after that. Without this hook, those effects do not reshape the region.
    pub live_effects: Outliner<'a>,
    /// The object is in the art of a live object, where a placed document clips by its art instead
    /// of its frame.
    pub in_live: bool,
    /// Charge generated live artwork, or check cancellation with zero. After refusal, keep returning false.
    pub reserve: Option<&'a dyn Fn(usize) -> bool>,
}

impl Node {
    /// The filled regions this object clips to as the clipping path of a clip group, in document
    /// space, each with its fill rule: a path, a compound path (with its holes), an image's frame,
    /// text outlined by `text` (glyph outlines need the font engine, above this crate), the visible
    /// members of a group (their union) and the clipping path of a nested clip group. Live objects
    /// are evaluated first, without the live art in them that adds nothing: hidden members, what a
    /// nested clip group clips and opacity masks. Guides and symbol instances add nothing. A group
    /// that clips by its members' overlap ([`crate::NodeExtras::clip_intersect`]) is clipped to by
    /// [`Self::clip_parts`], not by these shapes alone.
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
            NodeKind::Group { children, clip: true } => children.get(..1).unwrap_or_default(),
            _ => self.children().map_or(&[], Vec::as_slice),
        };
        members.iter().any(|c| found(c) || c.live_clip_source_has(found))
    }

    /// Can effects in the art of live object `self` reshape the region it clips to: does `found`
    /// hold for an object in its source ([`Self::live_clip_source_has`]), is it or an object in it a
    /// distorted Repeater, whose copies take the effects of its boundary, or does it hold a placed
    /// document, whose art is not looked through?
    pub fn live_clip_has_effects(&self, found: &dyn Fn(&Node) -> bool) -> bool {
        let distorted = |n: &Node| matches!(&n.kind, NodeKind::Repeat(r) if r.distorted());
        distorted(self) || self.live_clip_source_has(&|c| distorted(c) || matches!(c.kind, NodeKind::PlacedDocument(_)) || found(c))
    }

    /// Whether this object, as a clipping path, clips to where its members overlap: a plain group
    /// made a clipping path by Make Clipping Mask ([`crate::NodeExtras::clip_intersect`]), directly
    /// or as the clipping path of a nested clip group.
    pub fn clips_by_overlap(&self) -> bool {
        match &self.kind {
            NodeKind::Group { clip: false, .. } => self.extras().clip_intersect,
            NodeKind::Group { children, clip: true } => children.first().is_some_and(|c| c.clips_by_overlap()),
            _ => false,
        }
    }

    /// The parts of the region this object clips to as the clipping path of a clip group: the
    /// region is what every part covers, and each part covers the union of its shapes
    /// ([`Self::clip_shapes`]). A group that clips by its members' overlap
    /// ([`Self::clips_by_overlap`]) has one part for each visible member, and none when no member
    /// is visible (it then clips to nothing). Anything else has one part, its shapes.
    pub fn clip_parts(&self, text: Outliner) -> Vec<Vec<(BezPath, FillRule)>> {
        self.clip_parts_with(ClipHooks { text, ..Default::default() })
    }

    fn clip_parts_with(&self, hooks: ClipHooks) -> Vec<Vec<(BezPath, FillRule)>> {
        match &self.kind {
            NodeKind::Group { children, clip: true } if self.clips_by_overlap() => {
                children.first().map(|c| c.clip_parts_with(hooks)).unwrap_or_default()
            }
            NodeKind::Group { children, clip: false } if self.clips_by_overlap() => {
                children.iter().filter(|c| c.visible).map(|c| c.clip_shapes_with(hooks)).collect()
            }
            _ => vec![self.clip_shapes_with(hooks)],
        }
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
            NodeKind::Group { children, clip: true } => {
                if let Some(c) = children.first() {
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
            NodeKind::PlacedDocument(p) if !hooks.in_live => {
                let frame = shapes::rectangle(p.natural()).transformed(p.xf);
                out.push((frame.to_bezpath(), FillRule::NonZero));
            }
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::PlacedDocument(_) => self.push_live_clip_shapes(hooks, out),
        }
    }

    /// The shapes of live object `self`, evaluated one level at a time so that the live objects in
    /// its art are evaluated only where they add to the region. All of them count against one
    /// [`crate::live::MAX_GENERATED`]; one past it adds nothing
    /// ([`crate::live::generation_refusals`]).
    fn push_live_clip_shapes(&self, hooks: ClipHooks, out: &mut Vec<(BezPath, FillRule)>) {
        use crate::live::{Hooks, MAX_GENERATED, expanded_clip_group, with_generation_budget};

        let bake = |n: &Node| {
            let shape = matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. });
            hooks.live_effects.filter(|_| shape).and_then(|f| f(n))
        };
        let bake: Outliner = Some(&bake);
        // The effects of type apply to its bent glyphs, as they do where it paints: they go on a
        // group of them, which `bake` leaves alone.
        let text = |n: &Node| {
            let glyphs = hooks.text.and_then(|f| f(n))?;
            Some(if n.appearance.effects.is_empty() { glyphs } else { Node::group(n.id, vec![std::sync::Arc::new(glyphs)]) })
        };
        let live = Hooks {
            outline: Some(&text),
            clipping: true,
            appearance: bake,
            clip_appearance: bake,
            visible_appearance_only: true,
            without_masks: true,
            reserve: hooks.reserve,
            ..Default::default()
        };
        with_generation_budget(MAX_GENERATED, || {
            if let Some(art) = expanded_clip_group(self, live)
                && hooks.reserve.is_none_or(|reserve| reserve(0))
            {
                let applied = hooks.live_effects.and_then(|f| f(&art));
                applied.as_ref().unwrap_or(&art).push_clip_shapes(ClipHooks { in_live: true, ..hooks }, out);
            }
        });
    }

    /// The box of the region this object clips to as the clipping path of a clip group: the union of
    /// the boxes `measure` gives the objects that supply its shapes ([`Self::clip_shapes`]). `None`
    /// when nothing does, as for a clipping path of symbol instances alone.
    pub(crate) fn clip_shapes_box(&self, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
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
    fn clip_members(&self) -> impl Iterator<Item = &Arc<Node>> {
        let members: &[Arc<Node>] = match &self.kind {
            NodeKind::Group { children, clip: true } => children.get(..1).unwrap_or_default(),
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
    /// members' overlap ([`Self::clip_parts`]) has each member's shapes united that way, and the
    /// members' regions intersected by `intersect` (filled non-zero). `None` when there is nothing
    /// to clip by, members that do not overlap included: the clipped art is then hidden.
    pub fn clip_outline(&self, text: Outliner, unite: Uniter, intersect: Intersector) -> Option<(BezPath, FillRule)> {
        self.clip_outline_with(ClipHooks { text, ..Default::default() }, unite, intersect)
    }

    /// [`Self::clip_outline`] with everything `hooks` supplies: the geometry effects in the live
    /// objects it clips by can reshape the region too.
    pub fn clip_outline_with(&self, hooks: ClipHooks, unite: Uniter, intersect: Intersector) -> Option<(BezPath, FillRule)> {
        let one = |mut shapes: Vec<(BezPath, FillRule)>| match shapes.len() {
            0 => None,
            1 => shapes.pop(),
            _ => Some((unite(&shapes), FillRule::NonZero)),
        };
        let mut parts = self.clip_parts_with(hooks);
        if hooks.reserve.is_some_and(|reserve| !reserve(0)) {
            return None;
        }
        if parts.len() == 1 {
            return parts.pop().and_then(one);
        }
        let regions = parts.into_iter().map(one).collect::<Option<Vec<_>>>()?;
        if regions.is_empty() {
            return None;
        }
        let overlap = intersect(&regions);
        (!overlap.elements().is_empty()).then_some((overlap, FillRule::NonZero))
    }

    /// What this object paints as the clipping path of a clip group, shared by the renderer and
    /// the SVG and PDF writers: its fills, painted behind the clipped art, and its strokes, painted
    /// over it (unclipped). Each part is this object keeping only those appearance items (type:
    /// also only its characters' fills or strokes). A type path is returned separately as background
    /// artwork, outside the glyph clip. `None` where it paints nothing, as right after
    /// Make Clipping Mask. Only paths, compound paths and type paint as clipping paths, and so does
    /// a group of the pieces a clipping path's fills and strokes draw ([`crate::NodeExtras::clip_pieces`]),
    /// even after effects around it split or copy those pieces into groups: each part is then that
    /// group keeping only the pieces of those fills or strokes.
    pub fn clip_paint(&self) -> ClipPaint {
        use crate::appearance::AppearanceItem;
        let item = |fill: bool, i: &AppearanceItem| match i {
            AppearanceItem::Fill(f) => fill && f.visible && !f.paint.is_none(),
            AppearanceItem::Stroke(s) => !fill && s.visible && !s.paint.is_none() && s.width > 0.0,
        };
        if matches!(self.kind, NodeKind::Group { clip: false, .. }) && self.extras().clip_pieces {
            let part = |fill: bool| {
                let mut paints = false;
                let mut n = pieces_of(self, fill, &|i| item(fill, i), &mut paints)?;
                n.extras_mut().clip_pieces = false;
                paints.then_some(n)
            };
            return ClipPaint { background: None, fill: part(true), stroke: part(false) };
        }
        let runs = match &self.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => None,
            NodeKind::Text(t) => Some(&t.runs),
            _ => return ClipPaint::default(),
        };
        let paints = |fill: bool| {
            let item = |i: &AppearanceItem| item(fill, i);
            let run = |r: &crate::text::TextRun| if fill { !r.style.fill.is_none() } else { !r.style.stroke.is_none() && r.style.stroke_width > 0.0 };
            self.appearance.items.iter().any(item) || runs.is_some_and(|rs| rs.iter().any(run))
        };
        let part = |fill: bool| {
            paints(fill).then(|| {
                let mut n = self.clone();
                for i in (0..n.appearance.items.len()).rev() {
                    if matches!(n.appearance.items[i], AppearanceItem::Fill(_)) != fill {
                        n.appearance.remove_item(i);
                    }
                }
                if let NodeKind::Text(t) = &mut n.kind {
                    t.type_path_paint = None;
                    for r in &mut t.runs {
                        *(if fill { &mut r.style.stroke } else { &mut r.style.fill }) = vectorcraft_color::Paint::None;
                    }
                }
                n
            })
        };
        let (fill, stroke) = (part(true), part(false));
        let background =
            self.type_path_shape().filter(|frame| self.visible && frame.appearance.items.iter().any(|i| item(i.is_fill(), i))).map(|mut frame| {
                if !self.appearance.effects.is_empty() {
                    let mut outer = Node::group(self.id, vec![std::sync::Arc::new(frame)]);
                    outer.appearance.effects = self.appearance.effects.clone();
                    frame = outer;
                }
                frame.visible = self.visible;
                frame.opacity = self.opacity;
                frame.blend = self.blend;
                frame.isolate = self.isolate;
                frame.locked = self.locked;
                frame.extras_mut().mask = self.extras().mask.clone();
                // With no character artwork, this is the only surviving owner of the
                // source identity, including after geometry baking gives pieces fresh ids.
                if fill.is_none() && stroke.is_none() {
                    frame.name = self.name.clone();
                    frame.extras_mut().attrs = self.extras().attrs.clone();
                }
                frame
            });
        ClipPaint { background, fill, stroke }
    }
}

/// `n`, a group of a clipping path's pieces or one of them, keeping only the pieces of its fills
/// (`fill`) or of its strokes, at every depth of the groups an effect put them in; `None` when it
/// holds none. `paints` is set when one of the kept fills or strokes paints.
fn pieces_of(n: &Node, fill: bool, paints_item: &dyn Fn(&crate::appearance::AppearanceItem) -> bool, paints: &mut bool) -> Option<Node> {
    use crate::appearance::AppearanceItem;
    if let NodeKind::Group { children, clip: false } = &n.kind {
        let kept: Vec<_> = children.iter().filter_map(|c| pieces_of(c, fill, paints_item, paints).map(std::sync::Arc::new)).collect();
        if kept.is_empty() {
            return None;
        }
        let mut m = n.clone();
        if let Some(ch) = m.children_mut() {
            *ch = kept;
        }
        return Some(m);
    }
    let items = &n.appearance.items;
    if !items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)) == fill) {
        return None;
    }
    *paints |= items.iter().any(paints_item);
    Some(n.clone())
}

/// What a clipping path paints ([`Node::clip_paint`]).
#[derive(Clone, Debug, Default)]
pub struct ClipPaint {
    /// A text frame or type path, painted once behind the glyph clip without clipping to it.
    pub background: Option<Node>,
    /// The clipping path with only its fills: painted behind the clipped art (inside the clip).
    pub fill: Option<Node>,
    /// The clipping path with only its strokes: painted over the clipped art, not clipped.
    pub stroke: Option<Node>,
}
