//! Arrowheads a file defines: the art of a symbol that a stroke's arrowhead entry names
//! ([`super::style::StrokeArrows`]), read into a head ([`head`]).
//!
//! Not publicly documented. As the files have it, an arrowhead symbol's art (y down here, as the
//! document's symbols are) points right along a straight, level sample of the line it ends: an
//! open stroked path with no fill whose anchors and handles all lie on that line, 1 pt wide. The
//! sample ends where the line stops under the head. The rest of the art that paints is the head;
//! its tip is its rightmost point, and a symbol unit is one point on a 1 pt stroke at 100 %, so a
//! unit is the head's weight as it is for VectorCraft's own heads. Art that paints nothing (the
//! frame of the symbol's box, hidden or fully transparent art) is left out. Live geometry effects
//! are applied to the art first, so a head has the shape that the symbol draws, and art in a
//! clipping path or in an opacity mask of white shapes is cut to it.

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point};
use craft_pathops::BoolOp;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, CustomArrowhead, Document, Effect, Node, NodeKind, OpacityMask, StrokeLayer};

/// The most anchors an arrowhead symbol's art is read with, outlined strokes included, before its
/// shapes are united.
const MAX_ART_ANCHORS: usize = 65_536;
/// How deep the groups and opacity masks of an arrowhead symbol's art are read.
const MAX_DEPTH: usize = 16;

/// The head that symbol art `art` (in the document's symbol space) draws, named `name`. `None` when
/// the art doesn't have exactly one sample of the line, its sample isn't 1 pt wide, it holds
/// anything but paths, compound paths and groups, has an effect that can't be applied in full, a
/// brush, partial opacity, an unsupported clipping path or opacity mask, paints no head, or is too
/// detailed for one. A visible raster effect on painted art or mask art also makes no head. Clipping
/// paths can be paths, compound paths, or the pieces left by baking their effects. Raster effects
/// on a clipping path that paints nothing do not affect the head. Opacity masks can cut art to
/// white shapes unless the parent uses the object's unmasked shape for knockout. The read also
/// fails when the line would stop past the head's tip or farther back than a head can reach
/// ([`CustomArrowhead::MAX_UNITS`]). A mask or clipping path on the whole art makes none either: it
/// cuts the sample, whose end then says nothing about where the line stops.
pub(super) fn head(name: &str, art: &Node) -> Option<CustomArrowhead> {
    // The file's own art: Trim Inner Stroke Lobes on Tight Curves does not apply.
    vectorcraft_effects::stroke::with_trim_inner_lobes(false, || untrimmed_head(name, art))
}

/// [`head`] with the inner lobes of its strokes kept.
fn untrimmed_head(name: &str, art: &Node) -> Option<CustomArrowhead> {
    let live = art;
    let art = with_effects_applied(live)?;
    let art = art.as_ref();
    let mut parts = Parts::default();
    match &art.kind {
        // The members of the symbol's group are its art's top level, where the sample is.
        NodeKind::Group { children, clip: false } if art.visible && plain(art) && applied_mask(art).is_none() && !paints(art) => {
            parts.in_knockout = art.knocks_out(false);
            let live = live.children().filter(|live| live.len() == children.len());
            for (i, c) in children.iter().enumerate() {
                let was_path = live.and_then(|l| l.get(i)).is_some_and(|l| matches!(l.kind, NodeKind::Path { .. }));
                parts.member(if was_path { painting_piece(c) } else { c }, true, 1)?;
            }
        }
        _ => parts.member(art, true, 0)?,
    }
    let [(axis, line_end)] = parts.lines.as_slice() else { return None };
    if parts.shapes.is_empty() {
        return None;
    }
    let area = parts.united()?;
    let b = area.bounds().filter(|b| b.is_finite() && b.height() > 1e-9)?;
    let tip = b.x1;
    // Head units: x back from the tip, y across to the right of the way the head points (down).
    let h = CustomArrowhead::new(name.to_string(), area.transformed(Affine::new([-1.0, 0.0, 0.0, 1.0, tip, -axis])));
    let h = h.with_stop(tip - line_end);
    (!h.path.subpaths.is_empty() && h.stop.is_some()).then_some(h)
}

/// The one piece that paints in `n`, a path with its effects applied: those of its fills and strokes
/// make it a group with a path for each fill and stroke. `n` itself when it isn't such a group.
fn painting_piece(n: &Node) -> &Node {
    let NodeKind::Group { children, clip: false } = &n.kind else { return n };
    if !n.visible || !plain(n) || applied_mask(n).is_some() {
        return n;
    }
    let mut pieces = children.iter().filter(|c| paints(c));
    match (pieces.next(), pieces.next()) {
        (Some(piece), None) if matches!(piece.kind, NodeKind::Path { .. }) => piece,
        _ => n,
    }
}

/// `art` with its live geometry effects applied, its objects', fills', strokes' and groups', as it
/// draws. `None` when it holds something [`head`] doesn't read ([`count_anchors`]), or an effect
/// can't be applied in full or makes copies with more than [`MAX_ART_ANCHORS`].
fn with_effects_applied(art: &Node) -> Option<Cow<'_, Node>> {
    count_anchors(art, 0, &mut 0, false)?;
    if !vectorcraft_effects::needs_bake(art) {
        return Some(Cow::Borrowed(art));
    }
    // The art names nothing that a document defines but the patterns and brushes of its paints.
    let mut doc = Document::new(1.0, 1.0);
    let shown = without_hidden_effects(art, !art.visible, false);
    let bake = || vectorcraft_effects::with_copied_anchor_limit(MAX_ART_ANCHORS, || vectorcraft_effects::bake_art(&mut doc, &shown));
    let (baked, copies) = vectorcraft_effects::try_whole_effects(bake).ok()?;
    if copies.left_out {
        return None;
    }
    Some(Cow::Owned(baked.unwrap_or(shown)))
}

