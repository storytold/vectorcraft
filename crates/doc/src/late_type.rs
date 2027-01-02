//! Character settings that VectorCraft 0.28 added to version 5 files. VectorCraft 0.27 opens such a
//! file without them, draws the type without them, and leaves them out when it saves the file again.

use std::cell::OnceCell;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::halftone_radii::BRUSHES;
use crate::symbol_overrides::painted_type;
use crate::{CharStyle, Document, Node, NodeKind};

/// The saved names of the settings that [`LateType`] reports.
const LATE: [&str; 4] = ["fill_opacity", "stroke_opacity", "warichuCharsBefore", "warichuCharsAfter"];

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
/// does not draw with the paint of its run.
fn has_style(n: &Node, test: &dyn Fn(&CharStyle) -> bool) -> bool {
    let labels = n.extras().graph.as_deref().map(|g| &g.label_styles);
    let mut labels = labels.into_iter().flat_map(|l| [&l.values, &l.categories, &l.legend]).flatten();
    labels.any(test) || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_none() && test(&r.style)))
}

/// Does any object in JSON `v` (brush definitions) pass `test`, which gets its keys and the object?
fn any_json_object(v: &Value, test: &dyn Fn(&Map<String, Value>, &Value) -> bool) -> bool {
    match v {
        Value::Object(m) => test(m, v) || m.values().any(|v| any_json_object(v, test)),
        Value::Array(a) => a.iter().any(|v| any_json_object(v, test)),
        _ => false,
    }
}

/// Does a character style with one of the [`LATE`] settings in JSON `v` (brush definitions) pass
/// `test`?
fn json_has_style(v: &Value, test: &dyn Fn(&CharStyle) -> bool) -> bool {
    any_json_object(v, &|m, v| LATE.iter().any(|k| m.contains_key(*k)) && CharStyle::deserialize(v).is_ok_and(|st| test(&st)))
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
            symbol.is_some_and(|s| painted_type(&s.art, overrides).any(|n| has_style(&n, &CharStyle::is_see_through)))
        };
        let brushes = self.unknown.get(BRUSHES);
        let any =
            |test: &dyn Fn(&CharStyle) -> bool| self.any_saved_object(&|n| has_style(n, test)) || brushes.is_some_and(|b| json_has_style(b, test));
        let any_painted = || {
            let in_brush = |m: &Map<String, Value>, v: &Value| m.contains_key("symbol_overrides") && Node::deserialize(v).is_ok_and(|n| painted(&n));
            self.any_saved_object(&painted) || brushes.is_some_and(|b| any_json_object(b, &in_brush))
        };
        LateType { see_through: any(&CharStyle::is_see_through) || any_painted(), warichu_breaks: any(&CharStyle::has_warichu_breaks) }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;

    use serde::de::{Error, Visitor};
    use serde::{Deserializer, forward_to_deserialize_any};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::{OpacityMask, Symbol, TextObject};

    /// The names of the character settings in files of VectorCraft 0.27.
    const IN_0_27: &[&str] = &[
        "font_family",
        "font_style",
        "font_version",
        "fontAxes",
        "size",
        "leading",
        "tracking",
        "kerning",
        "kerningBefore",
        "akiLeft",
        "akiRight",
        "tsume",
        "opticalKerning",
        "baseline_shift",
        "h_scale",
        "v_scale",
        "rotation",
        "fill",
        "stroke",
        "stroke_width",
        "underline",
        "strikethrough",
        "all_caps",
        "features",
        "style_name",
        "overprint_fill",
        "overprint_stroke",
        "stroke_cap",
        "stroke_join",
        "stroke_miter_limit",
        "stroke_dash",
        "stroke_align",
        "position",
        "small_caps",
        "charAlign",
        "charDirection",
        "kashidas",
        "proportionalMetrics",
        "tateChuYoko",
        "tcyUpDown",
        "tcyLeftRight",
        "standardVerticalRoman",
        "warichu",
        "warichuLines",
        "warichuGap",
        "warichuScale",
        "warichuAlign",
        "digits",
        "diacriticHorizontal",
        "diacriticVertical",
        "fontHeightReference",
        "noBreak",
        "language",
        "glyphAlternate",
        "glyphForm",
    ];

    /// Newer settings that a save for VectorCraft 0.27 does not report, each with the reason.
    const UNREPORTED: [(&str, &str); 2] =
        [("font_postscript", "the type is set in the same font without it"), ("newType", "it is no part of the look of the type")];

    /// Takes the saved names of a struct's fields from its `Deserialize`.
    struct FieldNames<'a>(&'a Cell<&'static [&'static str]>);

    impl<'de> Deserializer<'de> for FieldNames<'_> {
        type Error = serde::de::value::Error;

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(Error::custom("not a struct"))
        }

        fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], _: V) -> Result<V::Value, Self::Error> {
            self.0.set(fields);
            Err(Error::custom("only the names are read"))
        }

        forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct
            newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }

    /// A character setting that VectorCraft 0.27 does not know needs a save warning ([`LateType`]),
    /// a newer file version, or a reason in `UNREPORTED`.
    #[test]
    fn every_character_setting_newer_than_0_27_is_reported_or_has_a_reason() {
        let names: Cell<&'static [&'static str]> = Cell::new(&[]);
        CharStyle::deserialize(FieldNames(&names)).unwrap_err();
        let mut saved = names.get().to_vec();
        let mut listed: Vec<&str> = IN_0_27.iter().copied().chain(LATE).chain(UNREPORTED.map(|(name, _)| name)).collect();
        saved.sort_unstable();
        listed.sort_unstable();
        assert_eq!(saved, listed, "a new character setting: give it a save warning, a file version or a reason");
    }

    fn see_through() -> CharStyle {
        CharStyle { fill_opacity: 0.3, ..CharStyle::default() }
    }

    fn text(style: CharStyle) -> Node {
        Node::new(crate::NodeId(50), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 10.0), "Aa", style))))
    }

    fn blank() -> Document {
        Document::new(100.0, 100.0)
    }

    fn with(node: Node) -> Document {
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
        for (place, d, want) in [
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
