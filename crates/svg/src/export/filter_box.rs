//! What the raster effects of the fills, strokes and members of an object with a live SVG filter add to
//! the box that the filter's region is measured against, with brushed strokes counted by their art.

use super::paint::{MAX_BOX_OBJECTS, has_raster, holds_effects, without_brushed_strokes};
use super::{Affine, AppearanceItem, Arc, Color, Node, NodeId, NodeKind, Paint, Rect};
use vectorcraft_brush::BrushLookup;
use vectorcraft_doc::{Appearance, Effect, SymbolBoxes};

/// `n` with each symbol instance and live object in it that shows a brushed stroke replaced by the art
/// it draws, whose objects come off `left`. The art keeps its raster effects. Those that need more than
/// `left` stay as they are.
pub(super) fn with_live_brush_art(symbols: &SymbolBoxes, n: &Node, left: &mut usize) -> Node {
    let effects = &n.appearance.effects;
    if has_raster(effects) && !reshapes(effects) && draws_other_art(n) {
        let mut bare = n.clone();
        bare.appearance.effects.clear();
        return match vectorcraft_render::live_brush_art(symbols, &bare, left) {
            Some(art) => around(n, vec![with_live_brush_art(symbols, &art, left)], effects),
            None => n.clone(),
        };
    }
    if let Some(art) = vectorcraft_render::live_brush_art(symbols, n, left) {
        return with_live_brush_art(symbols, &art, left);
    }
    let mut n = n.clone();
    if plain_container(&n) {
        let clip = n.clipping_path_index();
        for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
            if c.visible && clip != Some(i) {
                *c = Arc::new(with_live_brush_art(symbols, c, left));
            }
        }
    }
    n
}

/// `n` without the template layers in it, which the file leaves out.
pub(super) fn without_template_layers(n: &Node) -> Node {
    let mut n = n.clone();
    if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &mut n.kind {
        children.retain(|c| !c.is_template());
        for c in children.iter_mut().filter(|c| c.is_layer() || matches!(c.kind, NodeKind::Group { .. })) {
            *c = Arc::new(without_template_layers(c));
        }
    }
    n
}

/// The box of what the raster effects in `n` paint, in the space `to` maps the document to
/// ([`vectorcraft_effects::preview::raster_paint_in`]), those of brushed strokes and of objects with them
/// painted from the brush art. Inline graphics count as placed symbols.
/// `n` is as [`with_live_brush_art`] gives it.
pub(super) fn raster_paint_box(symbols: &SymbolBoxes, brushes: &BrushLookup, n: &Node, to: Affine) -> Option<Rect> {
    let mut art = BrushArt { symbols, brushes, to, beyond: None, left: MAX_BOX_OBJECTS };
    let shown = with_inline_art(symbols, n);
    let laid = art.laid(&shown, false);
    let raster = vectorcraft_effects::preview::raster_paint_in(symbols, &laid, to);
    let bounds = craft_geom::union_opt(raster, art.beyond);
    if symbols.bounds_work_limit_hit() {
        // Use the renderer's bounds to cover raster reach skipped after the measurement limit.
        let fallback = vectorcraft_render::effect_bounds(symbols, n).map(|b| to.transform_rect_bbox(b));
        return craft_geom::union_opt(bounds, fallback);
    }
    bounds
}

/// The box of the brush art that type `n` draws along its letters, along its type path or frame, and in
/// its inline graphics, with the raster effects of `n`. `None` when it draws none. A brush that varies at
/// random can draw the def that inline graphics share differently from the canvas, so a graphic with brush
/// art gets the room that [`instance_brush_box`] gives a symbol instance. Hidden type is measured as it is
/// drawn when shown.
pub(super) fn type_brush_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if !vectorcraft_render::can_hold_brush(symbols, n) {
        return None;
    }
    let mut shown = n.clone();
    shown.visible = true;
    let drawn = vectorcraft_render::brush_art_bounds_with(symbols, &shown);
    let mut graphics = with_inline_art(symbols, &shown);
    let brushed = |c: &Node| matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbols.instance_brush_width(c, symbol).is_some());
    let any = graphics.children_mut().is_some_and(|members| {
        members.retain(|c| brushed(c));
        !members.is_empty()
    });
    craft_geom::union_opt(drawn, any.then(|| vectorcraft_render::painted_bounds_with(symbols, &graphics)).flatten())
}

