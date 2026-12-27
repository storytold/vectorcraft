//! Soft masks → opacity masks. A luminosity mask's art becomes the mask art; an alpha mask's art
//! is turned white (its opacity kept), so its luminance over the black backdrop is its alpha.
//! The backdrop colour gives Clip (black: outside the art is hidden), an inverting transfer
//! function gives Invert, and the rectangles the PDF export draws for those (a backdrop cover, a
//! white Difference cover) read back as the options rather than as art. A gray backdrop is a
//! rectangle under the art. An alpha mask that is one rectangle of constant opacity over everything
//! is plain opacity.

use std::collections::HashMap;
use std::sync::Arc;

use craft::pdf::interpret::{MaskType, SoftMask};
use kurbo::{Rect, Shape};
use vectorcraft_color::blend::MASK_LUM;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::node::whiten;
use vectorcraft_doc::{AppearanceItem, Knockout, Node, NodeExtras, NodeKind, OpacityMask};

use crate::import_color::backdrop_color;

/// What a soft mask does to what it masks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MaskSpec {
    /// A constant opacity (a group drawn through it is not isolated).
    Opacity(f32),
    Mask(OpacityMask),
}

/// The luminance of `c` (0 black … 1 white), as opacity masks weigh it.
pub(crate) fn luminance(c: &Color) -> f32 {
    let rgb = c.to_rgb();
    rgb.iter().zip(MASK_LUM).map(|(v, w)| v * w).sum()
}

/// A rectangle (at most 6 path elements, its area that of its bounds). An open path counts as closed,
/// as a clip or a fill takes it.
pub(crate) fn is_rectangle(p: &kurbo::BezPath) -> bool {
    if p.elements().len() > 6 {
        return false;
    }
    let b = p.bounding_box();
    let mut closed = p.clone();
    if !matches!(closed.elements().last(), Some(kurbo::PathEl::ClosePath)) {
        closed.close_path();
    }
    b.area() > 0.0 && (closed.area().abs() - b.area()).abs() <= b.area() * 1e-3
}

/// Is the luminance of `c` a gray, more than an 8-bit level from black and from white? Full black
/// ink is black, also where a profile shows it lighter.
fn is_gray(c: &Color) -> bool {
    let l = match *c {
        Color::Cmyk { c, m, y, k } => [c, m, y].iter().zip(MASK_LUM).map(|(v, w)| (1.0 - v) * (1.0 - k) * w).sum(),
        _ => luminance(c),
    };
    (0.005..=0.995).contains(&l)
}

/// Does a mask with the art `art` hide or show all of what it masks at each point, and lessen none of it?
/// `false` also when that is not told here: only paths in opaque black and white, in groups and clips or
/// not, are looked into.
pub(crate) fn is_black_and_white(art: &Node) -> bool {
    let plain = |i: &AppearanceItem| {
        i.opacity() >= 0.999
            && i.blend() == BlendMode::Normal
            && match i.paint() {
                Paint::None => true,
                Paint::Solid { color, .. } => !is_gray(color),
                _ => false,
            }
    };
    let mut left = vec![art];
    while let Some(n) = left.pop() {
        if n.opacity < 0.999 || n.blend != BlendMode::Normal || n.extras().mask.is_some() || !n.appearance.items.iter().all(plain) {
            return false;
        }
        match &n.kind {
            NodeKind::Group { children, .. } => left.extend(children.iter().map(|c| &**c)),
            NodeKind::Path { .. } => {}
            _ => return false,
        }
    }
    true
}

/// A path covering `page` with one fill and no stroke → the fill's paint and opacity.
fn covering(n: &Node, page: Rect) -> Option<(&Paint, f32)> {
    let NodeKind::Path { path, .. } = &n.kind else { return None };
    let [AppearanceItem::Fill(f)] = n.appearance.items.as_slice() else { return None };
    let b = path.to_bezpath();
    let covers = page.area() > 1.0 && contains(b.bounding_box(), page.inset(-0.5)) && is_rectangle(&b);
    (covers && n.extras().mask.is_none()).then_some((&f.paint, f.opacity * n.opacity))
}

/// A path covering `page` filled with one solid colour and no stroke → its colour and opacity.
fn cover(n: &Node, page: Rect) -> Option<(Color, f32)> {
    let (Paint::Solid { color, .. }, opacity) = covering(n, page)? else { return None };
    Some((*color, opacity))
}

