//! Settings of objects, gradients and paragraph styles that VectorCraft 0.28 added to version 5
//! files. VectorCraft 0.27 opens such a file without them, draws the art without them, and leaves
//! them out when it saves the file again.

use serde::Deserialize;
use serde_json::Value;
use vectorcraft_color::Paint;

use crate::halftone_radii::BRUSHES;
use crate::swatches::{graph_paints, node_paints, override_paints, walk_with_masks};
use crate::{Appearance, AppearanceItem, Document, Node, NodeKind, RepeatKind, RepeatSpec, late_type};

/// The saved names of the settings of objects and gradients that [`LateValues`] reports.
pub(crate) const LATE: [&str; 7] = ["midpoints", "brush_uses_width_profile", "keepStrokeWeight", "rings", "strokeEdges", "hex", "mockup"];

/// The saved name of [`crate::CharStyle::font_postscript`], without which type looks the same.
const FONT_NAME: &str = "font_postscript";

/// The saved name of the character attributes of a paragraph style.
#[cfg(test)]
pub(crate) const LATE_STYLE: &str = "char_attrs";

/// The kinds of settings in a document, besides those of characters ([`crate::LateType`]), that
/// VectorCraft 0.27 draws differently or can't edit, and drops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LateValues {
    /// A gradient with a midpoint off center on a smooth curve
    /// ([`vectorcraft_color::Gradient::painted_midpoints`]).
    pub smooth_midpoints: bool,
    /// A brush that takes its size from the stroke's width profile
    /// ([`crate::StrokeLayer::brush_uses_width_profile`]).
    pub brush_profile: bool,
    /// An envelope that bends its art and keeps the weight of its strokes
    /// ([`crate::live::EnvelopeOptions::keep_stroke_weight`]).
    pub envelope_strokes: bool,
    /// A blend with Fill to Stroke as Rings or Blend Stroke Edges ([`crate::BlendSpec::rings`],
    /// [`crate::BlendSpec::stroke_edges`]).
    pub blend_strokes: bool,
    /// A Repeater or a Repeater style with a hex grid ([`crate::repeater::RepeaterGrid::hex`]).
    pub hex_grid: bool,
    /// A mockup ([`crate::NodeExtras::mockup`]).
    pub mockup: bool,
    /// A paragraph style with character attributes ([`crate::text::TextStyleDef::char_attrs`]).
    pub paragraph_characters: bool,
    /// A character style that sets the PostScript name of its font or a setting of
    /// [`crate::LateType`], also at its default: VectorCraft
    /// 0.27 refuses to apply a style with an attribute that it does not know.
    pub character_styles: bool,
}

impl LateValues {
    fn add_paint(&mut self, paint: &Paint) {
        self.smooth_midpoints |= matches!(paint, Paint::Gradient(g) if !g.gradient.painted_midpoints().is_straight());
    }

    fn add_appearance(&mut self, appearance: &Appearance) {
        for item in &appearance.items {
            self.add_paint(item.paint());
            self.brush_profile |= matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some() && s.profile.is_some() && s.brush_uses_width_profile);
        }
    }

    /// Add the settings of `n` itself, without the objects in it and its opacity mask.
    fn add_object(&mut self, n: &Node) {
        let extras = n.extras();
        self.add_appearance(&n.appearance);
        extras.shaper.iter().flat_map(|s| s.looks()).for_each(|look| self.add_appearance(look));
        node_paints(n).chain(override_paints(n)).chain(graph_paints(n)).for_each(|paint| self.add_paint(paint));
        self.mockup |= extras.mockup.is_some();
        match &n.kind {
            NodeKind::Text(t) => t.type_path_paint.iter().for_each(|look| self.add_appearance(look)),
            NodeKind::Blend { spec, .. } => self.blend_strokes |= spec.rings || spec.stroke_edges,
            NodeKind::Envelope { options, .. } => self.envelope_strokes |= options.distort_appearance && options.keep_stroke_weight,
            NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), .. }) => self.hex_grid |= grid.hex.is_some(),
            _ => {}
        }
    }
}