/// The box that holds the brush art of `n`, an instance of the symbol named `symbol`: the room the canvas
/// leaves for brush art, and the art itself when the symbol shows type with inline graphics, whose brushes
/// that room leaves out.
pub(super) fn instance_brush_box(symbols: &SymbolBoxes, n: &Node, symbol: &str) -> Option<Rect> {
    let room = vectorcraft_render::painted_bounds_with(symbols, n);
    let inline = shows_inline_graphics(symbols, symbol).then(|| vectorcraft_render::brush_art_bounds_with(symbols, n)).flatten();
    craft_geom::union_opt(room, inline)
}

/// Does the art of the symbol named `name`, or the art of a symbol shown in it, hold type with inline
/// graphics? The art of each symbol is searched once for `symbols`.
fn shows_inline_graphics(symbols: &SymbolBoxes, name: &str) -> bool {
    const KIND: &str = "type with inline graphics";
    let kept = |name: &str| symbols.kept_width(KIND, name).map(|known| known.is_some());
    if let Some(known) = kept(name) {
        return known;
    }
    let found = vectorcraft_doc::search_shown(name, kept, |name, shown| {
        let Some(symbol) = symbols.symbol(name) else { return false };
        let mut holds = false;
        symbol.art.walk(&mut |c| match &c.kind {
            NodeKind::Text(t) => holds = holds || t.runs.iter().any(|r| r.inline.is_some()),
            NodeKind::SymbolInstance { symbol, .. } => shown.push(symbol.as_str()),
            _ => {}
        });
        holds
    });
    for (name, holds) in &found {
        symbols.measured_width(KIND, name, || holds.then_some(1.0));
    }
    found.get(name).copied().unwrap_or_default()
}

/// Give visible type's inline graphics their own instances so their raster effects can be measured.
/// Recurse through plain containers and keep their clipping paths as they are.
fn with_inline_art(symbols: &SymbolBoxes, n: &Node) -> Node {
    if !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template() {
        return n.clone();
    }
    if let NodeKind::Text(t) = &n.kind
        && t.runs.iter().any(|r| r.inline.is_some())
        && !holds_reshaped(&n.appearance)
        && n.projection().is_none()
    {
        let doc = symbols.document();
        let t = doc.inline_resolved(t);
        let lay = vectorcraft_text::laid_out(&t);
        let instances = lay.inlines.iter().filter_map(|ig| {
            let art = t.runs.get(ig.run)?.inline.as_ref()?;
            symbols.symbol(&art.symbol)?;
            let placement = doc.inline_placement(&art.symbol, t.xf * ig.xf);
            Some(doc.inline_instance(NodeId(u64::MAX), &art.symbol, placement))
        });
        let mut bare = n.clone();
        bare.appearance.effects.clear();
        let members: Vec<_> = std::iter::once(bare).chain(instances).collect();
        if members.len() > 1 {
            return around(n, members, &n.appearance.effects);
        }
        return n.clone();
    }
    let mut shown = n.clone();
    if plain_container(n) {
        let clip = n.clipping_path_index();
        for (i, child) in shown.children_mut().into_iter().flatten().enumerate() {
            if clip != Some(i) {
                *child = Arc::new(with_inline_art(symbols, child));
            }
        }
    }
    shown
}

/// Objects given with the art of their brushes in place of the brushed strokes, for measuring the
/// raster effects around it.
struct BrushArt<'a, 'd> {
    /// The document and its symbol bounds.
    symbols: &'a SymbolBoxes<'d>,
    /// The brushes already looked up for this measurement.
    brushes: &'a BrushLookup,
    /// The map from the document to the space that the art is measured in.
    to: Affine,
    /// The box there of the brush art, with its raster effects, of the objects that cannot be taken apart.
    /// Those inside a clip are left out: the clip limits what they paint.
    beyond: Option<Rect>,
    /// How much more the pieces of the brushes may hold ([`vectorcraft_brush::node_pieces_within`]).
    left: usize,
}

