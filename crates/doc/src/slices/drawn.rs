//! Where the objects around an object draw it.

use std::cell::{Cell, OnceCell};
use std::sync::Arc;

use craft_geom::{Affine, Rect};

use crate::brush_room::Reshaping;
use crate::image_quad::max_stretch;
use crate::live::{EnvelopeMap, envelope_part_box, max_outset_enveloped, max_outset_reshaped};
use crate::pattern::{CopySpan, art_size, keeps_axes, most_turned_excess};
use crate::{Node, NodeKind, SymbolBoxes, owns_members_appearance};

/// The most size ([`art_size`]) of the copies that are made to measure one slice. Copies past it are
/// measured by the turned box of their art, grown to cover any new layout.
const MAX_COPIED_SIZE: usize = 1 << 14;
/// The least size a copy counts as, for the layout of the Repeats in it.
const MIN_COPY_SIZE: usize = 1 << 8;

/// An object that holds the measured one, with what measuring the objects in it shares.
pub(super) struct Around<'a> {
    pub(super) node: &'a Arc<Node>,
    /// Which of the node's children is, or holds, the measured object.
    pub(super) child: usize,
    /// The map of an envelope: `None` when its content has no bounds.
    map: OnceCell<Option<EnvelopeMap<'a>>>,
    /// The copies of a Repeat.
    copies: OnceCell<Vec<CopySpan>>,
    /// The whole box of a Repeater whose boundary distorts its copies.
    distorted_box: OnceCell<Option<Rect>>,
}

impl<'a> Around<'a> {
    pub(super) fn new(node: &'a Arc<Node>, child: usize) -> Self {
        Self { node, child, map: OnceCell::new(), copies: OnceCell::new(), distorted_box: OnceCell::new() }
    }

    /// Can the node draw its children somewhere else than where they are?
    fn moves_children(&self) -> bool {
        matches!(self.node.kind, NodeKind::Envelope { .. } | NodeKind::Repeat(_))
    }
}

/// What measuring one slice shares.
struct Measure<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    /// The rest of [`MAX_COPIED_SIZE`].
    left: Cell<usize>,
}

impl Measure<'_, '_> {
    /// Takes the size of one copy of `n` from what is left. `false` when there is too little.
    fn takes(&self, n: &Node) -> bool {
        let rest = self.left.get().checked_sub(art_size(n).max(MIN_COPY_SIZE));
        if let Some(rest) = rest {
            self.left.set(rest);
        }
        rest.is_some()
    }
}

/// Where an object is drawn.
#[derive(Clone, Copy)]
struct Drawn {
    /// Its box, with the strokes that bend with it.
    art: Rect,
    /// The box that the outlines of clipped Repeaters keep it in.
    clip: Option<Rect>,
    /// How far the strokes that are not in `art` reach past it.
    reach: f64,
}

impl Drawn {
    /// The box of the art and its strokes. `None` when nothing of it is in the clip.
    fn bounds(&self) -> Option<Rect> {
        let art = self.art.inflate(self.reach, self.reach);
        self.clip.map_or(Some(art), |clip| shared(art, clip))
    }

    /// This with its boxes made by `place`.
    fn placed(self, place: impl Fn(Rect) -> Rect) -> Self {
        Self { art: place(self.art), clip: self.clip.map(place), ..self }
    }

    /// The box that holds this and `other`, which draw the same object.
    fn union(self, other: Self) -> Self {
        let clip = self.clip.zip(other.clip).map(|(a, b)| a.union(b));
        Self { art: self.art.union(other.art), clip, reach: self.reach.max(other.reach) }
    }

    /// This in the clip `outline` too. `None` when the shared box has no area.
    fn clipped(self, outline: Rect) -> Option<Self> {
        let clip = self.clip.map_or(Some(outline), |clip| shared(clip, outline))?;
        let clipped = Self { clip: Some(clip), ..self };
        clipped.bounds().filter(|r| super::valid_rect(*r)).map(|_| clipped)
    }
}

/// The box that `a` and `b` share. `None` when they are apart.
fn shared(a: Rect, b: Rect) -> Option<Rect> {
    let r = Rect::new(a.x0.max(b.x0), a.y0.max(b.y0), a.x1.min(b.x1), a.y1.min(b.y1));
    (r.x0 <= r.x1 && r.y0 <= r.y1).then_some(r)
}

/// Does `n` hold type or, if `with_symbols` is set, an instance whose art can hold type?
fn holds_type(n: &Node, with_symbols: bool) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    n.try_walk(&mut |n| {
        if matches!(n.kind, NodeKind::Text(_)) || with_symbols && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            Break(())
        } else {
            Continue(())
        }
    })
    .is_break()
}

