//! Use Preview Bounds: objects measured as they are drawn, with geometry and projected 3D effects
//! and with inner stroke lobes trimmed when the preference is on.
//!
//! [`drawn_art`] gives an object whose geometry effects change what it draws as plain art. A path
//! or compound path is given as its effected geometry, and a fill or stroke with geometry effects
//! of its own paints its own geometry. Type, images, live objects and symbol instances are given as
//! their reshaped art ([`reshape`]), and a symbol instance is also given as its reshaped art when
//! its symbol's art has geometry effects. Groups and layers with geometry or Pathfinder effects of
//! their own, or with a fill or stroke of their own that has geometry effects or paints members
//! with geometry effects, are given as their evaluated art ([`evaluate_container`]). Blends,
//! envelopes and repeats whose objects have geometry effects are given as their evaluated art
//! ([`expanded_live_group`]), with each of those objects given as its own art. A clip group or
//! layer whose clipping path has strokes with geometry effects is given as that path's geometry
//! before its effects, which the renderer clips by, and those strokes as drawn. Fills and
//! strokes that paint nothing (hidden, or painted None) are left out. Extrude & Bevel, Revolve,
//! Inflate and Rotate are measured by the same projected vector art the renderer draws, with
//! any geometry effects after projection applied to that art. Strokes without brushes that lose
//! lobes are measured by their filled outlines after geometry effects, including in groups, live
//! objects and symbol instances. [`drawn_art`], which clicks and marquees use, leaves 3D effects unprojected
//! and keeps strokes as strokes. [`bounds_of`],
//! [`oriented_bounds`] and [`anchor_bounds`] measure the visual bounds of that art, strokes
//! included, where [`Document::bounds_of`], [`Document::oriented_bounds`] and
//! [`Selection::anchor_bounds`] measure the objects themselves. Raster effects (shadows, glows,
//! blurs) are not measured. In one object, the art of at most 4,096 symbol instances is measured
//! with its geometry and 3D effects and trimmed strokes, and the other instances in it are measured
//! without them.
//! [`bounds_of_with`], [`oriented_bounds_with`] and [`anchor_bounds_with`] measure as these do and,
//! for selection controls. They omit hidden group members and, with [`Measure::glyphs`], take
//! point type by the ink of its glyphs (Measure Type by Glyph Bounds).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Rect, Shape, union_opt};
use vectorcraft_doc::appearance::FillLayer;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind, OrientedBox, Selection, StrokeLayer, SymbolBoxes};

use crate::group::has_own_paint;
use crate::reshape::{geometry_effects, leaf_geometry};
use crate::stroke;
use crate::{
    GeomContext, apply_geometry_with, evaluate_container, expanded_live_group, has_geometry, has_item_geometry, has_pathfinder, has_revolve,
    has_solid, has_transform_art, needs_outline, outline_art, paints, reshape, revolve_art_in, solid_art_in,
};

/// Most symbol instances in one object whose art [`Drawn`] measures with geometry or 3D effects
/// or trimmed strokes: past it, the other instances in the object are measured without those.
const MAX_INSTANCES: usize = 4096;

/// The bounds of `ids`: with `preview`, their visual bounds as drawn ([`visual_bounds`]), else
/// their geometric bounds ([`Document::bounds_of`]).
pub fn bounds_of(doc: &Document, ids: &[NodeId], preview: bool) -> Option<Rect> {
    if !preview {
        return doc.bounds_of(ids, false);
    }
    let symbols = doc.symbol_boxes();
    let drawn = Drawn::new(&symbols);
    ids.iter().filter_map(|id| doc.node(*id)).fold(None, |acc, n| union_opt(acc, drawn.next().visual_bounds(n)))
}

/// The bounding box of `ids` square to their shared angle ([`Document::bbox_angle`]), measured as
/// [`bounds_of`] measures them: [`Document::oriented_bounds`] with `preview` false.
pub fn oriented_bounds(doc: &Document, ids: &[NodeId], preview: bool) -> Option<OrientedBox> {
    oriented_bounds_with(doc, ids, Measure { preview, glyphs: false })
}

/// With anchors selected with Direct Selection, the box around those anchors and the objects
/// selected whole, measured by [`bounds_of`]. `None` without any ([`Selection::anchor_bounds`]).
pub fn anchor_bounds(selection: &Selection, doc: &Document, preview: bool) -> Option<Rect> {
    if selection.anchors.is_empty() {
        return None;
    }
    union_opt(bounds_of(doc, &selection.whole(), preview), selection.anchors_box(doc))
}

/// How [`bounds_of_with`], [`oriented_bounds_with`] and [`anchor_bounds_with`] measure objects:
/// `preview` as in [`bounds_of`], and with `glyphs` (Preferences › Type › Measure Type by Glyph
/// Bounds), point type, horizontal or vertical, by the ink of its glyphs instead of its em box
/// ([`text_ink_in`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measure {
    pub preview: bool,
    pub glyphs: bool,
}

impl Measure {
    /// See [`by_glyphs`].
    fn by_glyphs(self, drawn: &Drawn, n: &Node) -> bool {
        self.glyphs
            && matches!(&n.kind, NodeKind::Text(t) if matches!(t.kind, vectorcraft_doc::TextKind::Point))
            && n.projection().is_none()
            && !(self.preview && drawn.needs_drawn_art(n, false, drawn.trim))
    }
}

/// Whether `m` measures `n` by the ink of its glyphs: point type, not in perspective, and with
/// `preview` only when no geometry effect changes what it draws.
pub fn by_glyphs(symbols: &SymbolBoxes, n: &Node, m: Measure) -> bool {
    m.by_glyphs(&Drawn::new(symbols), n)
}

/// [`bounds_of`] measured by `m` for selection controls, leaving out hidden members of groups.
pub fn bounds_of_with(doc: &Document, ids: &[NodeId], m: Measure) -> Option<Rect> {
    measure_selection(&doc.symbol_boxes(), ids, m, Affine::IDENTITY, false).ok().flatten()
}

/// Transformed geometry or preview effects exceeded the bounds measurement work limit.
#[derive(Clone, Copy, Debug)]
pub struct BoundsWorkLimit;