impl BrushArt<'_, '_> {
    /// `n` with its brush art as objects of its own, inside its raster effects. Nothing is replaced where
    /// no raster effect paints: `inside` says that one paints around `n`.
    fn laid(&mut self, n: &Node, inside: bool) -> Node {
        let hidden = !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template();
        if hidden || !(inside || holds_raster(n)) || !vectorcraft_render::can_hold_brush(self.symbols, n) {
            return n.clone();
        }
        let inside = inside || has_raster(&n.appearance.effects);
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } if can_lay_rows(&n.appearance) => self.laid_rows(n),
            // The brushes in inline graphics are measured with the whole type.
            NodeKind::Text(t)
                if !holds_reshaped(&n.appearance)
                    && t.runs.iter().all(|r| r.inline.is_none())
                    && let Some(shape) = n.type_path_shape() =>
            {
                let mut rest = n.clone();
                rest.appearance.effects.clear();
                if let NodeKind::Text(t) = &mut rest.kind {
                    t.type_path_paint = None;
                }
                // Laying out the frame already accounts for its own effects around all its paint.
                let frame = self.laid(&shape, inside);
                around(n, vec![rest, frame], &n.appearance.effects)
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if plain_container(n) => self.laid_members(n, inside),
            _ => {
                let Some(b) = vectorcraft_render::brush_art_bounds_with(self.symbols, n) else { return n.clone() };
                self.beyond = craft_geom::union_opt(self.beyond, Some(self.to.transform_rect_bbox(b)));
                around(n, vec![n.clone(), area(n, b)], &[])
            }
        }
    }

    /// Lay out each brushed row after its geometry effects, with its raster effects around the brush art.
    fn laid_rows(&mut self, n: &Node) -> Node {
        let mut rest = n.clone();
        rest.appearance.effects.retain(|e| vectorcraft_effects::is_geometry(&e.id));
        let (rows, plain) = self.split(&rest.appearance);
        rest.appearance.items = plain;
        rest.appearance.contents_index = None;
        let geometry = rest.appearance.effects.clone();
        let reshaped = holds_reshaped(&n.appearance);
        let mut members = vec![rest];
        members.extend(rows.into_iter().filter_map(|mut row| {
            let effects = row.effects().to_vec();
            row.effects_mut().retain(|e| vectorcraft_effects::is_geometry(&e.id));
            let mut alone = n.clone();
            alone.appearance = Appearance { items: vec![row], effects: geometry.clone(), ..Default::default() }.into();
            self.brush_row(&alone, &effects, reshaped)
        }));
        around(n, members, &n.appearance.effects)
    }

    /// [`Self::laid`] of a group or layer without paint of its own. The strokes of a clipping path paint
    /// past the clip, so their brush art is given beside the clip group.
    fn laid_members(&mut self, n: &Node, inside: bool) -> Node {
        let mut group = n.clone();
        group.appearance.effects.clear();
        let index = n.clipping_path_index();
        let around_clip = self.beyond;
        for (i, c) in group.children_mut().into_iter().flatten().enumerate() {
            let laid = if index == Some(i) {
                let mut left = MAX_BOX_OBJECTS;
                without_brushed_strokes(self.symbols, self.brushes, c, true, &mut left)
            } else {
                Some(self.laid(c, inside))
            };
            if let Some(laid) = laid {
                *c = Arc::new(laid);
            }
        }
        let mut members = vec![group];
        if let Some(clip) = n.clipping_path() {
            self.beyond = around_clip;
            let paint = clip.clip_paint();
            let stroke = paint.stroke.filter(|_| clip.visible);
            members.extend([paint.background, stroke].iter().flatten().map(|part| self.laid(part, inside)));
        }
        around(n, members, &n.appearance.effects)
    }

    /// The brushed strokes of `appearance` that paint, and its other fills and strokes. A row
    /// without paint stays with the other rows because its effects can still paint.
    fn split(&self, appearance: &Appearance) -> (Vec<AppearanceItem>, Vec<AppearanceItem>) {
        let doc = self.symbols.document();
        appearance.items.iter().cloned().partition(|i| {
            vectorcraft_effects::paints(i) && i.opacity() > 0.0 && matches!(i, AppearanceItem::Stroke(s) if self.brushes.stroke(doc, s).is_some())
        })
    }

    /// What `alone` draws with its one brushed stroke, inside the raster `effects`. In a turned space,
    /// use the brush pieces when the path is unchanged and the pieces have no effects. For other
    /// art, along the axes or past [`Self::left`], use a rectangle over the art.
    fn brush_row(&mut self, alone: &Node, effects: &[Effect], reshaped: bool) -> Option<Node> {
        let [a, b, c, d, ..] = self.to.as_coeffs();
        let along_axes = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
        let doc = self.symbols.document();
        let pieces = (!reshaped && !along_axes && self.left > 0)
            .then(|| vectorcraft_brush::node_pieces_within(self.brushes, doc, alone, &mut self.left))
            .flatten()
            .filter(|p| self.left > 0 && !p.iter().any(holds_effects));
        let members = match pieces {
            Some(pieces) => pieces,
            None => vec![area(alone, vectorcraft_render::brush_art_bounds_with(self.symbols, alone)?)],
        };
        Some(around(alone, members, effects))
    }
}