/// `n` with effects removed from hidden and fully transparent art, hidden rows, and guides. A clipping
/// path keeps its geometry effects even when it doesn't show. Transparent art keeps its own where a
/// group around it has effects (`supplies`): Pathfinder reads its geometry, and others its bounds.
fn without_hidden_effects(n: &Node, hidden: bool, supplies: bool) -> Node {
    let mut out = n.clone();
    let clear_all = hidden || matches!(n.kind, NodeKind::Path { guide: true, .. });
    if clear_all {
        out.appearance.effects.clear();
    }
    for item in &mut out.appearance.items {
        if clear_all || !item.visible() {
            item.effects_mut().clear();
        }
    }
    let supplies = supplies || has_effect(&out.appearance.effects) || out.appearance.items.iter().any(|item| has_effect(item.effects()));
    if let NodeKind::Group { children, clip } = &mut out.kind {
        let clipping = if *clip { vectorcraft_doc::clipping_path_in(children) } else { None };
        for (i, c) in children.iter_mut().enumerate() {
            let is_clip = clipping == Some(i);
            let unseen = !c.visible || (c.opacity <= 0.0 && !supplies);
            *c = Arc::new(without_hidden_effects(c, hidden || (unseen && !is_clip), supplies));
        }
    }
    out
}

/// Is `n` neither hidden nor fully transparent?
fn shows(n: &Node) -> bool {
    n.visible && n.opacity > 0.0
}

/// Add the anchors of shown art and clipping paths to `anchors`. Count `n` even when it is hidden
/// if it is the clipping member. `None` past [`MAX_ART_ANCHORS`] or [`MAX_DEPTH`], or when `n`
/// holds anything but paths, compound paths and groups.
fn count_anchors(n: &Node, depth: usize, anchors: &mut usize, clipping_member: bool) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    if !clipping_member && !shows(n) {
        return Some(());
    }
    match &n.kind {
        NodeKind::Group { children, .. } => {
            let clipping = n.clipping_path_index();
            children.iter().enumerate().try_for_each(|(i, c)| count_anchors(c, depth + 1, anchors, clipping == Some(i)))
        }
        NodeKind::Path { guide: true, .. } => Some(()),
        NodeKind::Path { path, .. } => {
            *anchors = anchors.saturating_add(path.anchor_count());
            (*anchors <= MAX_ART_ANCHORS).then_some(())
        }
        NodeKind::Compound { children, .. } => {
            for c in children {
                *anchors = anchors.saturating_add(c.path_data()?.anchor_count());
            }
            (*anchors <= MAX_ART_ANCHORS).then_some(())
        }
        _ => None,
    }
}

/// What an arrowhead symbol's art is made of.
#[derive(Default)]
struct Parts {
    /// Each sample of the line: the line's y, and the x where the sample ends.
    lines: Vec<(f64, f64)>,
    /// The areas the head paints.
    shapes: Vec<(PathData, FillRule)>,
    anchors: usize,
    /// The art is an opacity mask's, which shows what is under its white shapes: art of another
    /// color or blending mode isn't read.
    in_mask: bool,
    /// Whether the enclosing group composites its members as knockout elements.
    in_knockout: bool,
}

impl Parts {
    /// Read `n`, a member of the art (`top`: of its top level) `depth` groups down. `None` when it
    /// is something [`head`] doesn't read.
    fn member(&mut self, n: &Node, top: bool, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        if !shows(n) {
            // A visible object can knock out art below it even at zero opacity.
            if n.visible && n.opacity <= 0.0 && self.in_knockout && !n.knockout_shape {
                return None;
            }
            return Some(());
        }
        if !plain(n) || (self.in_mask && n.blend != BlendMode::Normal) {
            return None;
        }
        let mask = applied_mask(n);
        // The parent composites this object. The object's own setting governs its children.
        if mask.is_some() && self.in_knockout && !n.knockout_shape {
            return None;
        }
        let around = self.in_knockout;
        self.in_knockout = n.knocks_out(around);
        let read = match mask {
            Some(mask) => {
                self.mask_region(mask, depth).and_then(|region| self.cut((&region, FillRule::NonZero), |inside| inside.drawn(n, false, depth)))
            }
            None => self.drawn(n, top, depth),
        };
        self.in_knockout = around;
        read
    }

    /// [`Self::member`] for shown, opaque art `n`, its opacity mask aside.
    fn drawn(&mut self, n: &Node, top: bool, depth: usize) -> Option<()> {
        match &n.kind {
            NodeKind::Group { .. } if paints(n) => None,
            NodeKind::Group { children, clip: false } => children.iter().try_for_each(|c| self.member(c, false, depth + 1)),
            NodeKind::Group { children, clip: true } => {
                let Some((clip, mut clipped)) = vectorcraft_doc::split_clipping_path(children) else { return Some(()) };
                // The fills match the clip region. The strokes can extend outside it.
                let own = clip.clip_paint();
                [own.background, own.fill, own.stroke].iter().flatten().try_for_each(|part| self.member(part, false, depth + 1))?;
                let (outline, rule) = self.clip_region(clip)?;
                self.room(outline.anchor_count())?;
                self.cut((&outline, rule), |inside| clipped.try_for_each(|c| inside.member(c, false, depth + 1)))
            }
            NodeKind::Path { guide: true, .. } => Some(()),
            NodeKind::Path { path, rule, .. } => self.painted(n, path, *rule, top),
            NodeKind::Compound { .. } => outline(n).and_then(|(path, rule)| self.painted(n, &path, rule, false)),
            _ => None,
        }
    }