/// Measure page-aligned bounds for an exact size request. A fallback geometry box would give
/// the wrong scale, so report a work limit separately from an empty selection.
pub fn checked_bounds_of_with(doc: &Document, ids: &[NodeId], m: Measure) -> Result<Option<Rect>, BoundsWorkLimit> {
    measure_selection(&doc.symbol_boxes().with_exact_geometry(), ids, m, Affine::IDENTITY, true)
}

fn exact_page_bounds(doc: &Document, ids: &[NodeId], m: Measure) -> (Option<Rect>, bool) {
    let symbols = doc.symbol_boxes().with_exact_geometry();
    let bounds = measure_selection(&symbols, ids, m, Affine::IDENTITY, false).ok().flatten();
    (bounds, symbols.bounds_work_limit_hit())
}

/// A page-aligned readout and whether its bounds include a work-limit fallback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageBoundsReadout {
    pub rect: Rect,
    pub approximate: bool,
}

/// Measure the page readout using the sizing policy. At the work limit, return a marked
/// estimate that can miss edges of rebuilt geometry or effects.
pub fn page_bounds_readout_with(doc: &Document, ids: &[NodeId], m: Measure) -> Option<PageBoundsReadout> {
    let (bounds, approximate) = exact_page_bounds(doc, ids, m);
    bounds.map(|rect| PageBoundsReadout { rect, approximate })
}

fn measure_selection(symbols: &SymbolBoxes, ids: &[NodeId], m: Measure, frame: Affine, exact: bool) -> Result<Option<Rect>, BoundsWorkLimit> {
    let doc = symbols.document();
    let drawn = Drawn::new(symbols);
    ids.iter().filter_map(|id| doc.node(*id)).try_fold(None, |acc, n| {
        let bounds = measured_in(&drawn, n, frame, m);
        if exact && symbols.bounds_work_limit_hit() { Err(BoundsWorkLimit) } else { Ok(union_opt(acc, bounds)) }
    })
}

/// [`oriented_bounds`] measured by `m` for selection controls, leaving out hidden members of
/// groups, with cached art boxes as a fallback at the symbol work limit.
pub fn oriented_bounds_with(doc: &Document, ids: &[NodeId], m: Measure) -> Option<OrientedBox> {
    measure_oriented_bounds(doc, ids, m, false).ok().flatten()
}

/// Measure the oriented bounds for an exact size request, reporting when transformed symbol art
/// or effect expansion had to fall back to an estimate.
pub fn checked_oriented_bounds_with(doc: &Document, ids: &[NodeId], m: Measure) -> Result<Option<OrientedBox>, BoundsWorkLimit> {
    measure_oriented_bounds(doc, ids, m, true)
}

fn measure_oriented_bounds(doc: &Document, ids: &[NodeId], m: Measure, exact: bool) -> Result<Option<OrientedBox>, BoundsWorkLimit> {
    let angle = doc.bbox_angle(ids);
    let to_local = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    measure_selection(&doc.symbol_boxes().with_exact_geometry(), ids, m, to_local, exact).map(|bounds| bounds.map(|rect| OrientedBox { angle, rect }))
}

/// [`anchor_bounds`] with the objects selected whole measured by `m`.
pub fn anchor_bounds_with(selection: &Selection, doc: &Document, m: Measure) -> Option<Rect> {
    anchor_page_readout_with(selection, doc, m).map(|readout| readout.rect)
}

/// Measure selected anchors and whole objects for a size edit with Direct Selection.
pub fn checked_anchor_bounds_with(selection: &Selection, doc: &Document, m: Measure) -> Result<Option<Rect>, BoundsWorkLimit> {
    if selection.anchors.is_empty() {
        return Ok(None);
    }
    let objects = checked_bounds_of_with(doc, &selection.whole(), m)?;
    Ok(union_opt(objects, selection.anchors_box(doc)))
}

/// The Page readout for mixed Direct Selection, including exact or approximate whole-object
/// bounds and the selected anchors in page coordinates.
pub fn anchor_page_readout_with(selection: &Selection, doc: &Document, m: Measure) -> Option<PageBoundsReadout> {
    if selection.anchors.is_empty() {
        return None;
    }
    let (objects, approximate) = exact_page_bounds(doc, &selection.whole(), m);
    let rect = union_opt(objects, selection.anchors_box(doc))?;
    Some(PageBoundsReadout { rect, approximate })
}

/// The selection box of `n` in the frame `a` maps document coordinates to, with live layouts placed
/// in document space. Use Preview Bounds and point-type glyph bounds as [`Measure`] says. Hidden
/// members of groups do not contribute to this box.
pub fn bounds_in_with(symbols: &SymbolBoxes, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    measured_in(&Drawn::new(symbols), n, a, m)
}

/// See [`bounds_in_with`].
fn measured_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    if m.by_glyphs(drawn, n)
        && let NodeKind::Text(t) = &n.kind
        && let Some(r) = text_ink_in(t, a)
    {
        // The fills' and characters' strokes paint around the glyphs, as in `Node::visual_bounds`.
        let o = if m.preview { n.appearance.outset().max(t.char_paint_outset()) } else { 0.0 };
        return Some(r.inflate(o, o));
    }
    let art = if m.preview { drawn.next().drawn_art(n) } else { None };
    art.as_ref().unwrap_or(n).transform_bounds_in(drawn.symbols, a, m.preview)
}

/// The box of the ink of type `t`'s glyphs with its text space mapped by `a * t.xf`: the cached
/// ink ([`vectorcraft_doc::TextObject::ink`]) when that map keeps a rectangle square, else the
/// glyph outlines and the underline and strikethrough bars mapped point by point
/// ([`vectorcraft_text::envelope_ink`]). `None` when nothing draws (no text, only spaces without
/// underline or strikethrough, or glyphs without outlines).
pub fn text_ink_in(t: &vectorcraft_doc::TextObject, a: Affine) -> Option<Rect> {
    let m = a * t.xf;
    let [p, q, r, s, _, _] = m.as_coeffs();
    let square = (q.abs() <= 1e-12 && r.abs() <= 1e-12) || (p.abs() <= 1e-12 && s.abs() <= 1e-12);
    if square {
        let ink = match t.ink() {
            Some(ink) => ink,
            None => vectorcraft_text::envelope_ink(t, Affine::IDENTITY, None),
        };
        return ink.map(|i| m.transform_rect_bbox(i));
    }
    vectorcraft_text::envelope_ink(t, m, None)
}