/// A group of `members` in place of `n`, with the raster effects of `effects`.
fn around(n: &Node, members: Vec<Node>, effects: &[Effect]) -> Node {
    let mut group = Node::group(n.id, members.into_iter().map(Arc::new).collect());
    (group.visible, group.opacity) = (n.visible, n.opacity);
    group.appearance.effects = effects.iter().filter(|e| vectorcraft_effects::is_raster(&e.id)).cloned().collect();
    group
}

/// A filled rectangle over `b`, which stands for the art of `n` there.
fn area(n: &Node, b: Rect) -> Node {
    Node::path(n.id, craft_geom::shapes::rectangle(b), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

/// Has `effects` a visible effect that changes the art, other than a raster effect or a color
/// adjustment?
fn reshapes(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && !vectorcraft_effects::is_raster(&e.id) && !vectorcraft_effects::is_adjustment(&e.id))
}

/// [`reshapes`] of the effects of `appearance` or of one of its fills and strokes.
fn holds_reshaped(appearance: &Appearance) -> bool {
    reshapes(&appearance.effects) || appearance.items.iter().any(|i| reshapes(i.effects()))
}

/// Can the rows be laid out before measuring raster reach? Their raster effects follow Transform
/// effects in the original appearance ([`vectorcraft_effects::item_effects_in`]).
fn can_lay_rows(appearance: &Appearance) -> bool {
    let mut effects = std::iter::once(appearance.effects.as_slice()).chain(appearance.items.iter().map(|i| i.effects().as_slice()));
    let transformed = effects.clone().flatten().any(|e| e.visible && e.id == "distort.transform");
    !(transformed && effects.clone().any(has_raster)) && effects.all(geometry_before_raster)
}

/// Are all visible reshaping effects geometry effects that precede the visible raster effects?
fn geometry_before_raster(effects: &[Effect]) -> bool {
    let mut raster_seen = false;
    for e in effects.iter().filter(|e| e.visible) {
        if vectorcraft_effects::is_raster(&e.id) {
            raster_seen = true;
        } else if !vectorcraft_effects::is_adjustment(&e.id) && (raster_seen || !vectorcraft_effects::is_geometry(&e.id)) {
            return false;
        }
    }
    true
}

/// Is `n` a group or layer that draws its members as they are, apart from raster effects around them?
fn plain_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.items.is_empty() && !reshapes(&n.appearance.effects)
}

/// Does `n` draw art made from a symbol or from the objects in it?
fn draws_other_art(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Intertwine { .. }) || vectorcraft_doc::live::is_live(n)
}

/// Has `n` or an object in it a visible raster effect, its own, a fill's or stroke's, or on a type path?
fn holds_raster(n: &Node) -> bool {
    let on = |a: &Appearance| has_raster(&a.effects) || a.items.iter().any(|i| has_raster(i.effects()));
    let mut holds = false;
    n.walk(&mut |c| {
        holds = holds || on(&c.appearance) || matches!(&c.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(on));
    });
    holds
}