    /// The baked region of a clipping path. A guide or a group of pieces with no shapes hides
    /// the clipped art. A union that cannot be computed refuses the head.
    fn clip_region(&mut self, clip: &Node) -> Option<(PathData, FillRule)> {
        match &clip.kind {
            NodeKind::Path { guide: true, .. } => Some((PathData::default(), FillRule::NonZero)),
            NodeKind::Group { clip: false, .. } if clip.extras().clip_pieces => {
                if clip.holds_clip_overlap() {
                    return None;
                }
                match clip.clip_shapes(None).as_slice() {
                    [] => Some((PathData::default(), FillRule::NonZero)),
                    [(path, rule)] => Some((PathData::from_bezpath(path), *rule)),
                    regions => {
                        let shapes: Vec<_> = regions.iter().map(|(path, rule)| (PathData::from_bezpath(path), *rule)).collect();
                        shapes.iter().try_for_each(|(path, _)| self.room(path.anchor_count()))?;
                        let refs: Vec<_> = shapes.iter().map(|(path, rule)| (path, *rule)).collect();
                        Some((craft_pathops::try_unite_all(&refs).ok()?, FillRule::NonZero))
                    }
                }
            }
            _ => outline(clip),
        }
    }

    /// The region that opacity mask `mask`, of an object `depth` groups down, shows. `None` for one
    /// that shows art partly, or outside its shapes.
    fn mask_region(&mut self, mask: &OpacityMask, depth: usize) -> Option<PathData> {
        if !mask.clip || mask.invert {
            return None;
        }
        let art = mask.drawn_art();
        let mut shown = Parts { anchors: self.anchors, in_mask: true, ..Default::default() };
        shown.member(&*with_effects_applied(&art)?, false, depth + 1)?;
        self.anchors = shown.anchors;
        shown.united()
    }

    /// Add the shapes that `read` reads, cut to `region`. They hold no sample of the line.
    fn cut(&mut self, (region, rule): (&PathData, FillRule), read: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        // An empty region hides the art, whatever it is.
        if region.subpaths.is_empty() {
            return Some(());
        }
        let mut inside = Parts { anchors: self.anchors, in_mask: self.in_mask, in_knockout: self.in_knockout, ..Default::default() };
        read(&mut inside)?;
        self.anchors = inside.anchors;
        if inside.shapes.is_empty() {
            return Some(());
        }
        let area = inside.united()?;
        let cut =
            craft_pathops::try_boolean_checked(&area, FillRule::NonZero, region, rule, BoolOp::Intersect, craft_pathops::DEFAULT_PRECISION).ok()?;
        self.room(cut.anchor_count())?;
        if !cut.subpaths.is_empty() {
            self.shapes.push((cut, FillRule::NonZero));
        }
        Some(())
    }

    /// The shapes as one area, empty without any. `None` when they can't be united.
    fn united(&self) -> Option<PathData> {
        if self.shapes.is_empty() {
            return Some(PathData::default());
        }
        let refs: Vec<(&PathData, FillRule)> = self.shapes.iter().map(|(p, r)| (p, *r)).collect();
        craft_pathops::try_unite_all(&refs).ok()
    }

    /// Whether a fill or stroke with `paint` and blending mode `blend` can be read here: any without a
    /// partly transparent gradient in the head's art, and a white one in an opacity mask's.
    fn reads_paint(&self, paint: &Paint, blend: BlendMode) -> bool {
        if self.in_mask {
            return blend == BlendMode::Normal && matches!(paint, Paint::Solid { color, .. } if white(color));
        }
        let Paint::Gradient(g) = paint else { return true };
        g.gradient.stops.iter().all(|s| s.opacity >= 1.0) && g.freeform.as_ref().is_none_or(|f| f.points.iter().all(|p| p.opacity >= 1.0))
    }

    /// Read the fills and strokes of path or compound path `n`, its outline `path` filled under
    /// `rule` (`top`: a member of the art's top level, which may be the sample of the line).
    fn painted(&mut self, n: &Node, path: &PathData, rule: FillRule, top: bool) -> Option<()> {
        self.room(path.anchor_count())?;
        let mut filled = false;
        let mut strokes: Vec<&StrokeLayer> = vec![];
        for item in &n.appearance.items {
            if !item_paints(item) {
                if effects_paint(item) {
                    return None;
                }
                continue;
            }
            match item {
                AppearanceItem::Fill(f) => {
                    if has_effect(&f.effects) || f.opacity < 1.0 || !self.reads_paint(&f.paint, f.blend) {
                        return None;
                    }
                    filled = true;
                }
                AppearanceItem::Stroke(s) => {
                    if has_effect(&s.effects) || s.brush.is_some() || s.opacity < 1.0 || !self.reads_paint(&s.paint, s.blend) {
                        return None;
                    }
                    strokes.push(s);
                }
            }
        }
        // A stroke with a width profile is part of the head: the sample is the plain line.
        if top
            && !filled
            && let [line] = strokes.as_slice()
            && line.profile.is_none()
            && let Some(sample) = sample_line(path)
        {
            // The sample is 1 pt, the weight of a head at one unit; another weight (art stored
            // at another scale, as a Large Canvas file's) gives the units no known size.
            if (line.width - 1.0).abs() > 1e-6 {
                return None;
            }
            self.lines.push(sample);
            return Some(());
        }
        if filled {
            self.shapes.push((path.clone(), rule));
        }
        for s in strokes {
            let outline = vectorcraft_effects::stroke::try_outline_region(path, rule, s).ok()?;
            self.room(outline.anchor_count())?;
            if !outline.subpaths.is_empty() {
                self.shapes.push((outline, FillRule::NonZero));
            }
        }
        Some(())
    }

