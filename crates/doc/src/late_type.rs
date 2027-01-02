//! Character settings that VectorCraft 0.28 added to version 5 files. VectorCraft 0.27 opens such a
//! file without them, draws the type without them, and leaves them out when it saves the file again.

use std::cell::OnceCell;

use crate::halftone_radii::any_object;
use crate::symbol_overrides::painted_type;
use crate::text::TextRun;
use crate::{CharStyle, Document, Node, NodeKind};

/// The saved names of the settings that [`LateType`] reports.
pub(crate) const LATE: [&str; 4] = ["fill_opacity", "stroke_opacity", "warichuCharsBefore", "warichuCharsAfter"];

/// The kinds of character settings in a document that VectorCraft 0.27 draws differently and drops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LateType {
    /// Characters with a fill or stroke below 100% opacity ([`CharStyle::is_see_through`]).
    pub see_through: bool,
    /// Warichu with Line Breaking Options of its own ([`CharStyle::has_warichu_breaks`]).
    pub warichu_breaks: bool,
}

impl CharStyle {
    /// Do the characters draw a fill or a stroke whose own opacity is below 100%?
    pub fn is_see_through(&self) -> bool {
        (!self.fill.is_none() && self.fill_opacity < 1.0) || (self.has_stroke() && self.stroke_opacity < 1.0)
    }

    /// Are the characters Warichu with a Line Breaking Option that is not the default 1?
    pub fn has_warichu_breaks(&self) -> bool {
        self.warichu && (self.warichu_chars_before != 1 || self.warichu_chars_after != 1)
    }
}

/// Does a run of `n`'s type, or a style its graph's labels keep, pass `test`? An inline graphic
/// does not draw with the paint of its run, and a run without characters draws nothing.
fn has_style(n: &Node, test: &dyn Fn(&CharStyle) -> bool) -> bool {
    let labels = n.extras().graph.as_deref().map(|g| &g.label_styles);
    let mut labels = labels.into_iter().flat_map(|l| [&l.values, &l.categories, &l.legend]).flatten();
    let drawn = |r: &TextRun| r.inline.is_none() && !r.text.is_empty();
    labels.any(test) || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| drawn(r) && test(&r.style)))
}

/// Does `n`'s type have a run with an opacity below 100%, with or without a paint?
fn has_opacity(n: &Node) -> bool {
    has_style(n, &|st| st.fill_opacity < 1.0 || st.stroke_opacity < 1.0)
}

