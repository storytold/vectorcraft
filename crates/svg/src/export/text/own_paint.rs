//! Type whose characters have no paint, painted by the object's own fill and stroke, as type whose
//! characters have that paint, where SVG text draws the same picture.

use super::{Affine, AppearanceItem, BlendMode, CharStyle, Justify, Node, Paint, TextKind, TextObject, uneven_scale};
use crate::export::nodes::is_similarity;
use vectorcraft_doc::{ParaStyle, StrokeLayer};
use vectorcraft_effects::{glyphs_overlap, stroke};
use vectorcraft_text::TextLayout;

/// Type painted by its object's own fill and stroke, ready to be written as text.
pub(super) struct OwnPaint {
    /// The type, its characters painted with the object's fill and stroke at full opacity.
    pub(super) text: TextObject,
    /// The opacity of that fill or stroke, for the element that holds the characters.
    pub(super) opacity: f32,
    /// Whether the stroke is under the fill (`paint-order: stroke`).
    pub(super) stroke_first: bool,
}

/// The type `t` of `n`, laid out as `lay`, with the object's own paint as its characters' paint.
/// `to_user` maps text space to the file's user space, and `fewer` is
/// [`crate::ExportOptions::fewer_tspans`]. `None` where the file has to hold glyph outlines to draw
/// the same picture. That is every file in SVG Tiny 1.2, which the caller leaves out: its text has
/// no type on a path, placed lines, letter spacing or font settings.
///
/// The object has one fill, one stroke or one of each that show, solid, in Normal mode and without
/// effects, the characters have no paint, inline graphic or color glyph of their own, and a reader
/// sets them as the layout does ([`reads_alike`]).
///
/// A fill or stroke alone can be see-through. Its opacity goes on the element
/// (<https://www.w3.org/TR/SVG2/render.html#ObjectAndGroupOpacityProperties>), which composites
/// overlapping glyphs as one shape, as the object's own paint does. With `fill-opacity` they would
/// come out darker where parts of the text are painted one after the other
/// (<https://www.w3.org/TR/SVG2/text.html#TextRenderingOrder>).
///
/// A stroke is one that SVG text draws ([`written_width`]). A fill and a stroke together are opaque
/// and leave every glyph clear of the others, since the text may be painted in parts, each one's
/// fill over the stroke of the one before.
pub(super) fn own_paint(n: &Node, t: &TextObject, lay: &TextLayout, to_user: Affine, fewer: bool) -> Option<OwnPaint> {
    let unpainted = t.runs.iter().all(|r| r.style.fill.is_none() && !r.style.has_stroke() && r.inline.is_none());
    if !unpainted || lay.glyphs.is_empty() || lay.glyphs.iter().any(|g| g.image.is_some() || g.colour.is_some()) {
        return None;
    }
    if !reads_alike(t, lay, fewer) {
        return None;
    }
    let mut shown = n.appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none() && !weightless(i));
    let (first, second) = (shown.next()?, shown.next());
    if shown.next().is_some() || !plain(first) || second.is_some_and(|i| !plain(i)) {
        return None;
    }
    let (fill, st, stroke_first) = match (first, second) {
        (AppearanceItem::Fill(f), None) => (Some(f), None, false),
        (AppearanceItem::Stroke(s), None) => (None, Some(s), false),
        (AppearanceItem::Fill(f), Some(AppearanceItem::Stroke(s))) => (Some(f), Some(s), false),
        (AppearanceItem::Stroke(s), Some(AppearanceItem::Fill(f))) => (Some(f), Some(s), true),
        _ => return None,
    };
    let opacity = first.opacity();
    if second.is_some_and(|i| i.opacity() < 1.0 || opacity < 1.0) {
        return None;
    }
    let mut text = t.clone();
    if let Some(f) = fill {
        for r in &mut text.runs {
            r.style.fill = f.paint.clone();
            r.style.fill_source_inks = f.source_inks.clone();
        }
    }
    if let Some(s) = st {
        let width = written_width(s, t, lay, to_user)?;
        if fill.is_some() && glyphs_overlap(lay, s, width) {
            return None;
        }
        let drawn = StrokeLayer { width, ..s.clone() };
        for r in &mut text.runs {
            r.style.set_stroke_layer(&drawn);
        }
    }
    Some(OwnPaint { text, opacity, stroke_first })
}