    /// Count `anchors` more; `None` past [`MAX_ART_ANCHORS`].
    fn room(&mut self, anchors: usize) -> Option<()> {
        self.anchors = self.anchors.saturating_add(anchors);
        (self.anchors <= MAX_ART_ANCHORS).then_some(())
    }
}

/// Does `n`, with its geometry effects applied, draw as its shapes alone, its opacity mask aside:
/// fully opaque, with no visible effect? A head is one opaque shape, so partly transparent art
/// isn't read as one.
fn plain(n: &Node) -> bool {
    n.opacity >= 1.0 && !has_effect(&n.appearance.effects)
}

/// Does one of `effects` show?
fn has_effect(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible)
}

/// The opacity mask of `n`, unless it is disabled.
fn applied_mask(n: &Node) -> Option<&OpacityMask> {
    n.extras().mask.as_deref().filter(|m| !m.disabled)
}

/// Is `color` white, which an opacity mask shows its art through whole?
fn white(color: &Color) -> bool {
    match *color {
        Color::Rgb { r, g, b } => r >= 1.0 && g >= 1.0 && b >= 1.0,
        Color::Cmyk { c, m, y, k } => c <= 0.0 && m <= 0.0 && y <= 0.0 && k <= 0.0,
        Color::Gray { k } => k <= 0.0,
        Color::Lab { l, a, b } => l >= 100.0 && a == 0.0 && b == 0.0,
    }
}

/// Does `n` have fills or strokes of its own that paint?
fn paints(n: &Node) -> bool {
    n.appearance.items.iter().any(|item| item_paints(item) || effects_paint(item))
}

/// Do the effects of `item` draw without painted input?
fn effects_paint(item: &AppearanceItem) -> bool {
    item.paints_without_input()
}

/// Does fill or stroke `item` supply painted input?
fn item_paints(item: &AppearanceItem) -> bool {
    match item {
        AppearanceItem::Fill(f) => f.visible && f.opacity > 0.0 && !f.paint.is_none(),
        AppearanceItem::Stroke(s) => s.visible && s.opacity > 0.0 && !s.paint.is_none() && s.width > 0.0,
    }
}

/// The outline of path or compound path `n`, and the rule it is filled under. `None` for anything
/// else.
fn outline(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            let mut subpaths = vec![];
            for c in children {
                subpaths.extend(c.path_data()?.subpaths.iter().cloned());
            }
            Some((PathData::new(subpaths), *rule))
        }
        _ => None,
    }
}