/// Where the objects `around` object `n`, outermost first, draw it. Its strokes reach `reach` past it,
/// and are those of the object at place `painter` in `around`, or its own when that is the length of
/// `around`. `None` when `n` is not drawn.
fn drawn_in(n: &Arc<Node>, around: &[Around], painter: usize, reach: f64, measure: &Measure) -> Option<Drawn> {
    let mut drawn = None;
    for (i, a) in around.iter().enumerate().rev().filter(|(_, a)| a.moves_children()) {
        drawn = Some(match &a.node.kind {
            // The strokes of an object around the envelope go along the bent paths.
            NodeKind::Envelope { .. } => enveloped(n, a, drawn, i < painter, reach, measure.symbols)?,
            _ => repeated(n, a, around.get(i + 1..)?, drawn, painter.saturating_sub(i + 1), reach, measure)?,
        });
    }
    match drawn {
        Some(drawn) => Some(drawn),
        None => Some(Drawn { art: n.geometric_bounds_with(measure.symbols)?, clip: None, reach }),
    }
}

/// Where envelope `a` draws `n`, which the objects between them draw as `drawn`. `inside`: the strokes
/// are those of an object in the envelope, and bend when the envelope bends strokes.
fn enveloped(n: &Arc<Node>, a: &Around, drawn: Option<Drawn>, inside: bool, reach: f64, symbols: &SymbolBoxes) -> Option<Drawn> {
    let NodeKind::Envelope { kind, options, .. } = &a.node.kind else { return drawn };
    let clip = drawn.and_then(|d| d.clip);
    let reach = drawn.map_or(reach, |d| d.reach);
    // The strokes of type keep their weight in every envelope.
    let bends = inside && options.distort_appearance && !options.keep_stroke_weight && !matches!(n.kind, NodeKind::Text(_));
    let grow = if bends { reach } else { 0.0 };
    let part = |to: Affine| {
        let b = match drawn {
            Some(d) => to.transform_rect_bbox(d.art),
            None => envelope_part_box(n, to, symbols)?,
        };
        let [xx, yx, xy, yy, ..] = to.as_coeffs();
        Some(b.inflate(grow * xx.hypot(xy), grow * yx.hypot(yy)))
    };
    let reach = if bends && !holds_type(n, false) { 0.0 } else { reach };
    let Some(map) = a.map.get_or_init(|| EnvelopeMap::of(a.node)) else {
        return Some(Drawn { art: part(Affine::IDENTITY)?, clip, reach });
    };
    let clip = clip.and_then(|clip| map.part_bounds(kind, |to| Some(to.transform_rect_bbox(clip))));
    Some(Drawn { art: map.part_bounds(kind, part)?, clip, reach })
}

/// Where Repeat `a` draws `n`, which the objects between them, `inner`, draw as `drawn`. `painter` is a
/// place in `inner`.
fn repeated(n: &Arc<Node>, a: &Around, inner: &[Around], drawn: Option<Drawn>, painter: usize, reach: f64, measure: &Measure) -> Option<Drawn> {
    let NodeKind::Repeat(r) = &a.node.kind else { return drawn };
    let drawn = match drawn {
        Some(drawn) => drawn,
        None => Drawn { art: n.geometric_bounds_with(measure.symbols)?, clip: None, reach },
    };
    // A Repeater's boundary stays where it is.
    let Some(source) = r.repeated().get(a.child) else { return Some(drawn) };
    if r.distorted() {
        let art = (*a.distorted_box.get_or_init(|| distorted_box(a.node, measure.symbols)))?;
        return Some(Drawn { art, clip: None, reach: drawn.reach });
    }
    // The copies scale the strokes of type, including type in symbols.
    let scales = drawn.reach > 0.0 && holds_type(n, true);
    let bends_strokes = reach > 0.0
        && !matches!(n.kind, NodeKind::Text(_))
        && inner
            .iter()
            .take(painter)
            .any(|a| matches!(&a.node.kind, NodeKind::Envelope { options, .. } if options.distort_appearance && !options.keep_stroke_weight));
    let outline = r.clip_bounds();
    let mut excess = None;
    let mut all: Option<Drawn> = None;
    let mut add = |copy: Drawn| {
        all = Some(match all {
            Some(all) => all.union(copy),
            None => copy,
        });
    };
    for span in a.copies.get_or_init(|| r.copy_spans(measure.symbols)).iter().filter(|span| span.draws(a.child)) {
        let linear = span.linear();
        let lays_out_again = measure.symbols.lays_out_repeats_again(source, linear);
        let stretch = if bends_strokes || lays_out_again { max_stretch(linear) } else { 1.0 };
        let least = if bends_strokes { linear.determinant().abs() / stretch.max(f64::MIN_POSITIVE) } else { 1.0 };
        let rescales_strokes = bends_strokes && ((stretch - 1.0).abs() > 1e-9 || (least - 1.0).abs() > 1e-9);
        let mut copy = if (lays_out_again || !keeps_axes(linear) || rescales_strokes) && measure.takes(source) {
            let Some(copy) = copied(source, inner, painter, reach, linear, measure) else { continue };
            copy
        } else {
            let (x, y) = if lays_out_again {
                // The new layout can reach past the turned boxes of both the art and its clip.
                let (x, y) = *excess.get_or_insert_with(|| most_turned_excess(std::slice::from_ref(source), measure.symbols));
                (x * stretch, y * stretch)
            } else {
                (0.0, 0.0)
            };
            let mut copy = drawn.placed(|b| linear.transform_rect_bbox(b).inflate(x, y));
            // Allow for the stroke reach the transform removes from the art box.
            if rescales_strokes {
                let lost = reach * (1.0 - least).max(0.0);
                copy.art = copy.art.inflate(lost, lost);
            }
            copy
        };
        if scales {
            let [xx, yx, xy, yy, ..] = linear.as_coeffs();
            copy.reach *= xx.hypot(xy).max(yx.hypot(yy)).max(1.0);
        }
        match outline {
            // Only the copies that show in the outline count.
            Some(outline) => span.moves().iter().filter_map(|by| copy.placed(|b| b + *by).clipped(outline)).for_each(&mut add),
            None => add(copy.placed(|b| span.moved(b))),
        }
    }
    all
}