/// The backdrop color of `m` when it is a gray one, which mask art has no option for: only a
/// luminosity mask has a backdrop. An import and [`crate::import_profile::paints_in_icc_cmyk`]
/// both count its ink by this, also when the mask's art hides it, as they count a paint that other
/// art covers.
pub(crate) fn gray_backdrop(m: &SoftMask<'_>) -> Option<Color> {
    let color = backdrop_color(&m.background_color());
    (m.mask_type() == MaskType::Luminosity && is_gray(&color)).then_some(color)
}

/// Does mask art `art` hide the backdrop: with an opaque fill over the whole `area` the mask shows
/// in?
pub(crate) fn hides_backdrop(art: &[Arc<Node>], area: Rect) -> bool {
    art.iter().any(|n| {
        covering(n, area).is_some_and(|(paint, opacity)| {
            opacity >= 0.999
                && match paint {
                    Paint::Solid { .. } => true,
                    Paint::Gradient(g) => g.gradient.stops.iter().all(|s| s.opacity >= 0.999),
                    _ => false,
                }
        })
    })
}

/// An opaque white rectangle covering `page`, filled only.
pub(crate) fn white_cover(n: &Node, page: Rect) -> bool {
    cover(n, page).is_some_and(|(c, a)| a >= 0.999 && luminance(&c) > 0.999)
}

/// Does `outer` contain `inner`?
pub(crate) fn contains(outer: Rect, inner: Rect) -> bool {
    outer.x0 <= inner.x0 && outer.y0 <= inner.y0 && outer.x1 >= inner.x1 && outer.y1 >= inner.y1
}

/// What an opaque black or white rectangle over everything at the bottom of a luminosity mask is.
#[derive(Clone, Copy, Debug)]
pub(crate) enum BottomCover<'a> {
    /// Art.
    Art,
    /// The backdrop, which gives Clip. The PDF export draws one below the art and puts art that blends
    /// in an isolated group. Files of earlier versions have such art right on the backdrop.
    Backdrop,
    /// The backdrop, or art when what is above blends with it ([`blends_with_bottom`]), as the cells
    /// given blend with what is below their pattern.
    Told(&'a CellBlends),
}

/// Which covers the art in a pattern's cell changes color by blending with ([`changes_on`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct CellBlend {
    black: bool,
    white: bool,
}

/// The patterns, by name, whose cells blend with what is below the pattern: a cell is a group that is not
/// isolated (ISO 32000-1, 11.6.7).
pub(crate) type CellBlends = HashMap<String, CellBlend>;

/// How `art`, the art of a pattern's cell, blends with what is below the pattern; `None` when it does not.
/// `cells`: the patterns read before it, which are all that it can be painted with.
pub(crate) fn cell_blend(art: &[Arc<Node>], cells: &CellBlends) -> Option<CellBlend> {
    let found = CellBlend { black: changes_on(art, true, cells), white: changes_on(art, false, cells) };
    (found.black || found.white).then_some(found)
}

/// Does `art` hold a pattern whose cell blends with what is below the art?
pub(crate) fn holds_blending_cell(art: &[Arc<Node>], cells: &CellBlends) -> bool {
    !cells.is_empty() && cell_blend(art, cells).is_some()
}

/// Does the art above the bottom object of `art`, a `black` or a white cover, change color by blending
/// with it? Art below another opaque cover doesn't show, and the art above that one blends with that one.
fn blends_with_bottom(art: &[Arc<Node>], black: bool, page: Rect, cells: &CellBlends) -> bool {
    let Some((_, above)) = art.split_first() else { return false };
    if above.iter().any(|n| n.blend == BlendMode::Normal && hides_backdrop(std::slice::from_ref(n), page)) {
        return false;
    }
    changes_on(above, black, cells)
}

/// Is a fill or a stroke of `n`, its characters' included, a pattern whose cell changes color on a `black`
/// or a white cover?
fn paints_blending_cell(n: &Node, black: bool, cells: &CellBlends) -> bool {
    if cells.is_empty() {
        return false;
    }
    let blends = |p: &Paint| {
        let Paint::Pattern { pattern, .. } = p else { return false };
        cells.get(pattern).is_some_and(|c| if black { c.black } else { c.white })
    };
    n.appearance.items.iter().any(|i| i.visible() && blends(i.paint()))
        || matches!(&n.kind, NodeKind::Text(t)
            if t.runs.iter().any(|r| blends(&r.style.fill) || (r.style.stroke_width > 0.0 && blends(&r.style.stroke))))
}

