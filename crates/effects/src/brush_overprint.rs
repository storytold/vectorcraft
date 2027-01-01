//! The art of a brush on an overprinting stroke, as the previews of overprints show it and as simulated
//! overprints print.

use std::cell::OnceCell;

use craft_geom::{BezPath, Vec2};
use vectorcraft_brush::{Brush, BrushSymbolBudget};
use vectorcraft_doc::color::{BlendMode, Paint};
use vectorcraft_doc::overprint::{DiscardWhite, is_white};
use vectorcraft_doc::{BrushPlate, Document, Effect, Node, StrokeLayer};

/// [`vectorcraft_brush::darken_overprinting_art`], in which the effects that make pixels of an object or a
/// solid of it are the ones that draw it over nothing.
pub fn darken_overprinting_art(pieces: &mut [Node], discards_white: &dyn Fn(&Paint) -> bool) {
    let remakes =
        |fx: &[Effect]| fx.iter().any(|e| e.visible && crate::is_three_d(&e.id)) || crate::raster_effects(fx).iter().any(crate::changes_pixels);
    vectorcraft_brush::darken_overprinting_art(pieces, discards_white, &remakes);
}

/// The pieces that `brush` draws along `path` for `stroke`, and the blend mode of their group, as
/// [`vectorcraft_brush::drawing_pieces_with_budget`] gives them, but for a stroke that is drawn with Darken
/// because it overprints ([`StrokeLayer::darkened`]) and whose brush has art of its own. The paints of that
/// art darken one by one ([`darken_overprinting_art`]) in a group with the Normal blend mode, so that a white
/// that Discard White Overprint knocks out covers what is below it. The art of a stroke with visible effects
/// of its own is drawn over nothing, so it darkens as one picture.
pub fn drawn_brush_pieces(
    doc: &Document,
    brush: &Brush,
    path: &BezPath,
    stroke: &StrokeLayer,
    plate: Option<&BrushPlate>,
    geometry: (Vec2, Option<&BezPath>),
    budget: &mut BrushSymbolBudget<'_>,
) -> (Vec<Node>, BlendMode) {
    let by_paint = plate.is_none() && stroke.darkened && brush.has_art() && !stroke.effects.iter().any(|e| e.visible);
    if !by_paint {
        return vectorcraft_brush::drawing_pieces_with_budget(doc, brush, path, stroke, plate, geometry, budget);
    }
    let white = OnceCell::new();
    let discards_white = |p: &Paint| is_white(p) && white.get_or_init(|| DiscardWhite::of(doc)).discards(p);
    // Before the effects in the art apply, which can make art with other paints of an object.
    let applied = budget.effects;
    let effects = |mut pieces: Vec<Node>| {
        darken_overprinting_art(&mut pieces, &discards_white);
        match applied {
            Some(effects) => effects(pieces),
            None => pieces,
        }
    };
    let mut darkening = BrushSymbolBudget {
        used: budget.used,
        limit: budget.limit,
        depth_limit: budget.depth_limit,
        left_out: budget.left_out,
        effects: Some(&effects),
    };
    let (pieces, _) = vectorcraft_brush::drawing_pieces_with_budget(doc, brush, path, stroke, plate, geometry, &mut darkening);
    budget.left_out = darkening.left_out;
    (pieces, BlendMode::Normal)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_brush::{ArtBrush, BrushKind, Calligraphic, Colorization};
    use vectorcraft_doc::color::Color;
    use vectorcraft_doc::{Appearance, AppearanceItem, NodeId};

    use super::*;

    /// The blend modes of the paints that the brush `kind` draws for `stroke`, and that of their group.
    fn drawn(kind: BrushKind, stroke: &StrokeLayer) -> (Vec<BlendMode>, BlendMode) {
        let doc = Document::new(100.0, 100.0);
        assert!(doc.setup.discard_white_overprint, "on by default");
        let brush = Brush { name: "Marks".into(), kind };
        let line = shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()).to_bezpath();
        let mut used = 0;
        let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
        let (pieces, blend) = drawn_brush_pieces(&doc, &brush, &line, stroke, None, Default::default(), &mut budget);
        let mut paints = vec![];
        for piece in &pieces {
            piece.walk(&mut |n| paints.extend(n.appearance.items.iter().filter(|i| !i.paint().is_none()).map(AppearanceItem::blend)));
        }
        (paints, blend)
    }

    /// The marks of an overprinting stroke darken one by one and a white one covers what is below, whatever
    /// the paint of the stroke. They are drawn in the blend mode of the stroke, as one picture, where the
    /// stroke has an effect of its own, and as they are where it does not overprint. A brush that draws in
    /// the paint of the stroke darkens as one picture.
    #[test]
    fn the_marks_of_a_darkened_stroke_darken_one_by_one() {
        use BlendMode::{Darken, Normal};
        let [white, black] = [0.0, 1.0].map(|k| Paint::solid(Color::cmyk(0.0, 0.0, 0.0, k)));
        let square = |fill: &Paint, side: f64| {
            let look = Appearance::basic(fill.clone(), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look))
        };
        let marks = || {
            let art = Node::group(NodeId(0), vec![square(&black, 8.0), square(&white, 4.0)]);
            BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() })
        };
        for paint in [&white, &black] {
            let plain = StrokeLayer { brush: Some("Marks".into()), overprint: true, ..StrokeLayer::new(paint.clone(), 1.0) };
            let darkened = StrokeLayer { blend: Darken, darkened: true, ..plain.clone() };
            assert_eq!(drawn(marks(), &darkened), (vec![Darken, Normal], Normal), "{paint:?}");
            assert_eq!(drawn(marks(), &plain), (vec![Normal, Normal], Normal), "{paint:?}");
            let effect = Effect { id: "stylize.feather".into(), params: serde_json::json!({"radius": 2.0}), visible: true };
            let feathered = StrokeLayer { effects: vec![effect], ..darkened.clone() };
            assert_eq!(drawn(marks(), &feathered), (vec![Normal, Normal], Darken), "{paint:?}");
            let pen = BrushKind::Calligraphic(Calligraphic::default());
            assert_eq!(drawn(pen, &darkened), (vec![Normal], Darken), "{paint:?}");
        }
    }
}