/// The ink of type `t` laid out as `layout`, in text space: its glyphs
/// ([`vectorcraft_text::TextLayout::ink_bounds`]) and its underline and strikethrough bars
/// ([`vectorcraft_text::decorations`]), what [`text_ink_in`] measures. `None` when nothing draws.
pub fn laid_out_ink(layout: &vectorcraft_text::TextLayout, t: &vectorcraft_doc::TextObject) -> Option<Rect> {
    vectorcraft_text::decorations(layout, vectorcraft_text::FontDb::global(), t)
        .into_iter()
        .fold(layout.ink_bounds(), |acc, (_, bar)| union_opt(acc, Some(bar.bounding_box())))
}

/// The visual bounds of `n` as drawn after geometry effects, 3D projection and stroke trimming.
/// When the art needs no evaluation, use [`Node::visual_bounds_with`].
pub fn visual_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    Drawn::new(symbols).visual_bounds(n)
}

/// [`visual_bounds`] of `n` in the frame `a` maps document coordinates to.
pub fn bounds_in(symbols: &SymbolBoxes, n: &Node, a: Affine) -> Option<Rect> {
    Drawn::new(symbols).bounds_in(n, a)
}

/// `n` as plain art with the geometry effects in it applied, at every depth, symbol instances
/// measured by `symbols`, for clicks and marquees. Raster effects stay on the art. A group, layer or
/// intertwine without a clip is rebuilt with the drawn art of each member that has one. A clip group
/// or layer becomes a group of its clipping path without strokes and the drawn art of the path's
/// strokes, when they have one. 3D effects stay on the art unprojected, so each object in it keeps
/// its own id. Strokes stay as strokes for hit testing. `None` when no geometry effect in `n`
/// changes what it draws.
pub fn drawn_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    Drawn::without_3d(symbols).drawn_art(n)
}

/// Whether `n` is measured by art of its own with Use Preview Bounds, or an object in it is: a
/// geometry or 3D effect or stroke trimming can change what it draws. A symbol instance in `n`
/// counts when its placed art can have any of those changes.
pub fn draws_geometry(symbols: &SymbolBoxes, n: &Node) -> bool {
    let drawn = Drawn::new(symbols);
    drawn.needs_drawn_art(n, false, drawn.trim)
}

/// Whether a resize with Use Preview Bounds must measure the art at each trial scale.
pub fn draws_geometry_for_resize(symbols: &SymbolBoxes, n: &Node) -> bool {
    let drawn = Drawn::new(symbols);
    drawn.needs_drawn_art(n, true, drawn.trim)
}

/// The checks cached for each symbol during a measurement.
enum SymbolCheck {
    /// Whether the placed art needs evaluation with trimming on.
    Draws,
    /// Whether the placed art needs evaluation even with trimming off.
    Effects,
    /// Whether live content has a stroked curve.
    LiveCurves,
    /// Whether an envelope can bend any stroked segment in its content.
    LiveLines,
}

/// One measurement: cached checks for symbol art, and how many more instances can be measured
/// by their art in the current object ([`MAX_INSTANCES`]).
/// For [`drawn_art`], both 3D projection and stroke conversion are off.
struct Drawn<'s, 'd> {
    symbols: &'s SymbolBoxes<'d>,
    /// Results indexed by `SymbolCheck` for each symbol name.
    symbol_checks: RefCell<HashMap<String, [Option<bool>; 4]>>,
    left: Cell<usize>,
    three_d: bool,
    /// Whether to measure strokes that lose lobes by their outlines.
    trim: bool,
}

impl<'s, 'd> Drawn<'s, 'd> {
    fn new(symbols: &'s SymbolBoxes<'d>) -> Self {
        Drawn { symbols, symbol_checks: RefCell::default(), left: Cell::new(MAX_INSTANCES), three_d: true, trim: stroke::trims_inner_lobes() }
    }

    /// Plain art for clicks and marquees ([`drawn_art`]), with 3D and strokes left in place.
    fn without_3d(symbols: &'s SymbolBoxes<'d>) -> Self {
        Drawn { symbols, symbol_checks: RefCell::default(), left: Cell::new(MAX_INSTANCES), three_d: false, trim: false }
    }

    /// Whether `n` has a 3D effect of its own that this measurement projects.
    fn projects(&self, n: &Node) -> bool {
        self.three_d && (has_revolve(n) || has_solid(n))
    }

    /// Sets the count of instances left back to [`MAX_INSTANCES`], for the next object.
    fn next(&self) -> &Self {
        self.left.set(MAX_INSTANCES);
        self
    }

    fn charge_instance(&self) -> Option<()> {
        let Some(left) = self.left.get().checked_sub(1) else {
            self.symbols.mark_preview_work_limit();
            return None;
        };
        self.left.set(left);
        Some(())
    }

    /// See [`visual_bounds`].
    fn visual_bounds(&self, n: &Node) -> Option<Rect> {
        match self.drawn_art(n) {
            Some(art) => art.visual_bounds_with(self.symbols),
            None => n.visual_bounds_with(self.symbols),
        }
    }

    /// See [`bounds_in`].
    fn bounds_in(&self, n: &Node, a: Affine) -> Option<Rect> {
        if a == Affine::IDENTITY {
            return self.visual_bounds(n);
        }
        match self.drawn_art(n) {
            Some(art) => art.bounds_in_frame(self.symbols, a, true),
            None => n.bounds_in_frame(self.symbols, a, true),
        }
    }

    /// See [`drawn_art`]. For measurements, also project 3D and outline strokes that lose lobes.
    fn drawn_art(&self, n: &Node) -> Option<Node> {
        let own = if self.trim { stroke::with_trimmed_outline(|| self.drawn_own_art(n)) } else { self.drawn_own_art(n).map(|(art, _)| art) };
        own.or_else(|| self.clip_art(n).or_else(|| self.with_drawn_members(n)))
    }