/// Does an object in JSON `v` have one of `names`?
fn has_name(v: &Value, names: &[&str]) -> bool {
    match v {
        Value::Object(m) => m.iter().any(|(k, v)| names.contains(&k.as_str()) || has_name(v, names)),
        Value::Array(a) => a.iter().any(|v| has_name(v, names)),
        _ => false,
    }
}

/// Add the outermost objects of the document that JSON `v` (a brush definition) holds to `found`.
fn read_objects(v: &Value, found: &mut Vec<Node>) {
    match v {
        Value::Object(m) => {
            let node = if m.contains_key("id") && m.contains_key("kind") { Node::deserialize(v).ok() } else { None };
            match node {
                Some(n) => found.push(n),
                None => m.values().for_each(|v| read_objects(v, found)),
            }
        }
        Value::Array(a) => a.iter().for_each(|v| read_objects(v, found)),
        _ => {}
    }
}

impl Document {
    /// The art of the stored brushes whose definitions have one of the saved `names`.
    pub(crate) fn brush_art_with(&self, names: &[&str]) -> Vec<Node> {
        let mut found = Vec::new();
        let brushes = self.unknown.get(BRUSHES).and_then(Value::as_array);
        brushes.into_iter().flatten().filter(|b| has_name(b, names)).for_each(|b| read_objects(b, &mut found));
        found
    }

