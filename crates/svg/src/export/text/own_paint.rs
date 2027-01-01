//! Type whose characters have no paint, painted by the object's own fill and stroke, as type whose
//! characters have that paint, where SVG text draws the same picture. So is filled type over or
//! under a stroke of the object's own.

use super::{
    Affine, AppearanceItem, BlendMode, CharStyle, FontDb, FontsWithLayout, Justify, Node, PLACE_TOLERANCE, Paint, TextKind, TextObject, uneven_scale,
};
use crate::css::{FaceNames, settings_suit};
use crate::export::nodes::is_similarity;
use vectorcraft_doc::{ParaStyle, StrokeLayer, TextRun};
use vectorcraft_effects::{glyphs_overlap, stroke};
use vectorcraft_text::{FontMatch, PositionedGlyph, TextLayout};

/// Type painted by its object's own fill and stroke, ready to be written as text.
pub(super) struct OwnPaint {
    /// The type, its characters painted with the object's fill and stroke at full opacity. Filled
    /// characters keep their fill.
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
/// The caller also leaves out type in fonts the file doesn't lead to ([`named_fonts_draw`]).
///
/// The object has one fill, one stroke or one of each that show, solid, in Normal mode and without
/// effects, the characters have no paint, inline graphic or color glyph of their own, and a reader
/// sets them as the layout does ([`reads_alike`], [`shaped_alike`]).
///
/// Characters with solid fills and no stroke keep their fills with one opaque stroke of the object,
/// below or above its contents. The import reads a stroke below them back as the object's own, and
/// one above them as the characters'.
///
/// A fill or stroke alone can be see-through. Its opacity goes on the element
/// (<https://www.w3.org/TR/SVG2/render.html#ObjectAndGroupOpacityProperties>), which composites
/// overlapping glyphs as one shape, as the object's own paint does. With `fill-opacity` they would
/// come out darker where parts of the text are painted one after the other
/// (<https://www.w3.org/TR/SVG2/text.html#TextRenderingOrder>).
///
/// A stroke is one that SVG text draws ([`written_width`]). A fill and a stroke together are opaque
/// and leave every glyph clear of the others, since the text may be painted in parts, the fill or
/// stroke of each one over the one before.
pub(super) fn own_paint(n: &Node, t: &TextObject, lay: &TextLayout, to_user: Affine, fewer: bool) -> Option<OwnPaint> {
    let mut items = n.appearance.items.iter().filter(|i| shows(i));
    let (first, second) = (items.next()?, items.next());
    if items.next().is_some() || !plain(first) || second.is_some_and(|i| !plain(i)) {
        return None;
    }
    let taken = |r: &TextRun| matches!(r.style.fill, Paint::None | Paint::Solid { .. }) && !r.style.has_stroke() && r.inline.is_none();
    if !t.runs.iter().all(taken) || lay.glyphs.is_empty() || lay.glyphs.iter().any(|g| g.image.is_some() || g.colour.is_some()) {
        return None;
    }
    if !reads_alike(t, lay, fewer) || !shaped_alike(t, lay) {
        return None;
    }
    let painted = t.runs.iter().any(|r| !r.style.fill.is_none());
    let (_, above) = n.appearance.split_contents();
    let (fill, st, stroke_first) = match (first, second) {
        (AppearanceItem::Stroke(s), None) if painted && s.opacity >= 1.0 => (None, Some(s), !above.iter().any(shows)),
        _ if painted => return None,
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
            r.style.fill_opacity = 1.0;
            r.style.fill_source_inks = f.source_inks.clone();
        }
    }
    if let Some(s) = st {
        let width = written_width(s, lay, to_user)?;
        if (painted || fill.is_some()) && glyphs_overlap(lay, s, width) {
            return None;
        }
        // The element has the opacity of a stroke alone.
        let drawn = StrokeLayer { width, opacity: 1.0, ..s.clone() };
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
/// passing the start of a closed path, where some readers stop. Nothing is underlined or struck
/// through: browsers round the thickness that the file gives those lines to whole pixels, no property
/// gives the height of a strikethrough, and some browsers place an underline by a rule of their own
/// (<https://www.w3.org/TR/css-text-decor-4/#text-decoration-thickness-property>).
fn reads_alike(t: &TextObject, lay: &TextLayout, fewer: bool) -> bool {
    let own_set = |st: &CharStyle| st.optical_kerning || uneven_scale(st) || st.rotation != 0.0 || st.underline || st.strikethrough;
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
    on_line && !lay.overflow
}

/// Whether a reader that has the fonts draws the characters of `t` with the glyphs of its layout
/// `lay`. Complex scripts in a Standard composer, which sets them unshaped, are the layout's own, and
/// so is the glyph of a character that no font has. The file says which ligatures, contextual
/// alternates, capital forms and optical size the font draws ([`crate::css::type_props`],
/// [`crate::css::font_props`]). The capitals of a tracked character that All Caps shows as several
/// (`ß`) are in more than one `<tspan>` ([`super::capital_pieces`]), and a reader may leave out the
/// font's kerning between two of them.
fn shaped_alike(t: &TextObject, lay: &TextLayout) -> bool {
    let grows = |r: &TextRun| r.text.chars().any(|c| c.to_uppercase().nth(1).is_some());
    if t.runs.iter().any(|r| super::tracked_capitals(&r.style) && grows(r)) {
        return false;
    }
    let text = t.plain_text();
    let standard = (0..t.paragraph_count()).any(|i| !t.para_at(i).composer.shapes_complex_scripts());
    if standard && text.chars().any(is_complex) {
        return false;
    }
    !lay.glyphs.iter().any(|g| g.gid == 0 && !g.outline.elements().is_empty())
}

/// Whether `c` is of a script written from left to right that a Standard composer sets unshaped
/// (the Indic scripts, Mongolian and Phags-pa). Type with right-to-left characters is written by
/// its own rules.
pub(super) fn is_complex(c: char) -> bool {
    matches!(c, '\u{900}'..='\u{dff}' | '\u{1800}'..='\u{18af}' | '\u{1cd0}'..='\u{1cff}' | '\u{a840}'..='\u{a87f}' | '\u{a8e0}'..='\u{a8ff}')
}

/// Whether every glyph of `lay`, the layout of `t`, that shows or takes room is from the face its
/// run names, and a reader finds that face by its name. A missing family or style and a character
/// its font lacks are drawn in another face here, and a reader picks one of its own. No
/// reader finds a font that the document uses from a file of its own. A tab has no glyph of a font,
/// and the writer places what follows it.
pub(super) fn named_fonts_draw(t: &TextObject, lay: &TextLayout) -> bool {
    let db = FontDb::global();
    let faces: Vec<Option<u32>> = t
        .runs
        .iter()
        .map(|r| {
            let st = &r.style;
            let installed =
                db.resolve(&st.font_family, &st.font_style).is_some_and(|(face, m)| m == FontMatch::Exact && !db.is_document_face(face.id()));
            let found = installed && FaceNames::of(st).warning.is_none();
            db.style_face(st).filter(|_| found).map(|face| face.id())
        })
        .collect();
    let mut drawn = lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty() || (g.gid != 0 && g.advance.abs() > PLACE_TOLERANCE));
    drawn.all(|g| faces.get(g.run).copied().flatten() == Some(g.font_id))
}

/// Whether the settings written for `t`, which are those of each run's own font, are also the ones that
/// every other font drawing some of `glyphs`, which show its characters, needs, where the file can hold that
/// font with its layout features (`fonts`). A subset has no features and no axes.
pub(super) fn settings_suit_other_fonts<'g>(t: &TextObject, glyphs: impl IntoIterator<Item = &'g PositionedGlyph>, fonts: &FontsWithLayout) -> bool {
    let db = FontDb::global();
    let carried = super::carried_faces(db, t);
    let separate = t.source_spacing_in_use().is_some_and(|spacing| spacing.separate);
    // The run and font of the glyph before.
    let mut last = None;
    glyphs.into_iter().all(|g| {
        let at = Some((g.run, g.font_id));
        if std::mem::replace(&mut last, at) == at {
            return true;
        }
        let Some(st) = t.runs.get(g.run).map(|r| &r.style) else { return true };
        let kept = carried.iter().find(|(family, style, _)| *family == st.font_family && *style == st.font_style).map(|(.., face)| face.clone());
        let own = kept.or_else(|| db.style_face(st));
        if own.as_ref().is_some_and(|face| face.id() == g.font_id) {
            return true;
        }
        let Some(drawn) = db.face_by_id(g.font_id) else { return true };
        settings_suit(st, own.as_ref(), &drawn, separate) || !fonts.may_hold(&drawn, g)
    })
}