    /// Evaluates the object's art and its members, with a flag when only trimming needed the evaluation.
    fn drawn_own_art(&self, n: &Node) -> Option<(Node, bool)> {
        let (mut art, trim_only) = self.own_art(n)?;
        // The art's members can still need evaluation: type's fills and strokes, the members of
        // an evaluated group, and the objects in a symbol's art, including their trimmed strokes.
        if let Some(m) = self.clip_art(&art).or_else(|| self.with_drawn_members(&art)) {
            art = m;
        }
        Some((art, trim_only))
    }

    /// See [`draws_geometry`]. Before a resize or symbol placement, any curved stroke can lose lobes.
    fn needs_drawn_art(&self, n: &Node, before_scaling: bool, trim: bool) -> bool {
        let mut found = false;
        n.walk(&mut |c| {
            found = found
                || self.projects(c)
                || match &c.kind {
                    NodeKind::SymbolInstance { symbol, .. } => !geometry_effects(c).is_empty() || self.instance_draws(c, symbol, trim),
                    _ => {
                        let trims_leaf = || {
                            let trimmable = |n: &Node| {
                                if before_scaling {
                                    n.appearance.items.iter().any(trimmable_stroke) && has_curve(n)
                                } else {
                                    lobe_strokes(n).next().is_some()
                                }
                            };
                            trimmable(c) || c.type_path_shape().as_ref().is_some_and(|frame| reshapes(frame) || trimmable(frame))
                        };
                        reshapes(c) || (trim && (self.live_strokes_can_trim(c) || container_stroke_can_trim(c) || trims_leaf()))
                    }
                };
        });
        found
    }

    /// Whether the symbol named `name` needs plain art, worked out once for each name.
    fn symbol_draws(&self, name: &str, trim: bool) -> bool {
        let check = if trim { SymbolCheck::Draws } else { SymbolCheck::Effects };
        self.symbol_check(name, check, || {
            (trim || self.symbols.has_effects(name)) && self.symbols.measure_art(name, |art| self.needs_drawn_art(art, true, trim)).unwrap_or(false)
        })
    }

    /// Cache each check once per symbol. Symbol art is read through `measure_art`, which rejects
    /// cyclic and overly deep symbol references before the check can recurse into them.
    fn symbol_check(&self, name: &str, check: SymbolCheck, measure: impl FnOnce() -> bool) -> bool {
        let index = check as usize;
        if let Some(result) = self.symbol_checks.borrow().get(name).and_then(|checks| checks[index]) {
            return result;
        }
        let result = measure();
        self.symbol_checks.borrow_mut().entry(name.to_string()).or_default()[index] = Some(result);
        result
    }

    /// Whether evaluating a live object could tighten a stroked curve or bend a stroked line.
    fn live_strokes_can_trim(&self, n: &Node) -> bool {
        let (children, bends_lines) = match &n.kind {
            NodeKind::Envelope { content, .. } => (content.as_slice(), true),
            NodeKind::Blend { children, .. } => (children.as_slice(), false),
            NodeKind::Repeat(r) => (r.repeated(), false),
            _ => return false,
        };
        children.iter().any(|child| self.live_content_has_stroke(child, bends_lines))
    }