impl Document {
    /// The kinds of character settings that VectorCraft 0.27 does not know in the type of the
    /// document: in its art, symbols, patterns, graph designs, opacity masks and brushes, and in
    /// the styles that graph labels keep. The type of a dynamic symbol counts with the fill and stroke
    /// that an instance gives it too. A named style counts where type uses it, since each run holds
    /// its finished look.
    pub fn late_type(&self) -> LateType {
        let names = OnceCell::new();
        // Does instance `n` paint type of its symbol so that it is see-through?
        let painted = |n: &Node| {
            let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return false };
            let overrides = &n.extras().symbol_overrides;
            if overrides.is_empty() {
                return false;
            }
            let index = names.get_or_init(|| self.symbol_names()).get(symbol);
            let symbol = index.and_then(|i| self.symbols.get(*i));
            symbol.is_some_and(|s| painted_type(&s.art, overrides, has_opacity).any(|n| has_style(&n, &CharStyle::is_see_through)))
        };
        let [fill, stroke, before, after] = LATE;
        let brushes = self.brush_art_with(&[fill, stroke, before, after, "symbol_overrides"]);
        let any = |test: &dyn Fn(&Node) -> bool| self.any_saved_object(test) || brushes.iter().any(|n| any_object(n, test));
        LateType {
            see_through: any(&|n| has_style(n, &CharStyle::is_see_through)) || any(&painted),
            warichu_breaks: any(&|n| has_style(n, &CharStyle::has_warichu_breaks)),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::halftone_radii::BRUSHES;
    use crate::text::InlineArt;
    use crate::{OpacityMask, Symbol, TextObject};

    fn see_through() -> CharStyle {
        CharStyle { fill_opacity: 0.3, ..CharStyle::default() }
    }

    fn text(style: CharStyle) -> Node {
        Node::new(crate::NodeId(50), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 10.0), "Aa", style))))
    }

    pub(crate) fn blank() -> Document {
        Document::new(100.0, 100.0)
    }

    /// [`blank`] with `node` in its layer.
    pub(crate) fn with(node: Node) -> Document {
        let mut d = blank();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, node).unwrap();
        d
    }

    /// Only a setting that the characters draw with counts: the opacity of a fill or stroke they
    /// have, and the Line Breaking Options of Warichu.
    #[test]
    fn type_counts_when_it_draws_with_a_late_setting() {
        let black = || Paint::solid(Color::BLACK);
        let plain = CharStyle { fill: black(), ..CharStyle::default() };
        let stroked = CharStyle { stroke: black(), stroke_width: 1.0, ..plain.clone() };
        let opacity = LateType { see_through: true, ..LateType::default() };
        let breaks = LateType { warichu_breaks: true, ..LateType::default() };
        for (case, style, want) in [
            ("opaque", stroked.clone(), LateType::default()),
            ("a see-through fill", CharStyle { fill_opacity: 0.99, ..plain.clone() }, opacity),
            ("a clear fill", CharStyle { fill_opacity: 0.0, ..plain.clone() }, opacity),
            ("no fill", CharStyle { fill: Paint::None, fill_opacity: 0.3, ..plain.clone() }, LateType::default()),
            ("a see-through stroke", CharStyle { stroke_opacity: 0.3, ..stroked.clone() }, opacity),
            ("no stroke", CharStyle { stroke_opacity: 0.3, ..plain.clone() }, LateType::default()),
            ("a stroke without weight", CharStyle { stroke_opacity: 0.3, stroke_width: 0.0, ..stroked }, LateType::default()),
            ("default Warichu", CharStyle { warichu: true, ..plain.clone() }, LateType::default()),
            ("Warichu before a break", CharStyle { warichu: true, warichu_chars_before: 2, ..plain.clone() }, breaks),
            ("Warichu after a break", CharStyle { warichu: true, warichu_chars_after: 2, ..plain.clone() }, breaks),
            ("Warichu off", CharStyle { warichu_chars_after: 2, ..plain }, LateType::default()),
        ] {
            assert_eq!(with(text(style)).late_type(), want, "{case}");
        }
    }

    /// The opacity of a stroke that a symbol's type lacks counts when an instance gives it a stroke,
    /// with all the paints the instance gives that type.
    #[test]
    fn type_counts_with_the_paint_a_symbol_instance_gives_it() {
        let paint = |path: &[u32], stroke: Paint| crate::SymbolOverride { path: path.to_vec(), stroke: Some(stroke), ..Default::default() };
        let black = || Paint::solid(Color::BLACK);
        let faded = CharStyle { stroke_opacity: 0.3, stroke_width: 0.0, ..CharStyle::default() };
        let opacity = LateType { see_through: true, ..LateType::default() };
        for (case, overrides, want) in [
            ("no paint", vec![], LateType::default()),
            ("a stroke", vec![paint(&[0], black())], opacity),
            ("a stroke taken away again", vec![paint(&[0], black()), paint(&[0], Paint::None)], LateType::default()),
            ("a stroke on no object", vec![paint(&[7], black())], LateType::default()),
        ] {
            let mut instance = Node::new(crate::NodeId(60), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
            instance.extras_mut().symbol_overrides = overrides;
            let mut in_brush = blank();
            in_brush.unknown.insert(BRUSHES.into(), json!([{"name": "B", "art": &instance}]));
            for (place, mut d) in [("the art", with(instance)), ("a brush", in_brush)] {
                let art = Arc::new(Node::group(crate::NodeId(51), vec![Arc::new(text(faded.clone()))]));
                d.symbols.push(Symbol { name: "S".into(), art, dynamic: true });
                assert_eq!(d.late_type(), want, "{case} in {place}");
            }
        }
    }

    /// See-through type is found in every place a file holds type, and a brush's JSON is read as type.
    #[test]
    fn late_type_is_found_wherever_a_file_holds_type() {
        let want = LateType { see_through: true, ..LateType::default() };
        let masked = text(CharStyle::default()).with_mask(Some(Box::new(OpacityMask::new(text(see_through()), true))));
        let mut labeled = Node::group(crate::NodeId(50), vec![]);
        let label_styles = crate::graph::LabelStyles { legend: Some(see_through()), ..Default::default() };
        labeled.extras_mut().graph = Some(Box::new(crate::graph::GraphSpec { label_styles, ..Default::default() }));
        let mut symbol = blank();
        symbol.symbols.push(Symbol { name: "S".into(), art: Arc::new(text(see_through())), dynamic: false });
        let mut pattern = blank();
        pattern.patterns.push(crate::PatternDef::new("T", vec![Arc::new(text(see_through()))]));
        let mut design = blank();
        design.graph_designs.push(crate::GraphDesign { name: "D".into(), art: Arc::new(text(see_through())) });
        let brush = |art: Value| {
            let mut d = blank();
            d.unknown.insert(BRUSHES.into(), json!([{"name": "B", "art": art}]));
            d
        };
        // An inline graphic does not draw with the paint of its run.
        let mut inline = TextObject::point(craft_geom::Point::new(10.0, 10.0), "", CharStyle::default());
        inline.runs = vec![TextRun::inline(InlineArt::new("S"), see_through())];
        let inline = Node::new(crate::NodeId(50), NodeKind::Text(Box::new(inline)));
        // Empty type keeps the style that new characters get.
        let mut empty = TextObject::point(craft_geom::Point::new(10.0, 10.0), "", CharStyle::default());
        empty.runs = vec![TextRun::new("", see_through())];
        for (place, d, want) in [
            ("empty type", with(Node::new(crate::NodeId(50), NodeKind::Text(Box::new(empty)))), LateType::default()),
            ("an inline graphic in a brush", brush(json!(inline)), LateType::default()),
            ("an inline graphic", with(inline), LateType::default()),
            ("a mask", with(masked), want),
            ("graph labels", with(labeled), want),
            ("a symbol", symbol, want),
            ("a pattern", pattern, want),
            ("a graph design", design, want),
            ("a brush", brush(json!(text(see_through()))), want),
            ("a brush with opaque type", brush(json!(text(CharStyle::default()))), LateType::default()),
            ("a brush with such a name on no type", brush(json!({"params": {"fill_opacity": 0.3}})), LateType::default()),
        ] {
            assert_eq!(d.late_type(), want, "{place}");
        }
    }
}