/// Whether `item` paints something: it is visible and has a paint, and a stroke has a weight.
fn shows(item: &AppearanceItem) -> bool {
    let weightless = matches!(item, AppearanceItem::Stroke(s) if s.width.is_nan() || s.width <= 0.0);
    item.visible() && !item.paint().is_none() && !weightless
}

/// Whether `item` is a solid paint in Normal mode without effects, its opacity from 0 to 1.
fn plain(item: &AppearanceItem) -> bool {
    matches!(item.paint(), Paint::Solid { .. })
        && item.blend() == BlendMode::Normal
        && !item.effects().iter().any(|e| e.visible)
        && (0.0..=1.0).contains(&item.opacity())
}

/// The weight in text space of the own stroke `st` of type laid out as `lay`, when text stroked
/// with that weight looks as the glyph outlines stroked with `st` do. The stroke is centered,
/// without dashes, arrowheads, brush or width profile, and has all of its inner lobes. The type and
/// each glyph are scaled evenly and not bent, and Shrink Text to Fit, which scales character strokes
/// with the type, is not at work. `to_user` maps text space to the file's user space, where `st` is
/// as wide as it is on the page.
fn written_width(st: &StrokeLayer, lay: &TextLayout, to_user: Affine) -> Option<f64> {
    let drawn_plain = stroke::is_plain(st) && !stroke::trims_inner_lobes() && st.dash.as_ref().is_none_or(|d| !d.is_dashed());
    if !drawn_plain || lay.fit_scale != 1.0 || !is_similarity(to_user) {
        return None;
    }
    if lay.glyphs.iter().any(|g| g.bend.is_some() || g.scale != 1.0 || !is_similarity(g.xf)) {
        return None;
    }
    let width = st.width / to_user.determinant().abs().sqrt();
    (width.is_finite() && width > 0.0).then_some(width)
}