/// `path` as a sample of the line, when it is one open subpath of two anchors or more whose anchors
/// and handles all lie level with its first anchor: that y, and the x where it ends (its
/// rightmost anchor).
fn sample_line(path: &PathData) -> Option<(f64, f64)> {
    let [sub] = path.subpaths.as_slice() else { return None };
    if sub.closed || sub.anchors.len() < 2 {
        return None;
    }
    let y = sub.anchors.first()?.p.y;
    let level = |q: Point| q.x.is_finite() && (q.y - y).abs() <= 1e-6 * (1.0 + y.abs());
    if !y.is_finite() || !sub.anchors.iter().all(|a| level(a.p) && level(a.h_in) && level(a.h_out)) {
        return None;
    }
    Some((y, sub.anchors.iter().map(|a| a.p.x).fold(f64::NEG_INFINITY, f64::max)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{FillRule, PathData, Point, SubPath};
    use serde_json::{Value, json};
    use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Effect, Knockout, Node, NodeId, NodeKind, OpacityMask, WidthProfile};

    use super::{MAX_ART_ANCHORS, MAX_DEPTH, head, paints, with_effects_applied};

    fn path(id: u64, points: &[(f64, f64)], closed: bool, appearance: Appearance) -> Arc<Node> {
        let points: Vec<Point> = points.iter().map(|(x, y)| Point::new(*x, *y)).collect();
        Arc::new(Node::path(NodeId(id), PathData::single(SubPath::polyline(&points, closed)), appearance))
    }

    /// A 1 pt sample of the line from x = −9 to 4 on y = 0.
    fn sample() -> Arc<Node> {
        path(1, &[(-9.0, 0.0), (4.0, 0.0)], false, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
    }

    /// A filled wedge from x = 2 back to its tip at x = 8, 3 either side.
    fn wedge() -> Arc<Node> {
        path(2, &[(2.0, -3.0), (8.0, 0.0), (2.0, 3.0)], true, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0))
    }

    fn art(members: Vec<Arc<Node>>) -> Node {
        Node::group(NodeId(10), members)
    }

    #[test]
    fn a_wedge_and_its_sample_make_a_head() {
        let h = head("W", &art(vec![sample(), wedge()])).expect("a head");
        assert_eq!(h.stop(), 4.0);
    }

    fn effect(id: &str, params: Value) -> Effect {
        vectorcraft_effects::new_effect(id, &params).expect("an effect of the catalog")
    }

    /// `n` with the live effect `e`.
    fn with_effect(n: &Node, e: Effect) -> Arc<Node> {
        let mut n = n.clone();
        n.appearance.effects.push(e);
        Arc::new(n)
    }

    /// The wedge `dx` to the right of its place.
    fn wedge_at(dx: f64) -> Arc<Node> {
        path(2, &[(2.0 + dx, -3.0), (8.0 + dx, 0.0), (2.0 + dx, 3.0)], true, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0))
    }

    /// A rectangle from (`x0`, `y0`) to (10, 10) filled with `color`.
    fn block(id: u64, (x0, y0): (f64, f64), color: Color) -> Node {
        let corners = [(x0, y0), (10.0, y0), (10.0, 10.0), (x0, 10.0)];
        Arc::unwrap_or_clone(path(id, &corners, true, Appearance::basic(Paint::solid(color), Paint::None, 1.0)))
    }

    /// `n` with the opacity mask `mask`.
    fn masked(n: &Node, mask: OpacityMask) -> Arc<Node> {
        let mut n = n.clone();
        n.extras_mut().mask = Some(Box::new(mask));
        Arc::new(n)
    }

    /// The bounds of the head that the sample and `n` make, in head units: how far it goes back from
    /// its tip, and to its left and right.
    fn head_box(n: Arc<Node>) -> Option<[f64; 3]> {
        let b = head("W", &art(vec![sample(), n]))?.path.bounds()?;
        Some([b.x1, b.y0, b.y1])
    }

    /// Checks that `n` makes a head of bounds `want` ([`head_box`]).
    fn assert_box(what: &str, n: Arc<Node>, want: [f64; 3]) {
        let got = head_box(n).unwrap_or_else(|| panic!("{what}: a head"));
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.02), "{what}: {got:?}, not {want:?}");
    }

    #[test]
    fn live_geometry_effects_shape_the_head() {
        let whole = [6.0, -3.0, 3.0];
        let moved = || effect("distort.transform", json!({"moveH": 20.0}));
        assert_box("a moved wedge", with_effect(&wedge_at(-20.0), moved()), whole);
        assert_box("a moved group", with_effect(&art(vec![wedge_at(-20.0)]), moved()), whole);
        let mut moved_fill = (*wedge_at(-20.0)).clone();
        moved_fill.appearance.fill_mut().expect("a fill").effects.push(moved());
        assert_box("a moved fill", Arc::new(moved_fill), whole);
        // A quarter turn about the wedge's center: 6 long and 6 wide still, pointing across the line.
        let turned = with_effect(&wedge(), effect("distort.transform", json!({"rotate": 90.0})));
        assert_box("a turned wedge", turned.clone(), whole);
        let outline = |n| head("W", &art(vec![sample(), n])).expect("a head").path;
        assert_ne!(outline(turned), outline(wedge()));
        // The sample is read as its effect draws it too.
        let line = path(1, &[(-29.0, 0.0), (-16.0, 0.0)], false, (*sample().appearance).clone());
        let mut moved_stroke = (*line).clone();
        moved_stroke.appearance.stroke_mut().expect("a stroke").effects.push(moved());
        for (what, line) in [("on the line", with_effect(&line, moved())), ("on its stroke", Arc::new(moved_stroke))] {
            let h = head("W", &art(vec![line, wedge()])).unwrap_or_else(|| panic!("{what}: a head"));
            assert!((h.stop() - 4.0).abs() < 1e-6, "{what}: {}", h.stop());
        }
    }

    #[test]
    fn a_guide_takes_none_of_the_anchors_a_head_may_have() {
        let points = vec![(0.0, 0.0); MAX_ART_ANCHORS + 1];
        let mut dense = (*path(3, &points, false, Appearance::default())).clone();
        assert!(head("W", &art(vec![sample(), wedge(), Arc::new(dense.clone())])).is_none(), "too many anchors");
        if let NodeKind::Path { guide, .. } = &mut dense.kind {
            *guide = true;
        }
        assert!(head("W", &art(vec![sample(), wedge(), Arc::new(dense)])).is_some());
    }

    #[test]
    fn effects_that_draw_nothing_leave_a_head_and_others_make_none() {
        let mut hidden = effect("stylize.dropShadow", json!({}));
        assert!(head_box(with_effect(&wedge(), hidden.clone())).is_none(), "a shadow isn't part of a head");
        hidden.visible = false;
        assert_box("a hidden shadow", with_effect(&wedge(), hidden), [6.0, -3.0, 3.0]);
        // Copies with more anchors than a head's art may have.
        let teeth: Vec<(f64, f64)> = (0..MAX_ART_ANCHORS / 4).map(|i| (2.0 + i as f64 * 1e-4, f64::from(i as u32 % 2))).collect();
        let dense = path(3, &teeth, true, (*wedge().appearance).clone());
        let copied = |copies: u32| with_effect(&dense, effect("distort.transform", json!({"moveH": 1.0, "copies": copies})));
        assert!(with_effects_applied(&copied(0)).is_some_and(|n| n.appearance.effects.is_empty()));
        assert!(with_effects_applied(&copied(5)).is_none());
    }

    #[test]
    fn a_weightless_stroke_can_draw_through_its_effects() {
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        appearance.stroke_mut().expect("a stroke").effects.push(effect("rasterize", json!({"background": "white"})));
        let beside = |appearance| {
            let raster = path(3, &[(2.0, -3.0), (8.0, 0.0), (2.0, 3.0)], true, appearance);
            Arc::new(art(vec![wedge(), raster]))
        };
        assert!(head_box(beside(appearance.clone())).is_none());
        let group = Node { appearance: appearance.clone().into(), ..art(vec![wedge()]) };
        assert!(paints(&group));
        appearance.stroke_mut().expect("a stroke").opacity = 0.0;
        assert!(head_box(beside(appearance.clone())).is_none());
        assert!(paints(&Node { appearance: appearance.clone().into(), ..group.clone() }));
        appearance.stroke_mut().expect("a stroke").visible = false;
        assert!(!paints(&Node { appearance: appearance.clone().into(), ..group }));
        assert_box("a hidden stroke", beside(appearance), [6.0, -3.0, 3.0]);
    }

    #[test]
    fn a_hidden_strokes_effects_take_none_of_the_copy_limit() {
        let points: Vec<_> = (0..MAX_ART_ANCHORS / 4).map(|i| (i as f64, f64::from(i as u32 % 2))).collect();
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = appearance.stroke_mut().expect("a stroke");
        stroke.visible = false;
        stroke.effects.push(effect("distort.transform", json!({"moveH": 1.0, "copies": 5})));
        let dense = path(3, &points, false, appearance);
        assert_box("beside a hidden stroke with copies", Arc::new(art(vec![wedge(), dense])), [6.0, -3.0, 3.0]);
    }

    #[test]
    fn a_stroke_that_cannot_be_outlined_makes_no_head() {
        // Coincident profiled outlines exceed the sweep budget, even though the source fits.
        let corner = SubPath::polyline(&[Point::ZERO, Point::new(1.0, 0.0), Point::new(1.0, 1.0)], false);
        let path = PathData::new(vec![corner; 2048]);
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
        let stroke = appearance.stroke_mut().expect("a stroke");
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        let node = Arc::new(Node::path(NodeId(3), path, appearance));
        let symbol = art(vec![sample(), wedge(), node]);
        assert!(with_effects_applied(&symbol).is_some(), "the source paths fit");
        assert!(head("W", &symbol).is_none());
    }

    #[test]
    fn a_mask_of_white_shapes_cuts_the_head() {
        // The mask shows the wedge below the line, y down: the right of the way it points.
        let below = [6.0, 0.0, 3.0];
        let mask = |color| OpacityMask::new(block(5, (-30.0, 0.0), color), true);
        let whites =
            [("RGB", Color::WHITE), ("CMYK", Color::cmyk(0.0, 0.0, 0.0, 0.0)), ("gray", Color::gray(0.0)), ("Lab", Color::lab(100.0, 0.0, 0.0))];
        for (what, white) in whites {
            assert_box(what, masked(&wedge(), mask(white)), below);
        }
        let moved = effect("distort.transform", json!({"moveH": 20.0}));
        // A mask that shows the lower half of the wedge at `dx`, and nothing of it 20 to the side.
        let narrow = |dx: f64| {
            let corners = [(1.0 + dx, 0.0), (9.0 + dx, 0.0), (9.0 + dx, 10.0), (1.0 + dx, 10.0)];
            let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 1.0);
            OpacityMask::new(Arc::unwrap_or_clone(path(5, &corners, true, white)), true)
        };
        // A group's effect moves its members' masks with them, and an object's own leaves its mask.
        let group = art(vec![masked(&wedge_at(-20.0), narrow(-20.0))]);
        assert_box("a masked wedge in a moved group", with_effect(&group, moved.clone()), below);
        assert_box("a moved, masked wedge", with_effect(&masked(&wedge_at(-20.0), narrow(0.0)), moved), below);
        // The mask's own effect moves it down to where it shows the wedge below the line.
        let raised = with_effect(&block(5, (-30.0, -10.0), Color::WHITE), effect("distort.transform", json!({"moveV": 10.0})));
        assert_box("a mask with an effect", masked(&wedge(), OpacityMask { art: raised, ..mask(Color::WHITE) }), below);

        let multiplied = Node { blend: BlendMode::Multiply, ..block(5, (-30.0, 0.0), Color::WHITE) };
        let mut multiplied_fill = block(5, (-30.0, 0.0), Color::WHITE);
        multiplied_fill.appearance.fill_mut().expect("a fill").blend = BlendMode::Multiply;
        let cases = [
            ("a gray mask", mask(Color::gray(0.5))),
            ("a mask that shows what is outside it", OpacityMask { clip: false, ..mask(Color::WHITE) }),
            ("an inverted mask", OpacityMask { invert: true, ..mask(Color::WHITE) }),
            ("a mask blended with what is under it", OpacityMask::new(multiplied, true)),
            ("a mask with a blended white fill", OpacityMask::new(multiplied_fill, true)),
            ("a mask that hides all", OpacityMask::new(block(5, (9.0, 9.0), Color::WHITE), true)),
        ];
        for (what, mask) in cases {
            assert!(head_box(masked(&wedge(), mask)).is_none(), "{what}");
        }
    }

    #[test]
    fn nested_opacity_masks_stop_at_the_depth_limit() {
        let white = block(5, (-30.0, 0.0), Color::WHITE);
        let nested = |levels| {
            let mut mask = OpacityMask::new(white.clone(), true);
            for _ in 1..levels {
                mask.art = masked(&white, mask.clone());
            }
            masked(&wedge(), mask)
        };
        // The wedge is at depth 1, and each mask adds one level.
        assert_box("the deepest mask allowed", nested(MAX_DEPTH - 1), [6.0, 0.0, 3.0]);
        assert!(head_box(nested(MAX_DEPTH)).is_none(), "one mask too deep");
    }

    #[test]
    fn a_clip_group_cuts_the_head_to_its_clipping_path() {
        let clipped = |dx: f64, clip_paint: Appearance| {
            let mut clip = block(5, (-30.0, 0.0), Color::WHITE);
            clip.appearance = clip_paint.into();
            clip.set_clipping_path(true);
            Node::new(NodeId(6), NodeKind::Group { children: vec![Arc::new(clip), wedge_at(dx)], clip: true })
        };
        let below = [6.0, 0.0, 3.0];
        assert_box("a clip group", Arc::new(clipped(0.0, Appearance::default())), below);
        let moved = effect("distort.transform", json!({"moveH": 20.0}));
        // The clipping path moves with the group and still covers the wedge.
        assert_box("a moved clip group", with_effect(&clipped(-20.0, Appearance::default()), moved), below);
        // A painted clipping path is part of the head: from its left edge at −30 to its right edge at 10.
        let painted = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0);
        let b = head_box(Arc::new(clipped(0.0, painted))).expect("a head");
        assert!((b[0] - 40.0).abs() < 0.02 && (b[2] - 10.0).abs() < 0.02, "{b:?}");
    }

    /// Clip group of the wedge and the clipping path or group `clip`.
    fn clipped_by(mut clip: Node) -> Arc<Node> {
        clip.set_clipping_path(true);
        Arc::new(Node::new(NodeId(6), NodeKind::Group { children: vec![Arc::new(clip), wedge()], clip: true }))
    }

    #[test]
    fn a_clipping_path_uses_the_union_of_its_baked_pieces() {
        // The stroke's path clips below the line and the moved fill's path clips above it.
        let mut clip = block(5, (-30.0, 1.0), Color::WHITE);
        let fill = clip.appearance.fill_mut().expect("a fill");
        fill.paint = Paint::None;
        fill.effects.push(effect("distort.transform", json!({"moveV": -11.0})));
        let group = clipped_by(clip);
        let baked = with_effects_applied(&group).expect("the clip group with effects applied");
        assert!(baked.clipping_path().is_some_and(|c| c.extras().clip_pieces), "the fill and stroke bake to pieces");
        assert_box("both sides of the clip", group, [4.0, -3.0, 3.0]);
    }

    #[test]
    fn a_hidden_clipping_path_counts_toward_the_anchor_limit() {
        let points = vec![Point::ZERO; MAX_ART_ANCHORS];
        let dense = Node::path(NodeId(5), PathData::single(SubPath::polyline(&points, true)), Appearance::default());
        for clip in [Node { visible: false, ..dense.clone() }, Node { opacity: 0.0, ..dense }] {
            let symbol = art(vec![sample(), clipped_by(clip)]);
            assert!(with_effects_applied(&symbol).is_none(), "the clipping path and the rest exceed the anchor limit");
        }
    }

    #[test]
    fn a_guide_as_the_clipping_path_hides_the_clipped_art() {
        let mut guide = block(5, (-30.0, 0.0), Color::WHITE);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        guide.appearance.effects.push(effect("distort.transform", json!({"moveH": 1.0})));
        let group = clipped_by(guide);
        assert_box("only the wedge outside the clip group", Arc::new(art(vec![wedge_at(-3.0), group])), [6.0, -3.0, 3.0]);
    }

    #[test]
    fn an_even_odd_compound_clipping_path_keeps_its_hole() {
        let frame = Arc::new(block(5, (-30.0, -10.0), Color::WHITE));
        let hole = path(7, &[(-20.0, 0.0), (9.0, 0.0), (9.0, 5.0), (-20.0, 5.0)], true, Appearance::default());
        let clip = Node::new(NodeId(8), NodeKind::Compound { children: vec![frame, hole], rule: FillRule::EvenOdd });
        assert_box("the wedge above the hole", clipped_by(clip), [6.0, -3.0, 0.0]);
    }

    #[test]
    fn a_clipping_path_cuts_by_its_fill_rule_and_only_when_it_is_one_path() {
        // A frame around all and a hole below the line: under the even-odd rule the wedge above shows.
        let rect = |(x0, y0): (f64, f64), (x1, y1): (f64, f64)| {
            SubPath::polyline(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| Point::new(x, y)), true)
        };
        let outline = PathData::new(vec![rect((-30.0, -10.0), (10.0, 10.0)), rect((-20.0, 0.0), (9.0, 5.0))]);
        let framed = |rule| {
            let mut clip = Node::path(NodeId(5), outline.clone(), Appearance::default());
            if let NodeKind::Path { rule: own, .. } = &mut clip.kind {
                *own = rule;
            }
            clipped_by(clip)
        };
        assert_box("even-odd", framed(FillRule::EvenOdd), [6.0, -3.0, 0.0]);
        assert_box("nonzero", framed(FillRule::NonZero), [6.0, -3.0, 3.0]);
        let group = Node::group(NodeId(7), vec![Arc::new(block(5, (-30.0, 0.0), Color::WHITE))]);
        assert!(head_box(clipped_by(group)).is_none(), "a group as the clipping path");
        let points = vec![Point::ZERO; MAX_ART_ANCHORS];
        let dense = Node::path(NodeId(5), PathData::single(SubPath::polyline(&points, true)), Appearance::default());
        assert!(head_box(clipped_by(dense)).is_none(), "a clipping path with too many anchors");
    }

    #[test]
    fn art_that_does_not_show_rules_no_head_out() {
        let whole = [6.0, -3.0, 3.0];
        let teeth: Vec<(f64, f64)> = (0..MAX_ART_ANCHORS / 4).map(|i| (f64::from(i as u32) * 1e-4, f64::from(i as u32 % 2))).collect();
        let copies = effect("distort.transform", json!({"moveH": 1.0, "copies": 5}));
        let dense = with_effect(&path(3, &teeth, true, (*wedge().appearance).clone()), copies);
        let beside = |n: Node| Arc::new(art(vec![wedge(), Arc::new(n)]));
        assert!(head_box(beside((*dense).clone())).is_none(), "too many anchors in its copies");
        assert_box("hidden", beside(Node { visible: false, ..(*dense).clone() }), whole);
        assert_box("fully transparent", beside(Node { opacity: 0.0, ..(*dense).clone() }), whole);
        assert_box("a transparent block", beside(Node { opacity: 0.0, ..block(3, (8.5, -4.0), Color::BLACK) }), whole);
        // A mask with no art hides what it is on, a shadow too.
        let shadowed = with_effect(&wedge(), effect("stylize.dropShadow", json!({})));
        let hidden = masked(&art(vec![shadowed]), OpacityMask::new(Node::group(NodeId(8), vec![]), true));
        assert_box("an empty mask", beside((*hidden).clone()), whole);
        // A fill at 0% opacity beside the stroke of the sample, which an effect moves.
        let mut line = (*path(1, &[(-29.0, 0.0), (-16.0, 0.0)], false, (*sample().appearance).clone())).clone();
        let mut faint = (*block(9, (0.0, 0.0), Color::BLACK).appearance).clone();
        faint.fill_mut().expect("a fill").opacity = 0.0;
        line.appearance.items.retain(|i| !i.is_fill());
        line.appearance.stroke_mut().expect("a stroke").effects.push(effect("distort.transform", json!({"moveH": 20.0})));
        let fills: Vec<_> = faint.items.iter().filter(|i| i.is_fill()).cloned().collect();
        line.appearance.items.splice(0..0, fills);
        let h = head("W", &art(vec![Arc::new(line), wedge()])).expect("a head");
        assert!((h.stop() - 4.0).abs() < 1e-6, "{}", h.stop());
    }

    #[test]
    fn transparent_art_can_cut_a_head_with_pathfinder() {
        let block = Node { opacity: 0.0, ..block(3, (8.5, -4.0), Color::BLACK) };
        let moved = with_effect(&block, effect("distort.transform", json!({"moveH": -1.5})));
        let cut = with_effect(&art(vec![wedge(), moved]), effect("pathfinder.subtract", json!({})));
        // Subtract cuts the wedge at x = 7, leaving five of its original six units.
        assert_box("a wedge cut by a transparent block", cut, [5.0, -3.0, 3.0]);
    }

    #[test]
    fn transparent_art_in_a_knockout_group_makes_no_head() {
        let block = Arc::new(Node { opacity: 0.0, knockout_shape: false, ..block(3, (6.0, -4.0), Color::BLACK) });
        let group = |knockout| Arc::new(Node { knockout, ..art(vec![wedge(), block.clone()]) });
        assert_box("knockout off", group(Knockout::Off), [6.0, -3.0, 3.0]);
        assert!(head_box(group(Knockout::On)).is_none());
    }

    #[test]
    fn masked_art_in_a_knockout_group_makes_no_head() {
        let mask = || OpacityMask::new(block(5, (-30.0, 0.0), Color::WHITE), true);
        let group = |knockout| Arc::new(Node { knockout, ..art(vec![wedge(), masked(&wedge(), mask())]) });
        assert_box("no knockout", group(Knockout::Neutral), [6.0, -3.0, 3.0]);
        assert!(head_box(group(Knockout::On)).is_none());
        let symbol = Node { knockout: Knockout::On, ..art(vec![sample(), masked(&wedge(), mask())]) };
        assert!(head("W", &symbol).is_none(), "the symbol's group");
    }

    #[test]
    fn a_group_resolves_knockout_for_its_members_separately() {
        let mask = || OpacityMask::new(block(5, (-30.0, 0.0), Color::WHITE), true);
        let inner = |knockout| Node { knockout, ..Node::group(NodeId(7), vec![masked(&wedge(), mask())]) };
        let outer = |child| Arc::new(Node { knockout: Knockout::On, ..art(vec![child]) });
        assert_box("a masked member inside Off", outer(Arc::new(inner(Knockout::Off))), [6.0, 0.0, 3.0]);
        for knockout in [Knockout::On, Knockout::Neutral] {
            assert!(head_box(outer(Arc::new(inner(knockout)))).is_none(), "a masked member inside {knockout:?}");
        }

        let off = Node { knockout: Knockout::Off, ..Node::group(NodeId(7), vec![wedge()]) };
        let parent = |child| Arc::new(Node { knockout: Knockout::On, ..art(vec![wedge(), child]) });
        assert!(head_box(parent(masked(&off, mask()))).is_none(), "the parent knocks out with the group's unmasked shape");
        let by_opacity = Node { knockout_shape: true, ..off };
        assert_box("the parent knocks out with the masked shape", parent(masked(&by_opacity, mask())), [6.0, -3.0, 3.0]);
    }

    #[test]
    fn partly_transparent_or_masked_art_makes_no_head() {
        // The head would come in opaque and whole, with the bounds of the art.
        let half = |n: Arc<Node>| Arc::new(Node { opacity: 0.5, ..(*n).clone() });
        let mut faint_fill = (*wedge()).clone();
        let mut ap = (*faint_fill.appearance).clone();
        if let Some(f) = ap.fill_mut() {
            f.opacity = 0.5;
        }
        faint_fill.appearance = ap.into();
        // A gradient that fades out at its end, and the same one opaque.
        let fading = |opacity: f32| {
            let mut stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
            stops[1].opacity = opacity;
            let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let mut n = (*wedge()).clone();
            n.appearance = Appearance::basic(fill, Paint::None, 1.0).into();
            Arc::new(n)
        };
        assert!(head("W", &art(vec![sample(), fading(1.0)])).is_some(), "an opaque gradient");
        let mut masked = (*wedge()).clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask { art: sample(), clip: true, invert: false, disabled: false, linked: true }));
        let cases = [
            ("a gradient that fades out", art(vec![sample(), fading(0.0)])),
            ("a head at half opacity", art(vec![sample(), half(wedge())])),
            ("a fill at half opacity", art(vec![sample(), Arc::new(faint_fill)])),
            ("a group at half opacity", art(vec![sample(), half(Arc::new(art(vec![wedge()])))])),
            ("the art at half opacity", Node { opacity: 0.5, ..art(vec![sample(), wedge()]) }),
            ("a head with an opacity mask", art(vec![sample(), Arc::new(masked.clone())])),
        ];
        for (why, a) in cases {
            assert!(head("W", &a).is_none(), "{why}");
        }
        // A disabled mask isn't applied.
        masked.extras_mut().mask.as_mut().unwrap().disabled = true;
        assert!(head("W", &art(vec![sample(), Arc::new(masked)])).is_some());
    }
}