    /// Whether live content has a trimmable stroke, including on type paths and in nested symbol art.
    fn live_content_has_stroke(&self, n: &Node, bends_lines: bool) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        n.try_walk(&mut |c| {
            let stroked = |n: &Node| n.appearance.items.iter().any(trimmable_stroke) && (bends_lines || has_curve(n));
            let symbol_stroked = || {
                let NodeKind::SymbolInstance { symbol, .. } = &c.kind else { return false };
                let check = if bends_lines { SymbolCheck::LiveLines } else { SymbolCheck::LiveCurves };
                has_stroke_override(c)
                    || self.symbol_check(symbol, check, || {
                        self.symbols.measure_art(symbol, |art| self.live_content_has_stroke(art, bends_lines)).unwrap_or(false)
                    })
            };
            if stroked(c) || container_stroke_can_trim(c) || c.type_path_shape().as_ref().is_some_and(stroked) || symbol_stroked() {
                Break(())
            } else {
                Continue(())
            }
        })
        .is_break()
    }

    /// Whether the placed art needs checking, including stroke paint supplied by the instance.
    fn instance_draws(&self, n: &Node, symbol: &str, trim: bool) -> bool {
        self.symbol_draws(symbol, trim) || (trim && has_stroke_override(n))
    }

    /// The plain art of `n` after geometry or 3D effects or stroke trimming, with a symbol instance's
    /// appearance overrides applied.
    /// A group or layer with fills or strokes of its own is evaluated around members with geometry
    /// effects or when its own strokes can lose lobes. Its fills and strokes paint the members'
    /// geometry before their effects. A blend, envelope or repeat whose objects have
    /// geometry effects or potentially trimmed strokes is evaluated as the renderer evaluates it
    /// ([`expanded_live_group`]). Its evaluated art keeps those objects' geometry effects.
    /// The flag is set when trimming is the only reason to use the evaluated art.
    /// `None` when no evaluation is needed, and for a symbol instance past [`MAX_INSTANCES`].
    fn own_art(&self, n: &Node) -> Option<(Node, bool)> {
        let doc = Some(self.symbols.document());
        // A symbol instance with a 3D effect of its own counts toward MAX_INSTANCES before its art is built.
        let counted = matches!(n.kind, NodeKind::SymbolInstance { .. }) && self.projects(n);
        if counted {
            self.charge_instance()?;
        }
        if self.three_d
            && let Some(art) = revolve_art_in(doc, n).or_else(|| solid_art_in(doc, n))
        {
            // The builders retain later geometry on the projected group. Measure it after that
            // geometry too; item-level effects are handled by the ordinary member traversal.
            return Some((self.own_art(&art).map_or(art, |(art, _)| art), false));
        }
        let inner = |trim| n.children().is_some_and(|ch| ch.iter().any(|c| self.needs_drawn_art(c, false, trim)));
        let required = |art: Option<Node>| art.map(|art| (art, false));
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                let needed = reshapes(n) || (has_own_paint(n) && inner(false));
                if needed || (self.trim && (container_stroke_can_trim(n) || (has_own_paint(n) && inner(true)))) {
                    evaluate_container(doc, n).map(|art| (art, !needed))
                } else {
                    None
                }
            }
            // A Transform effect that copies with a gradient, scales strokes or moves patterns makes
            // objects of their own, as the renderer draws them.
            NodeKind::Path { .. } | NodeKind::Compound { .. } if has_transform_art(n) => required(reshape(doc, n, None)),
            NodeKind::Path { .. } | NodeKind::Compound { .. } if reshapes(n) => required(path_art(n)),
            NodeKind::Path { .. } | NodeKind::Compound { .. } if self.trim => trimmed_path_art(n).map(|art| (art, true)),
            NodeKind::SymbolInstance { symbol, xf } => {
                let needed = !geometry_effects(n).is_empty() || self.instance_draws(n, symbol, false);
                if !(needed || self.trim && self.instance_draws(n, symbol, true)) {
                    return None;
                }
                if !counted {
                    self.charge_instance()?;
                }
                let art = self.symbols.measure_art(symbol, Arc::clone)?;
                // Paint overrides can remove a projected surface or change its stroke outline, and so
                // can scaled art strokes.
                let art = if n.extras().symbol_overrides.is_empty() && !vectorcraft_doc::symbol_overrides::scales_art_strokes(n) {
                    art
                } else {
                    Arc::new(vectorcraft_doc::symbol_overrides::dynamic_art(&art, n))
                };
                if needed {
                    return required(reshape(doc, n, Some(&*art)).or_else(|| outline_art(doc, n, Some(&*art))));
                }
                // Perspective and row geometry still reshape the placed art before trimming.
                if (n.projection().is_some() || has_item_geometry(n))
                    && let Some(art) = reshape(doc, n, Some(&*art))
                {
                    return Some((art, true));
                }
                let placed = self.symbols.document().place_symbol_art(symbol, &art, *xf)?;
                let mut placed = Node::group(n.id, vec![Arc::new(placed)]);
                placed.visible = n.visible;
                Some((placed, true))
            }
            _ if reshapes(n) => required(reshape(doc, n, None)),
            NodeKind::Text(_) if self.trim => self.trimmed_type_path_art(n).map(|art| (art, true)),
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {
                let needed = inner(false);
                (needed || (self.trim && (self.live_strokes_can_trim(n) || inner(true)))).then(|| (expanded_live_group(doc, n), !needed))
            }
            _ => None,
        }
    }

    /// Text with its painted type path measured separately, applying the frame's geometry effects.
    fn trimmed_type_path_art(&self, n: &Node) -> Option<Node> {
        let frame = self.drawn_art(&n.type_path_shape()?)?;
        let mut text = n.clone();
        let NodeKind::Text(t) = &mut text.kind else { return None };
        t.type_path_paint = None;
        Some(Node::group(n.id, vec![Arc::new(frame), Arc::new(text)]))
    }

    /// `n`, a group, layer or intertwine without a clip, with each member that has a
    /// [`Self::drawn_art`] replaced by it. `None` for any other object and when no member has one.
    fn with_drawn_members(&self, n: &Node) -> Option<Node> {
        if n.clips() || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. }) {
            return None;
        }
        let drawn: Vec<(usize, Node)> = n.children()?.iter().enumerate().filter_map(|(i, c)| Some((i, self.drawn_art(c)?))).collect();
        if drawn.is_empty() {
            return None;
        }
        let mut m = n.clone();
        let children = m.children_mut()?;
        for (i, mut c) in drawn {
            if let Some(slot) = children.get_mut(i) {
                // Generating preview art cannot reveal a hidden member.
                c.visible &= slot.visible;
                *slot = Arc::new(c);
            }
        }
        Some(m)
    }

    /// Clip group or layer `n` as its clipping path's strokes draw it: a group of the clipping path
    /// without its strokes, measured as the region it clips to, and its strokes ([`Node::clip_paint`])
    /// as their [`Self::drawn_art`]. The renderer clips by the clipping path's geometry before its
    /// geometry effects ([`crate::clip_outline`]) and paints the path's fills inside that region and
    /// its strokes over the clipped art, unclipped. Frame paint stays behind the clip. Unchanged
    /// paint parts remain alongside reshaped parts. `None` for any other object, when the clipping
    /// path is hidden or when neither its frame nor its strokes needs plain art.
    fn clip_art(&self, n: &Node) -> Option<Node> {
        if !n.clips() {
            return None;
        }
        let clip = n.children()?.first().filter(|c| c.visible)?;
        let paint = clip.clip_paint();
        let background = paint.background.as_ref().and_then(|part| self.drawn_art(part));
        let strokes = paint.stroke.as_ref().and_then(|part| self.drawn_art(part));
        if background.is_none() && strokes.is_none() {
            return None;
        }
        let background = background.or(paint.background).map(Arc::new);
        let strokes = strokes.or(paint.stroke).map(Arc::new);
        Some(Node::group(n.id, background.into_iter().chain(std::iter::once(Arc::new(unstroked(clip)))).chain(strokes).collect()))
    }
}

/// Whether an appearance item is a painted stroke that can be trimmed.
fn trimmable_stroke(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Stroke(st) if st.brush.is_none() && st.width.is_finite() && paints(item))
}

/// Whether a path or compound path has a curved segment.
fn has_curve(n: &Node) -> bool {
    let curved = |p: &PathData| p.subpaths.iter().any(|sp| (0..sp.segment_count()).any(|i| !sp.segment_is_line(i)));
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => curved(path),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).any(curved),
        _ => false,
    }
}

/// Whether an instance supplies visible stroke paint to its symbol art.
fn has_stroke_override(n: &Node) -> bool {
    n.extras().symbol_overrides.iter().any(|o| o.stroke.as_ref().is_some_and(|paint| !paint.is_none()))
}

/// Whether a group's or layer's own stroke can trim a curve in its members. Text supplies glyph
/// outlines, and live objects can produce curves from straight sources. Check the stroke paths
/// built by [`evaluate_container`] for actual trimming in [`Drawn::drawn_own_art`], sharing that
/// evaluation with measurement.
fn container_stroke_can_trim(n: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};

    has_own_paint(n)
        && n.appearance.items.iter().any(trimmable_stroke)
        && n.try_walk(&mut |c| {
            if has_curve(c) || (c.visible && (matches!(c.kind, NodeKind::Text(_)) || vectorcraft_doc::live::is_live(c))) {
                Break(())
            } else {
                Continue(())
            }
        })
        .is_break()
}

