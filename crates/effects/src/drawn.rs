//! Whether art draws anything, for the warnings of exporters about the look they leave out.

use std::sync::Arc;

use craft_geom::BezPath;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::coverage::gradient_has_positive_opacity;
use vectorcraft_doc::{AppearanceItem, BlendOrientation, BlendSpec, Document, Node, NodeKind, StrokeLayer, blend};

use crate::stroke::without_lobe_fallback;

/// How deep symbols and pattern tiles are followed into one another, as deep as exporters write them.
pub(crate) const MAX_NEST: u32 = 8;
/// The objects that [`art_draws`] and [`crate::raster_effects_draw`] may look at in one export, with
/// the objects, anchors and bytes of type of the brush pieces made for them, and the objects and
/// anchors of the art those are made of. Art past them counts as drawing.
pub const MAX_LOOKED_AT: usize = 100_000;

/// The art of a stroke's brush: the pieces it draws along a path, or without a path the art they are
/// made of. `None` for a stroke that draws with its own paint: one without a brush, with a brush
/// that has no art of its own, or with one that the document lacks. The objects, anchors and bytes of
/// type of the pieces come off the count given with the stroke, and no more pieces are made once it
/// is 0.
pub type BrushArt<'a> = &'a mut dyn FnMut(Option<&BezPath>, &StrokeLayer, &mut usize) -> Option<Vec<Node>>;

/// Does `n` draw anything in `doc`? Hidden art, guides, fills and strokes without a paint, gradients
/// with only clear stops and brushes that place no art don't, and nor do containers, symbols and
/// live objects that hold only such art. Crop Marks draw around an object or a type path that has no
/// paint. `n` itself counts as visible. Art at 0% opacity counts only when `clear_counts`, for a file
/// that holds it with its opacity. The objects looked at come off `left`, which starts at
/// [`MAX_LOOKED_AT`] and which the calls of one export share.
pub fn art_draws(doc: &Document, n: &Node, clear_counts: bool, left: &mut usize, brush_art: BrushArt<'_>) -> bool {
    without_lobe_fallback(|| Drawn::new(doc, clear_counts, left, brush_art).node(n, true))
}

/// Does `item`, a fill or stroke of `n`, draw anything in `doc`? Uses the shared budget `left` as
/// in [`art_draws`] and skips art at 0% opacity.
pub fn item_draws(doc: &Document, n: &Node, item: &AppearanceItem, left: &mut usize, brush_art: BrushArt<'_>) -> bool {
    without_lobe_fallback(|| Drawn::new(doc, false, left, brush_art).item(n, item))
}

/// Does `n` draw Crop Marks in `doc`? A guide draws none, and neither does an object without bounds for them to
/// go around. Finding those measures the whole object, so all the objects in it come off `left`, as in
/// [`art_draws`], and with fewer left it counts as drawing them.
pub fn crop_marks_draw(doc: &Document, n: &Node, left: &mut usize) -> bool {
    !n.is_guide()
        && crate::has_crop_marks(n)
        && (!take(left, n.count_with_masks()) || without_lobe_fallback(|| crate::marks::has_marked_bounds(doc, n)))
}

/// The path a brush of path or compound path `n` draws along.
pub(crate) fn item_path(n: &Node) -> Option<BezPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.to_bezpath()),
        NodeKind::Compound { children, .. } => {
            let mut path = BezPath::new();
            children.iter().filter_map(|c| c.path_data()).for_each(|p| path.extend(p.to_bezpath()));
            Some(path)
        }
        _ => None,
    }
}

/// Take `count` off `left`, down to 0; `false` when it is less.
fn take(left: &mut usize, count: usize) -> bool {
    let rest = left.checked_sub(count);
    *left = rest.unwrap_or(0);
    rest.is_some()
}