    /// The kinds of settings that VectorCraft 0.27 does not know in the document: in its art, symbols,
    /// patterns, graph designs, opacity masks and brushes, in its swatches, also those in color groups, and in its
    /// graphic, character and paragraph styles.
    pub fn late_values(&self) -> LateValues {
        let mut late = LateValues::default();
        let brushes = self.brush_art_with(&LATE);
        for root in self.saved_roots().map(|n| &**n).chain(&brushes) {
            walk_with_masks(root, &mut |n| late.add_object(n));
        }
        self.swatches_iter().for_each(|s| late.add_paint(&s.paint));
        self.graphic_styles.iter().for_each(|s| late.add_appearance(&s.appearance));
        let attrs = self.char_styles.iter().map(|s| &s.attrs).chain(self.para_styles.iter().map(|s| &s.char_attrs));
        for paint in attrs.flat_map(|a| [a.get("fill"), a.get("stroke")]).flatten() {
            if let Ok(paint) = Paint::deserialize(paint) {
                late.add_paint(&paint);
            }
        }
        late.hex_grid |= self.repeater_styles.values().any(|grid| grid.hex.is_some());
        late.character_styles =
            self.char_styles.iter().any(|s| late_type::LATE.into_iter().chain([FONT_NAME]).any(|name| s.attrs.contains_key(name)));
        late.paragraph_characters = self.para_styles.iter().any(|s| !s.char_attrs.is_empty());
        late
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Point, Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::gradient::MidpointCurve;
    use vectorcraft_color::{Color, Gradient, GradientPaint, Swatch, SwatchGroup};

    use super::*;
    use crate::late_type::tests::{blank, with};
    use crate::live::EnvelopeOptions;
    use crate::mockup::{MockupSpec, Placement};
    use crate::repeater::{HexGrid, RepeaterGrid};
    use crate::shaper::{EdgeEdit, ShaperSpec};
    use crate::text::TextStyleDef;
    use crate::{BlendSpec, EnvelopeKind, NodeId, OpacityMask, StrokeLayer, Symbol, WidthProfile};

    fn path(id: u64) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())
    }

    fn gradient(midpoint: f32, midpoints: MidpointCurve) -> Paint {
        let mut g = Gradient { midpoints, ..Gradient::default() };
        g.stops[0].midpoint = midpoint;
        Paint::Gradient(Box::new(GradientPaint::new(g)))
    }

    fn smooth() -> Paint {
        gradient(0.25, MidpointCurve::Smooth)
    }

    fn stroked(stroke: StrokeLayer) -> Node {
        let mut n = path(50);
        n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
        n
    }

    fn filled(paint: Paint) -> Node {
        stroked(StrokeLayer::new(paint, 1.0))
    }

    fn brushed(brush: bool, profile: bool, uses: bool) -> Node {
        let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        s.brush = brush.then(|| "B".into());
        s.profile = profile.then(|| WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.2, 0.2)] });
        s.brush_uses_width_profile = uses;
        stroked(s)
    }

    fn envelope(distort_appearance: bool, keep_stroke_weight: bool) -> Node {
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let options = EnvelopeOptions { distort_appearance, keep_stroke_weight, ..EnvelopeOptions::NEW };
        let content = vec![Arc::new(path(51))];
        let kind = NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame: Box::new(Affine::IDENTITY) };
        Node::new(NodeId(50), kind)
    }

    fn blend(rings: bool, stroke_edges: bool) -> Node {
        let spec = Box::new(BlendSpec { rings, stroke_edges, ..BlendSpec::default() });
        Node::new(NodeId(50), NodeKind::Blend { children: vec![Arc::new(path(51)), Arc::new(path(52))], spec })
    }

    fn repeater(hex: Option<HexGrid>) -> Node {
        let grid = RepeaterGrid { hex, ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0)) };
        let spec = RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source: vec![Arc::new(path(51)), Arc::new(path(52))] };
        Node::new(NodeId(50), NodeKind::Repeat(spec))
    }

    fn mockup() -> Node {
        let mut n = Node::group(NodeId(50), vec![Arc::new(path(51))]);
        let corners = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 1.0)];
        n.extras_mut().mockup = Some(Box::new(MockupSpec { corners, aspect: 1.0, bend: [0.0; 2], relief: None, placement: Placement::FULL }));
        n
    }

    const NONE: LateValues = LateValues {
        smooth_midpoints: false,
        brush_profile: false,
        envelope_strokes: false,
        blend_strokes: false,
        hex_grid: false,
        mockup: false,
        paragraph_characters: false,
        character_styles: false,
    };
    const SMOOTH: LateValues = LateValues { smooth_midpoints: true, ..NONE };

    /// Each setting of an object counts when the art shows it, and is reported as its own kind.
    #[test]
    fn an_object_counts_when_it_draws_with_a_late_setting() {
        let brush = LateValues { brush_profile: true, ..NONE };
        let strokes = LateValues { envelope_strokes: true, ..NONE };
        let steps = LateValues { blend_strokes: true, ..NONE };
        for (case, node, want) in [
            ("a plain path", path(50), NONE),
            ("a smooth midpoint", filled(smooth()), SMOOTH),
            ("a smooth midpoint at the center", filled(gradient(0.5, MidpointCurve::Smooth)), NONE),
            ("a straight midpoint", filled(gradient(0.25, MidpointCurve::Straight)), NONE),
            ("a brush that follows the profile", brushed(true, true, true), brush),
            ("a brush with a size of its own", brushed(true, true, false), NONE),
            ("a brush without a profile", brushed(true, false, true), NONE),
            ("a profile without a brush", brushed(false, true, true), NONE),
            ("an envelope that keeps the stroke weight", envelope(true, true), strokes),
            ("an envelope that bends the strokes", envelope(true, false), NONE),
            ("an envelope that leaves the appearance alone", envelope(false, true), NONE),
            ("a blend with rings", blend(true, false), steps),
            ("a blend of stroke edges", blend(false, true), steps),
            ("a plain blend", blend(false, false), NONE),
            ("a hex grid", repeater(Some(HexGrid::default())), LateValues { hex_grid: true, ..NONE }),
            ("a plain grid", repeater(None), NONE),
            ("a mockup", mockup(), LateValues { mockup: true, ..NONE }),
        ] {
            let brush = json!([{"name": "B", "art": &node}]);
            assert_eq!(with(node).late_values(), want, "{case}");
            let mut d = blank();
            d.unknown.insert(BRUSHES.into(), brush);
            assert_eq!(d.late_values(), want, "{case} in a brush");
        }
    }

    /// A smooth midpoint is found in every place a document holds a paint.
    #[test]
    fn a_smooth_midpoint_is_found_wherever_a_document_holds_a_paint() {
        let type_with = |change: &dyn Fn(&mut crate::TextObject)| {
            let mut t = crate::TextObject::point(Point::new(10.0, 10.0), "Aa", crate::CharStyle::default());
            change(&mut t);
            with(Node::new(NodeId(50), NodeKind::Text(Box::new(t))))
        };
        let changed = |change: &dyn Fn(&mut Document)| {
            let mut d = blank();
            change(&mut d);
            d
        };
        let art = || Arc::new(filled(smooth()));
        let attrs = || json!({"fill": smooth()}).as_object().unwrap().clone();
        let mut instance = Node::new(NodeId(50), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        instance.extras_mut().symbol_overrides = vec![crate::SymbolOverride { fill: Some(smooth()), ..Default::default() }];
        let look = (*filled(smooth()).appearance).clone();
        let edge = EdgeEdit { source: 0, sides: [vec![], vec![]], anchor: Point::ZERO, erase: false, paint: Some(look.clone()) };
        let mut shaped = Node::group(NodeId(50), vec![]);
        shaped.extras_mut().shaper = Some(Box::new(ShaperSpec { faces: vec![], edges: vec![edge] }));
        let style: crate::GraphicStyle = serde_json::from_value(json!({"name": "G", "appearance": look})).unwrap();
        let swatch = || Swatch { name: "G".into(), paint: smooth(), global: false, spot: false };
        for (place, d) in [
            ("a mask", with(path(50).with_mask(Some(Box::new(OpacityMask::new(filled(smooth()), true)))))),
            ("a group", with(Node::group(NodeId(60), vec![art()]))),
            ("characters", type_with(&|t| t.runs[0].style.fill = smooth())),
            ("a type path", type_with(&|t| t.type_path_paint = Some(Box::new((*filled(smooth()).appearance).clone())))),
            ("an override of an instance", with(instance)),
            ("an edit of a Shaper group", with(shaped)),
            ("a graphic style", changed(&|d| d.graphic_styles.push(style.clone()))),
            ("a symbol", changed(&|d| d.symbols.push(Symbol { name: "S".into(), art: art(), dynamic: false }))),
            ("a pattern", changed(&|d| d.patterns.push(crate::PatternDef::new("T", vec![art()])))),
            ("a swatch", changed(&|d| d.swatches.push(swatch()))),
            ("a swatch in a color group", changed(&|d| d.swatch_groups.push(SwatchGroup { name: "C".into(), swatches: vec![swatch()] }))),
            ("a character style", changed(&|d| d.char_styles.push(TextStyleDef::new("C", attrs())))),
        ] {
            assert_eq!(d.late_values(), SMOOTH, "{place}");
        }
    }

    /// Styles count whether or not art uses them: a paragraph style with character attributes, whose
    /// gradient counts as one too, a character style that sets a late setting even at its default, and
    /// a Repeater style with a hex grid.
    #[test]
    fn a_style_counts_with_settings_of_its_own() {
        let styles = LateValues { character_styles: true, ..NONE };
        for (case, attrs, want) in [
            ("a size", json!({"size": 20.0}), NONE),
            ("an opacity", json!({"fill_opacity": 0.3}), styles),
            ("the default opacity", json!({"stroke_opacity": 1.0}), styles),
            ("a Line Breaking Option", json!({"warichuCharsAfter": 1}), styles),
            ("a PostScript name", json!({"font_postscript": "Sample-Bold"}), styles),
        ] {
            let mut d = blank();
            d.char_styles.push(TextStyleDef::new("C", attrs.as_object().unwrap().clone()));
            assert_eq!(d.late_values(), want, "{case}");
        }
        for (hex, want) in [(Some(HexGrid::default()), LateValues { hex_grid: true, ..NONE }), (None, NONE)] {
            let mut d = blank();
            let grid = RepeaterGrid { hex, ..RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0)) };
            d.repeater_styles.insert("R".into(), grid);
            assert_eq!(d.late_values(), want, "{hex:?}");
        }
        let chars = LateValues { paragraph_characters: true, ..NONE };
        for (case, char_attrs, want) in [
            ("none", json!({}), NONE),
            ("a size", json!({"size": 20.0}), chars),
            ("a smooth gradient", json!({"fill": smooth()}), LateValues { smooth_midpoints: true, ..chars }),
        ] {
            let mut d = blank();
            let style = TextStyleDef { char_attrs: char_attrs.as_object().unwrap().clone(), ..TextStyleDef::new("P", Default::default()) };
            d.para_styles.push(style);
            assert_eq!(d.late_values(), want, "{case}");
        }
    }
}