/// Indices and layers of the painted, brushless strokes that lose an inner lobe.
fn lobe_strokes(n: &Node) -> impl Iterator<Item = (usize, &StrokeLayer)> {
    let mut path = None;
    n.appearance.items.iter().enumerate().filter_map(move |(i, item)| {
        let AppearanceItem::Stroke(st) = item else { return None };
        if !trimmable_stroke(item) || n.is_guide() {
            return None;
        }
        let bp = path.get_or_insert_with(|| has_curve(n).then(|| n.stroke_path()).flatten()).as_ref()?;
        stroke::loses_inner_lobe(bp, st).then_some((i, st))
    })
}

/// A path or compound path with the strokes that lose lobes replaced by filled outlines.
/// Geometry effects are handled by [`path_art`] before its pieces reach this function.
/// Strokes that cannot be trimmed keep their conservative bounds.
fn trimmed_path_art(n: &Node) -> Option<Node> {
    let mut strokes = lobe_strokes(n).peekable();
    strokes.peek()?;
    let (path, rule) = leaf_geometry(n)?;
    let mut plain = n.clone();
    let mut pieces = Vec::new();
    plain.appearance.items.clear();
    for (i, item) in n.appearance.items.iter().enumerate() {
        if let Some((_, st)) = strokes.next_if(|(index, _)| *index == i)
            && let Some(region) = stroke::with_trimmed_outline(|| Some((stroke::outline_region(&path, rule, st), true)))
        {
            let fill = AppearanceItem::Fill(FillLayer::new(item.paint().clone()));
            let ap = Appearance { items: vec![fill], ..Appearance::default() };
            pieces.push(Arc::new(Node::path(n.id, region, ap)));
        } else {
            plain.appearance.items.push(item.clone());
        }
    }
    if pieces.is_empty() {
        return None;
    }
    if plain.appearance.items.iter().any(paints) {
        pieces.push(Arc::new(plain));
    }
    Some(Node::group(n.id, pieces))
}

/// Clipping path `clip` without its strokes or its characters' strokes.
fn unstroked(clip: &Node) -> Node {
    let mut n = clip.clone();
    n.appearance.items.retain(AppearanceItem::is_fill);
    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint = None;
        for r in &mut t.runs {
            r.style.stroke = Paint::None;
        }
    }
    n
}

/// Whether `n` itself has a geometry effect that [`Drawn::own_art`] applies, its own or one of its
/// fill's or stroke's (a group or layer: also a Pathfinder effect; a symbol instance: only its own).
fn reshapes(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            has_pathfinder(n) || !geometry_effects(n).is_empty() || n.appearance.items.iter().any(|i| paints(i) && has_geometry(i.effects()))
        }
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| paints(i) && has_geometry(i.effects()))
        }
        _ => needs_outline(n) && (!geometry_effects(n).is_empty() || has_item_geometry(n)),
    }
}

/// Path or compound path `n` as a group of paths: its geometry after its own geometry effects
/// painted by its fills and strokes without geometry effects, and that geometry after the
/// geometry effects of each other fill or stroke that paints, painted by that fill or stroke, as
/// the renderer draws them. The first path is left out when only fills or strokes with geometry
/// effects paint. The paths keep `n`'s id and fill rule and carry no effects.
fn path_art(n: &Node) -> Option<Node> {
    let (path, rule) = leaf_geometry(n)?;
    let ctx = GeomContext::of(n);
    let g = apply_geometry_with(&n.appearance.effects, &path, path.bounds().unwrap_or_default(), &ctx);
    let piece = |geometry: PathData, items: Vec<AppearanceItem>| {
        let mut ap: Appearance = (*n.appearance).clone();
        ap.items = items;
        ap.effects.clear();
        for i in &mut ap.items {
            i.effects_mut().clear();
        }
        let mut p = Node::path(n.id, geometry, ap);
        if let NodeKind::Path { rule: r, .. } = &mut p.kind {
            *r = rule;
        }
        Arc::new(p)
    };
    let (own, plain): (Vec<&AppearanceItem>, Vec<&AppearanceItem>) = n.appearance.items.iter().partition(|i| paints(i) && has_geometry(i.effects()));
    let mut pieces = vec![];
    if own.is_empty() || plain.iter().any(|i| paints(i)) {
        pieces.push(piece(g.clone(), plain.into_iter().cloned().collect()));
    }
    let bounds = g.bounds().unwrap_or_default();
    for item in own {
        let geometry = apply_geometry_with(item.effects(), &g, bounds, &ctx.item(item));
        pieces.push(piece(geometry, vec![item.clone()]));
    }
    Some(Node::group(n.id, pieces))
}

/// Tests for measuring trimmed strokes.
#[cfg(test)]
mod tests {
    use super::*;