/// Whether a reader that has the fonts sets the text written for `t` as its layout `lay` does.
/// Optical kerning, whole-point advances, glyphs scaled unevenly and turned characters are the
/// layout's own. The writer places what else a reader doesn't space, but for the characters of type
/// on a path and those within a line written with fewer `<tspan>`s (`fewer`), which are then set
/// without justification, Mojikumi, Insert Aki or Tsume. Type on a path also fits on it without
/// passing the start of a closed path, where some readers stop, and has no underline or
/// strikethrough, whose bars the layout leaves out there.
fn reads_alike(t: &TextObject, lay: &TextLayout, fewer: bool) -> bool {
    let own_set = |st: &CharStyle| st.optical_kerning || uneven_scale(st) || st.rotation != 0.0;
    if t.system_layout || !t.fractional_widths || t.runs.iter().any(|r| own_set(&r.style)) {
        return false;
    }
    let on_path = match &t.kind {
        TextKind::OnPath { path, .. } => Some(path),
        TextKind::Point | TextKind::Area { .. } => None,
    };
    if fewer || on_path.is_some() {
        let spaced = |st: &CharStyle| [st.kerning_before, st.aki_left, st.aki_right, st.tsume].iter().any(|v| *v != 0.0);
        let natural = |p: &ParaStyle| {
            matches!(p.justify, Justify::Auto | Justify::Left | Justify::Center | Justify::Right) && t.layout_justification(p).desired_is_default()
        };
        if t.runs.iter().any(|r| spaced(&r.style))
            || !(0..t.paragraph_count()).all(|i| natural(t.para_at(i)))
            || lay.mojikumi_applies(&t.plain_text())
        {
            return false;
        }
    }
    let Some(path) = on_path else { return true };
    let on_line = !path.is_closed()
        || matches!((lay.path_start, lay.path_fill), (Some(s), Some((w, _))) if s >= 0.0 && s + w <= craft_geom::ArcPath::new(path).len());
    on_line && !lay.overflow && !t.runs.iter().any(|r| r.style.underline || r.style.strikethrough)
}

/// Whether `item` is a stroke without a weight, which paints nothing.
fn weightless(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Stroke(s) if s.width.is_nan() || s.width <= 0.0)
}

/// Whether `item` is a solid paint in Normal mode without effects, its opacity from 0 to 1.
fn plain(item: &AppearanceItem) -> bool {
    matches!(item.paint(), Paint::Solid { .. })
        && item.blend() == BlendMode::Normal
        && !item.effects().iter().any(|e| e.visible)
        && (0.0..=1.0).contains(&item.opacity())
}

/// The weight in text space of the own stroke `st` of type `t`, laid out as `lay`, when text stroked
/// with that weight looks as the glyph outlines stroked with `st` do. The stroke is centered,
/// without dashes, arrowheads, brush or width profile, and has all of its inner lobes. The type and
/// each glyph are scaled evenly and not bent, no underline or strikethrough bar is stroked with
/// them, and Shrink Text to Fit, which scales character strokes with the type, is not at work.
/// `to_user` maps text space to the file's user space, where `st` is as wide as it is on the page.
fn written_width(st: &StrokeLayer, t: &TextObject, lay: &TextLayout, to_user: Affine) -> Option<f64> {
    let drawn_plain = stroke::is_plain(st) && !stroke::trims_inner_lobes() && st.dash.as_ref().is_none_or(|d| !d.is_dashed());
    let barred = t.runs.iter().any(|r| r.style.underline || r.style.strikethrough);
    if !drawn_plain || barred || lay.fit_scale != 1.0 || !is_similarity(to_user) {
        return None;
    }
    if lay.glyphs.iter().any(|g| g.bend.is_some() || g.scale != 1.0 || !is_similarity(g.xf)) {
        return None;
    }
    let width = st.width / to_user.determinant().abs().sqrt();
    (width.is_finite() && width > 0.0).then_some(width)
}