/// Is `look` true for a step between the blend keys `keys`? A step takes its shape and its colors
/// each from the nearer key or from between the two, and easing and a color shift can put either
/// nearer one key at another step. So the first and the last step are looked at for each way the
/// steps between two keys are nearer them: a blend inside a key makes its most steps at the largest
/// or the smallest copy. Where the steps are placed and where their contours start are left out. The
/// objects and anchors of the keys come off `left`, which `look` is given too, once, and again for each
/// step looked at. `true` when `left` runs out.
pub fn any_blend_step(keys: &[Arc<Node>], spec: &BlendSpec, left: &mut usize, look: &mut dyn FnMut(&Node, &mut usize) -> bool) -> bool {
    if keys.len() < 2 {
        return false;
    }
    let sizes: Vec<usize> = keys
        .iter()
        .map(|key| {
            let mut size = key.count_with_masks();
            key.walk(&mut |n| size += n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>()));
            size
        })
        .collect();
    if !take(left, sizes.iter().sum()) {
        return true;
    }
    // Steps are eased only along a line they can be placed on, as when the blend is drawn.
    let eased = spec.eases_along_spine() && blend::blend_layout_line(keys, spec).is_some_and(|line| blend::Spine::has_length(&line));
    // Keys nearer than the distance between steps have none.
    for ((pair, sizes), count) in keys.windows(2).zip(sizes.windows(2)).zip(blend::blend_steps(keys, spec)) {
        let [a, b] = pair else { continue };
        let mut ends: Vec<[(f64, f64); 2]> = vec![];
        for i in 1..=count {
            let u = i as f64 / (count + 1) as f64;
            let step = (if eased { spec.ease.apply(u) } else { u }, spec.color_position(u));
            let nearer = |(shape, colors): (f64, f64)| (shape < 0.5, colors < 0.5);
            match ends.iter_mut().find(|[first, _]| nearer(*first) == nearer(step)) {
                Some([_, last]) => *last = step,
                None => ends.push([step, step]),
            }
        }
        let steps: Vec<(f64, f64)> =
            ends.into_iter().flat_map(|[first, last]| std::iter::once(first).chain((last != first).then_some(last))).collect();
        if steps.is_empty() {
            continue;
        }
        // Measuring the keys for steps drawn as rings costs far more than looking at the steps.
        let measured = if spec.rings { MAX_LOOKED_AT / 20 } else { 0 };
        if !take(left, sizes.iter().sum::<usize>().saturating_mul(steps.len()).saturating_add(measured)) {
            return true;
        }
        let between = blend::Lerp::new(a, b, (None, None)).with_rings(spec.rings);
        if steps.into_iter().any(|(shape, colors)| look(&between.at_eased(shape, colors), left)) {
            return true;
        }
    }
    false
}

struct Drawn<'a> {
    doc: &'a Document,
    clear_counts: bool,
    brush_art: BrushArt<'a>,
    /// Symbols and pattern tiles being looked at inside one another.
    nest: u32,
    /// Pattern tiles being looked at inside one another.
    pattern_depth: u32,
    /// Objects left to look at.
    left: &'a mut usize,
    /// Inside a pattern's tile or a live object, which draws its art in other places and sizes (a
    /// blend without a spine draws its keys in place). A brush can place copies on the path moved
    /// or enlarged that it doesn't place on the path here.
    in_copies: bool,
    /// Inside the art of a brush, whose own brushed strokes are left to its pieces.
    in_brush: bool,
}

impl<'a> Drawn<'a> {
    fn new(doc: &'a Document, clear_counts: bool, left: &'a mut usize, brush_art: BrushArt<'a>) -> Self {
        Self { doc, clear_counts, brush_art, nest: 0, pattern_depth: 0, left, in_copies: false, in_brush: false }
    }

    /// Take `count` objects off those left to look at; `false` when there are fewer.
    fn take(&mut self, count: usize) -> bool {
        take(self.left, count)
    }