    /// Thin curves keep their usual bounds, and wide curves in symbols still leave area text measured by its frame.
    #[test]
    fn untrimmed_curves_keep_the_preview_bounds() {
        use craft_geom::{Point, shapes};
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{CharStyle, EnvelopeKind, RepeatKind, RepeatSpec, Symbol, TextKind, TextObject};

        let frame = Rect::new(0.0, 0.0, 300.0, 200.0);
        let mut text = TextObject::point(Point::ZERO, "Area text", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(frame) };
        let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
        let curve = shapes::ellipse(Rect::new(70.0, 50.0, 100.0, 80.0));
        let ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.5);
        let path = Arc::new(Node::path(NodeId(2), curve.clone(), ap.clone()));
        let wide = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 80.0);
        let wide_path = Arc::new(Node::path(NodeId(9), curve, wide));
        let art = Node::group(NodeId(3), vec![text.clone(), path.clone()]);
        let wide_group = Node::group(NodeId(10), vec![text, wide_path]);
        let mut doc = Document::new(400.0, 300.0);
        doc.symbols.push(Symbol { name: "Area text and curve".into(), art: Arc::new(art), dynamic: false });
        doc.symbols.push(Symbol { name: "Area text and wide curve".into(), art: Arc::new(wide_group), dynamic: false });
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Area text and curve".into(), xf: Affine::IDENTITY });
        let wide_instance = Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: "Area text and wide curve".into(), xf: Affine::IDENTITY });
        let mut group = Node::group(NodeId(12), vec![Arc::new(instance.clone()), path.clone()]);
        group.appearance = ap.into();
        let envelope = Node::new(
            NodeId(5),
            NodeKind::Envelope {
                content: vec![path.clone()],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        );
        let mut other = (*path).clone();
        other.id = NodeId(6);
        other.transform(Affine::translate((70.0, 10.0)), false);
        let blend = Node::new(NodeId(7), NodeKind::Blend { children: vec![path.clone(), Arc::new(other)], spec: Default::default() });
        let repeat =
            Node::new(NodeId(8), NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Mirror { angle: 35.0, center: Point::ZERO }, source: vec![path] }));
        let symbols = doc.symbol_boxes();
        assert_eq!(stroke::with_trim_inner_lobes(false, || visual_bounds(&symbols, &instance)), Some(frame));
        stroke::with_trim_inner_lobes(true, || {
            assert!(Drawn::new(&symbols).drawn_art(&wide_instance).is_some());
            assert_eq!(visual_bounds(&symbols, &wide_instance), Some(frame));
        });
        for n in [instance, group, envelope, blend, repeat] {
            for a in [Affine::IDENTITY, Affine::rotate(0.5)] {
                let original = stroke::with_trim_inner_lobes(false, || bounds_in(&symbols, &n, a));
                let trimmed = stroke::with_trim_inner_lobes(true, || bounds_in(&symbols, &n, a));
                assert_eq!(trimmed, original, "{}", n.id.0);
            }
        }
    }

    /// An envelope whose top mesh edge approximates a quarter circle of radius 30.
    fn tight_envelope(id: NodeId, content: Arc<Node>) -> Node {
        use craft_geom::{Point, Vec2};
        use vectorcraft_doc::live::EnvelopeKind;

        let r = 30.0 * std::f64::consts::FRAC_1_SQRT_2;
        let h = r * (4.0 / 3.0) * (std::f64::consts::PI / 8.0).tan();
        let (start, end) = (Point::new(r, -r), Point::new(r, r));
        let (across, down) = (Vec2::new(h, h), Vec2::new(10.0, 0.0));
        let z = Vec2::ZERO;
        Node::new(
            id,
            NodeKind::Envelope {
                content: vec![content],
                kind: Box::new(EnvelopeKind::Mesh {
                    rows: 1,
                    cols: 1,
                    points: vec![start, end, start + down, end + down],
                    handles: vec![
                        [across, z, down / 3.0, z],
                        [z, Vec2::new(h, -h), down / 3.0, z],
                        [across, z, z, -down / 3.0],
                        [z, Vec2::new(h, -h), z, -down / 3.0],
                    ],
                }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        )
    }

    /// An envelope can bend a straight stroke inside nested symbol art enough to trim it.
    #[test]
    fn preview_bounds_trim_an_enveloped_symbol_stroke() {
        use craft_geom::BezPath;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{LineCap, Symbol};

        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Nested".into(), xf: Affine::IDENTITY });
        let source = instance.geometric_bounds().unwrap();
        let mut line = BezPath::new();
        line.move_to((source.x0, source.y0));
        line.line_to((source.x1, source.y0));
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
        appearance.stroke_mut().unwrap().cap = LineCap::Butt;
        let line = Node::path(NodeId(2), PathData::from_bezpath(&line), appearance);
        let nested = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY });
        let mut doc = Document::new(400.0, 300.0);
        doc.symbols.push(Symbol { name: "Nested".into(), art: Arc::new(nested), dynamic: false });
        doc.symbols.push(Symbol { name: "Line".into(), art: Arc::new(line), dynamic: false });
        let envelope = tight_envelope(NodeId(4), Arc::new(instance));
        let symbols = doc.symbol_boxes();
        let (expanded, untrimmed, estimate) = stroke::with_trim_inner_lobes(false, || {
            let expanded = expanded_live_group(Some(&doc), &envelope);
            let untrimmed = visual_bounds(&symbols, &expanded).unwrap();
            (expanded, untrimmed, visual_bounds(&symbols, &envelope))
        });
        stroke::with_trim_inner_lobes(true, || {
            let trimmed = visual_bounds(&symbols, &expanded).unwrap();
            assert!(trimmed.x0 > untrimmed.x0);
            assert_ne!(Some(trimmed), estimate);
            assert_eq!(visual_bounds(&symbols, &envelope), Some(trimmed));
        });
    }

    /// A container's own stroke trims where its envelope bends a straight source path.
    #[test]
    fn preview_bounds_trim_a_group_stroke_around_an_envelope() {
        use craft_geom::BezPath;
        use vectorcraft_doc::{LineCap, color::Color};

        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));
        let source = Node::path(NodeId(1), PathData::from_bezpath(&line), Appearance::default());
        let envelope = tight_envelope(NodeId(2), Arc::new(source));
        let mut group = Node::group(NodeId(3), vec![Arc::new(envelope)]);
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
        appearance.stroke_mut().unwrap().cap = LineCap::Butt;
        group.appearance = appearance.into();

        let doc = Document::new(400.0, 300.0);
        let symbols = doc.symbol_boxes();
        let (evaluated, untrimmed, evaluated_untrimmed) = stroke::with_trim_inner_lobes(false, || {
            let evaluated = evaluate_container(Some(&doc), &group).unwrap();
            let evaluated_untrimmed = visual_bounds(&symbols, &evaluated).unwrap();
            (evaluated, visual_bounds(&symbols, &group).unwrap(), evaluated_untrimmed)
        });
        stroke::with_trim_inner_lobes(true, || {
            assert!(draws_geometry(&symbols, &group));
            let trimmed = visual_bounds(&symbols, &group).unwrap();
            assert!(trimmed.x0 > untrimmed.x0);
            assert!(trimmed.x0 > evaluated_untrimmed.x0);
            assert_eq!(Some(trimmed), visual_bounds(&symbols, &evaluated));
        });
    }

    /// A container's own stroke can trim around the curves of a glyph outline.
    #[test]
    fn preview_bounds_trim_a_group_stroke_around_text() {
        use craft_geom::Point;
        use vectorcraft_doc::{CharStyle, TextObject, color::Color};

        // Load the default face even when the text crate is built without bundled fonts.
        vectorcraft_text::FontDb::global().add_font(include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
        let style = CharStyle { size: 40.0, ..Default::default() };
        let text = TextObject::point(Point::new(100.0, 100.0), "O", style);
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let mut group = Node::group(NodeId(2), vec![Arc::new(text)]);
        group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0).into();

        let doc = Document::new(400.0, 300.0);
        let symbols = doc.symbol_boxes();
        let untrimmed = stroke::with_trim_inner_lobes(false, || visual_bounds(&symbols, &group).unwrap());
        stroke::with_trim_inner_lobes(true, || {
            let evaluated = evaluate_container(Some(&doc), &group).unwrap();
            let trimmed = visual_bounds(&symbols, &group).unwrap();
            assert_eq!(Some(trimmed), visual_bounds(&symbols, &evaluated));
            assert_eq!(trimmed.union(untrimmed), untrimmed);
            assert_ne!(trimmed, untrimmed);
        });
    }

    /// A painted type path supplies curves to live art and straight segments to an envelope.
    #[test]
    fn live_content_checks_painted_type_path_strokes() {
        use craft_geom::{BezPath, Point};
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};

        let doc = Document::new(400.0, 300.0);
        let symbols = doc.symbol_boxes();
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((30.0, 0.0));
        stroke::with_trim_inner_lobes(true, || {
            let drawn = Drawn::new(&symbols);
            for curved in [false, true] {
                if curved {
                    path.quad_to((40.0, 10.0), (30.0, 20.0));
                }
                let mut text = TextObject::point(Point::ZERO, "Type on a path", CharStyle::default());
                text.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
                text.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 30.0)));
                let n = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
                assert!(drawn.live_content_has_stroke(&n, true));
                assert_eq!(drawn.live_content_has_stroke(&n, false), curved);
            }
        });
    }

    /// A trimmed type path contributes its outline alongside the text's own bounds.
    #[test]
    fn a_trimmed_type_path_keeps_the_text_bounds() {
        use craft_geom::{BezPath, Point, kurbo};
        use vectorcraft_doc::{CharStyle, LineCap, TextKind, TextObject};

        let center = Point::new(200.0, 150.0);
        let mut path = BezPath::new();
        let angle = std::f64::consts::FRAC_PI_4;
        path.move_to(center + (30.0 * angle.cos(), -30.0 * angle.sin()));
        kurbo::Arc::new(center, (30.0, 30.0), -angle, 2.0 * angle, 0.0).to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
        let mut st = StrokeLayer::new(Paint::solid(vectorcraft_doc::color::Color::BLACK), 150.0);
        st.cap = LineCap::Butt;
        let mut t = TextObject::point(Point::ZERO, "Type on a path", CharStyle::default());
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(t.clone())));
        let mut painted = text.clone();
        t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Stroke(st.clone())], ..Default::default() }));
        painted.kind = NodeKind::Text(Box::new(t));

        let d = Document::new(400.0, 300.0);
        let symbols = d.symbol_boxes();
        let frame = painted.type_path_shape().unwrap();
        stroke::with_trim_inner_lobes(true, || {
            assert!(draws_geometry(&symbols, &painted));
            let measure = |n: &Node, text: &Node, a| {
                let frame_bounds = bounds_in(&symbols, &frame, a);
                let text_bounds = text.bounds_in(&symbols, a, true);
                assert_eq!(bounds_in(&symbols, n, a), union_opt(frame_bounds, text_bounds));
            };
            measure(&painted, &text, Affine::IDENTITY);
            assert!(visual_bounds(&symbols, &painted).unwrap().x0 > painted.visual_bounds_with(&symbols).unwrap().x0);

            let mut text = text;
            let item = AppearanceItem::Stroke(StrokeLayer::new(st.paint, 200.0));
            text.appearance.items.push(item.clone());
            painted.appearance.items.push(item);
            measure(&painted, &text, Affine::rotate(0.5));

            let NodeKind::Text(t) = &mut painted.kind else { panic!("not text") };
            let frame_paint = t.type_path_paint.as_deref_mut().unwrap();
            frame_paint.stroke_mut().unwrap().effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveH": 180.0}),
                visible: true,
            });
            let moved_frame = painted.type_path_shape().unwrap();
            assert!(visual_bounds(&symbols, &moved_frame).unwrap().x1 > visual_bounds(&symbols, &frame).unwrap().x1);
            assert_eq!(visual_bounds(&symbols, &painted), union_opt(visual_bounds(&symbols, &moved_frame), visual_bounds(&symbols, &text)));
        });
    }

    /// An inside stroke on coincident even-odd contours has an empty region and keeps its conservative bounds.
    #[test]
    fn an_empty_trimmed_outline_keeps_the_original_bounds() {
        use craft_geom::{FillRule, shapes::ellipse};
        use vectorcraft_doc::{StrokeAlign, color::Color};

        let mut path = ellipse(Rect::new(10.0, 10.0, 70.0, 70.0));
        path.subpaths.extend(path.subpaths.clone());
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
        st.align = StrokeAlign::Inside;
        let mut n = Node::new(NodeId(1), NodeKind::Path { path: path.clone(), rule: FillRule::EvenOdd, live: None, clipping: false, guide: false });
        n.appearance.items.push(AppearanceItem::Stroke(st.clone()));

        let d = Document::new(100.0, 100.0);
        let symbols = d.symbol_boxes();
        stroke::with_trim_inner_lobes(true, || {
            assert!(stroke::loses_inner_lobe(&path.to_bezpath(), &st));
            assert!(stroke::outline_region(&path, FillRule::EvenOdd, &st).is_empty());
            assert!(trimmed_path_art(&n).is_none());
            let original = n.visual_bounds_with(&symbols);
            assert!(original.is_some());
            assert_eq!(visual_bounds(&symbols, &n), original);
            let a = Affine::rotate(0.5);
            assert_eq!(bounds_in(&symbols, &n, a), n.bounds_in(&symbols, a, true));
        });
    }
}