/// The box of the placed copies as reshaped by the boundary's effects. When the reshaped region
/// is unavailable, the Repeat's visual box measures the layout.
fn distorted_box(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    if crate::hit::clip_region_inputs().1 {
        let mut left = crate::live::MAX_GENERATED;
        if let Some((copies, _)) = crate::live::expanded_repeat_group_charged(n, symbols.document(), &mut left)
            && let Some(bounds) = crate::hit::reshaped_clip_box(&copies)
        {
            return Some(bounds);
        }
    }
    n.visual_bounds_with(symbols)
}

/// Where a copy of `source` that `linear` turns, scales or flips draws the object that the places in
/// `inner` lead to, with the Repeats in the copy laid out again. `painter` is a place in `inner`.
fn copied(source: &Arc<Node>, inner: &[Around], painter: usize, reach: f64, linear: Affine, measure: &Measure) -> Option<Drawn> {
    let mut copy = Arc::clone(source);
    Arc::make_mut(&mut copy).transform(linear, false);
    let mut n = &copy;
    let mut around = Vec::with_capacity(inner.len());
    for a in inner {
        around.push(Around::new(n, a.child));
        n = n.children()?.get(a.child)?;
    }
    drawn_in(n, &around, painter, reach, measure)
}

/// The farthest the strokes of `n` itself can reach past it as the objects `around` it draw it.
fn own_reach(n: &Arc<Node>, around: &[Around], symbols: &SymbolBoxes) -> f64 {
    let nodes = std::slice::from_ref(n);
    if around.iter().any(|a| matches!(a.node.kind, NodeKind::Envelope { .. })) {
        return max_outset_enveloped(nodes, Some(symbols));
    }
    let repeats = around.iter().filter_map(|a| match &a.node.kind {
        NodeKind::Repeat(r) => Some((r.turns_copies(), Reshaping::by_repeat(r))),
        _ => None,
    });
    let (turned, reshaped) = repeats.fold((false, Reshaping::Keeps), |(turned, most), (turns, by)| (turned || turns, most.max(by)));
    max_outset_reshaped(nodes, Some(symbols), turned, reshaped)
}

/// The visual box of `n` as the objects `around` it, outermost first, draw it: painted by the
/// outermost compound path or compound shape it is in, where the envelopes it is in put it, and in
/// every copy of the Repeats it is in. A clipped Repeater is measured against the box of its clip
/// outline. When the boundary's effects reshape the copies after placement, the whole distorted
/// Repeat's box conservatively measures each source, with its stroke reach unchanged. Inside an
/// envelope or a Repeat the strokes reach as far on every side as they can on any
/// ([`crate::Appearance::outset`]). `None` when nothing of `n` is drawn.
pub(super) fn drawn_box(n: &Arc<Node>, around: &[Around], symbols: &SymbolBoxes) -> Option<Rect> {
    let owner = around.iter().enumerate().find(|(_, a)| owns_members_appearance(a.node)).map(|(at, a)| (at, a.node));
    if around.iter().any(Around::moves_children) {
        let (painter, reach) = match owner {
            Some((at, owner)) => (at, owner.appearance.outset()),
            None => (around.len(), own_reach(n, around, symbols)),
        };
        let measure = Measure { symbols, left: Cell::new(MAX_COPIED_SIZE) };
        return drawn_in(n, around, painter, reach, &measure)?.bounds();
    }
    match owner {
        Some((_, owner)) => n.visual_bounds_painted_by(&owner.appearance, symbols),
        None => n.visual_bounds_with(symbols),
    }
}