/// Does `art` change color by blending with a `black` or a white cover right below it? Multiply on white,
/// and Screen and Exclusion on black, give the color drawn (ISO 32000-1, 11.3.5).
fn changes_on(art: &[Arc<Node>], black: bool, cells: &CellBlends) -> bool {
    let same: &[BlendMode] =
        if black { &[BlendMode::Normal, BlendMode::Screen, BlendMode::Exclusion] } else { &[BlendMode::Normal, BlendMode::Multiply] };
    let mut left: Vec<&Arc<Node>> = art.iter().collect();
    while let Some(n) = left.pop() {
        if !n.visible {
            continue;
        }
        if !same.contains(&n.blend) {
            return true;
        }
        if n.isolate {
            continue;
        }
        match n.children() {
            Some(children) if !matches!(n.kind, NodeKind::Compound { .. }) => left.extend(children),
            _ if n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none() && !same.contains(&i.blend())) => return true,
            _ if paints_blending_cell(n, black, cells) => return true,
            _ => {}
        }
    }
    false
}

/// `art`, or the members of the group that is all of it when the group does nothing but isolate them:
/// the art of a mask with nothing drawn under it is a picture of its own already. A path that is all of
/// it does not isolate its blending either.
fn unisolated(mut art: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let [only] = art.as_mut_slice() else { return art };
    if only.isolate && matches!(only.kind, NodeKind::Path { .. }) {
        Arc::make_mut(only).isolate = false;
        return art;
    }
    let plain = matches!(only.kind, NodeKind::Group { clip: false, .. })
        && only.isolate
        && only.visible
        && only.name.is_none()
        && only.opacity >= 1.0
        && only.blend == BlendMode::Normal
        && only.knockout == Knockout::Neutral
        && !only.knockout_shape
        && only.appearance.items.is_empty()
        && only.appearance.effects.is_empty()
        && *only.extras() == NodeExtras::default();
    if plain && let Some(members) = Arc::make_mut(only).children_mut().filter(|c| !c.is_empty()) { std::mem::take(members) } else { art }
}

/// How a soft mask drawing `art` acts: `alpha` for an alpha mask, `backdrop` the luminance outside
/// the art, `inverted` when its transfer function inverts it. `page`: the area masks cover. `bottom`:
/// what a cover at the bottom of the art is.
pub(crate) fn mask_spec(
    mut art: Vec<Arc<Node>>,
    bottom: BottomCover<'_>,
    alpha: bool,
    backdrop: f32,
    inverted: bool,
    page: Rect,
    group: impl FnOnce(Vec<Arc<Node>>) -> Node,
) -> MaskSpec {
    if alpha {
        if let [only] = art.as_slice()
            && let Some((_, a)) = cover(only, page)
        {
            return MaskSpec::Opacity(a);
        }
        art.iter_mut().for_each(|n| whiten(Arc::make_mut(n)));
    }
    let mut clip = alpha || backdrop < 0.5;
    let mut invert = inverted;
    // The PDF export's covers: a white Difference rectangle on top inverts, an opaque one at the
    // bottom is the backdrop (white: no clip) unless `bottom` keeps it. A gray one is neither, so it
    // stays art.
    if !alpha {
        if art.len() > 1
            && let Some(last) = art.last()
            && last.blend == BlendMode::Difference
            && white_cover(last, page)
        {
            art.pop();
            invert = !invert;
        }
        if art.len() > 1
            && let Some(first) = art.first()
            && first.blend == BlendMode::Normal
            && let Some((c, a)) = cover(first, page)
            && a >= 0.999
            && !is_gray(&c)
        {
            let black = luminance(&c) < 0.5;
            let keep = match bottom {
                BottomCover::Art => true,
                BottomCover::Backdrop => false,
                BottomCover::Told(cells) => blends_with_bottom(&art, black, page, cells),
            };
            if !keep {
                clip = black;
                art.remove(0);
            } else if let Some(f) = art.first_mut().and_then(|n| Arc::make_mut(n).appearance.fill_mut()) {
                // Full black ink counts as black here, also where its profile shows it lighter.
                f.paint = Paint::solid(if black { Color::BLACK } else { Color::WHITE });
            }
        }
    }
    // With a backdrop of its own under the art (Clip off or Invert), the group keeps the art apart from it
    // in every format the mask is written to.
    if clip && !invert {
        art = unisolated(art);
    }
    let art = match <[Arc<Node>; 1]>::try_from(art) {
        Ok([one]) => Arc::unwrap_or_clone(one),
        Err(all) => group(all),
    };
    MaskSpec::Mask(OpacityMask { invert, ..OpacityMask::new(art, clip) })
}