    /// Take the objects and anchors of `art`, masks included, off what is left to look at, up to
    /// where nothing is left; `false` when nothing is.
    fn take_art(&mut self, art: &[Node]) -> bool {
        let mut stack: Vec<&Node> = art.iter().collect();
        while let Some(n) = stack.pop() {
            let anchors: usize = n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum());
            if !self.take(1 + anchors) {
                return false;
            }
            stack.extend(n.children().into_iter().flatten().map(Arc::as_ref));
            stack.extend(n.extras().mask.as_ref().map(|m| m.art.as_ref()));
        }
        *self.left > 0
    }

    fn node(&mut self, n: &Node, force: bool) -> bool {
        if n.is_ruler_guide() || n.is_template() || !(force || n.visible) || self.is_clear(n.opacity) {
            return false;
        }
        // Some raster effects paint without art.
        if !self.take(1) || crate::raster_effects_draw(self.doc, n, false, self.left, &mut |_, _, _| None) {
            return true;
        }
        if crop_marks_draw(self.doc, n, self.left) {
            return true;
        }
        // A group's or layer's own fills and strokes paint the shapes of its members, unpainted ones too.
        if crate::group::has_own_paint(n)
            && n.children().into_iter().flatten().any(|c| c.visible)
            && n.appearance.items.iter().any(|i| !vectorcraft_doc::open_fills::fills_nothing(n, i) && self.item(n, i))
        {
            return true;
        }
        match &n.kind {
            NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => {
                match vectorcraft_doc::split_clipping_path(children).filter(|_| *clip) {
                    // A clipping path draws only its own fills and strokes.
                    Some((path, mut clipped)) => {
                        let paint = path.clip_paint();
                        [&paint.background, &paint.fill, &paint.stroke].into_iter().flatten().any(|p| self.node(p, false))
                            || clipped.any(|c| self.node(c, false))
                    }
                    None => children.iter().any(|c| self.node(c, false)),
                }
            }
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => false,
            NodeKind::Path { path, .. } => !path.is_empty() && n.appearance.items.iter().any(|i| self.item(n, i)),
            NodeKind::Compound { children, .. } => {
                children.iter().any(|c| c.path_data().is_some_and(|p| !p.is_empty())) && n.appearance.items.iter().any(|i| self.item(n, i))
            }
            NodeKind::Text(_) => {
                // The type path can draw where the outlines leave it out, such as one that only Crop Marks draw.
                n.type_path_shape().is_some_and(|frame| self.node(&frame, true))
                    || crate::outline_text_with_graphics(self.doc, n).is_some_and(|o| self.node(&o, true))
            }
            NodeKind::Image(_) => true,
            NodeKind::SymbolInstance { symbol, xf } => {
                let doc = self.doc;
                let Some(sym) = doc.symbols.iter().find(|s| &s.name == symbol) else { return false };
                // The instance's own art is a copy, so it is counted before it is made.
                if !self.take(sym.art.count_with_masks()) {
                    return true;
                }
                self.nested(|d| {
                    let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
                    // As placed: a brush can place a copy on a path that the instance enlarges.
                    doc.place_symbol_art_unclipped(symbol, &art, *xf).is_some_and(|placed| d.node(&placed, true))
                })
            }
            // One copy, in the color that the copies of a Repeater can take from its backdrop.
            NodeKind::Repeat(r) => {
                if !self.take(r.repeated().iter().map(|c| c.count_with_masks()).sum()) {
                    return true;
                }
                let outer = std::mem::replace(&mut self.in_copies, true);
                let draws = r.repeated_as_painted().iter().any(|c| self.node(c, false));
                self.in_copies = outer;
                draws
            }
            NodeKind::Blend { children, spec } => {
                // The keys are drawn where they are, unless the blend places them along a spine.
                let placed = spec.orientation == BlendOrientation::AlignToPath || (spec.spine.is_some() && !spec.no_spine);
                let outer = self.in_copies;
                self.in_copies = outer || placed;
                let keys_draw = children.iter().any(|c| self.node(c, false));
                self.in_copies = true;
                let draws = keys_draw || self.steps_draw(children, spec);
                self.in_copies = outer;
                draws
            }
            // What live objects are made of, not their art, which can be much more.
            NodeKind::Envelope { .. } | NodeKind::Mesh(_) | NodeKind::PlacedDocument(_) | NodeKind::Intertwine { .. } => {
                let outer = std::mem::replace(&mut self.in_copies, true);
                let draws = n.children().is_none_or(|children| children.iter().any(|c| self.node(c, false)));
                self.in_copies = outer;
                draws
            }
        }
    }

    /// Do steps between the blend keys `keys` draw ([`any_blend_step`])? They can where no key does:
    /// steps between hidden keys are visible, and a key can give them its paint and the other its opacity.
    fn steps_draw(&mut self, keys: &[Arc<Node>], spec: &BlendSpec) -> bool {
        let mut left = *self.left;
        let draws = any_blend_step(keys, spec, &mut left, &mut |step, left| {
            *self.left = *left;
            let draws = self.node(step, false);
            *left = *self.left;
            draws
        });
        *self.left = left;
        draws
    }

    /// Does `item`, a fill or stroke of `n`, draw?
    fn item(&mut self, n: &Node, item: &AppearanceItem) -> bool {
        if !crate::paints(item) || self.is_clear(item.opacity()) {
            return false;
        }
        if let AppearanceItem::Stroke(st) = item
            && st.brush.is_some()
        {
            if self.in_brush || !self.take(1) {
                return true;
            }
            if let Some(art) = (self.brush_art)(None, st, self.left) {
                return self.brush_draws(n, st, &art);
            }
        }
        match item.paint() {
            Paint::Gradient(g) => g.gradient.stops.is_empty() || gradient_has_positive_opacity(g),
            Paint::Pattern { pattern, xf } => {
                let doc = self.doc;
                doc.pattern(pattern).is_none_or(|def| {
                    if !xf.inverse().is_finite() {
                        return false;
                    }
                    if def.nests_too_deep(*xf, self.pattern_depth) {
                        // A brush without art of its own can't be told from one the document lacks:
                        // both count as brushes, whose strokes draw.
                        return !self.take(def.stand_in_work()) || def.stand_in_draws(&|st| st.brush.is_some());
                    }
                    let outer = std::mem::replace(&mut self.in_copies, true);
                    self.pattern_depth += 1;
                    let draws = self.nested(|d| def.art.iter().any(|a| d.node(a, true)));
                    self.pattern_depth -= 1;
                    self.in_copies = outer;
                    draws
                })
            }
            _ => true,
        }
    }

    /// Does the brush of `st`, a stroke of `n`, draw any of its art `art`? The pieces are made only
    /// when the art they are made of draws, and count as drawing when they or that art are more than
    /// may be looked at. On type the brush counts as placing it, and so it does inside a tile or a
    /// live object ([`Self::in_copies`]): the pieces on the path moved or enlarged can be others than
    /// those on the path here.
    fn brush_draws(&mut self, n: &Node, st: &StrokeLayer, art: &[Node]) -> bool {
        self.in_brush = true;
        let draws = art.iter().any(|a| self.node(a, true));
        self.in_brush = false;
        if !draws {
            return false;
        }
        if self.in_copies || *self.left == 0 {
            return true;
        }
        // Placing the pieces measures all of the art, however little of it was looked at above.
        if !self.take_art(art) {
            return true;
        }
        let Some(pieces) = item_path(n).and_then(|path| (self.brush_art)(Some(&path), st, self.left)) else { return true };
        if *self.left == 0 {
            return true;
        }
        pieces.iter().any(|piece| self.node(piece, true))
    }

    /// `look` one level deeper; `false` where exporters stop following symbols and tiles.
    fn nested(&mut self, look: impl FnOnce(&mut Self) -> bool) -> bool {
        if self.nest >= MAX_NEST {
            return false;
        }
        self.nest += 1;
        let draws = look(self);
        self.nest -= 1;
        draws
    }

    fn is_clear(&self, opacity: f32) -> bool {
        !self.clear_counts && opacity <= 0.0
    }
}
