//! Mojikumi presets introduced in VectorCraft 0.28 require native file version 6 when used alone.
//! Earlier saves use the closest known presets. Custom sets keep their bases and use a preset fallback.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::halftone_radii::{BRUSHES, fix_objects};
use crate::{ChangedMasks, Document, Mojikumi, Node, NodeKind, ParaStyle};

/// The key of a paragraph's set, in type and in a paragraph style.
const MOJIKUMI: &str = "mojikumi";

/// The closest preset in VectorCraft 0.27 when it lacks `m`.
pub(crate) fn known(m: Mojikumi) -> Option<Mojikumi> {
    match m {
        Mojikumi::GyomatsuYakumonoZenkakuOrHankaku | Mojikumi::BetaGumi => Some(Mojikumi::LineEndHalf),
        Mojikumi::TsumeGumi => Some(Mojikumi::YakumonoHankaku),
        Mojikumi::None
        | Mojikumi::LineEndHalf
        | Mojikumi::YakumonoHankaku
        | Mojikumi::GyomatsuYakumonoHankaku
        | Mojikumi::GyomatsuYakumonoZenkaku
        | Mojikumi::YakumonoZenkaku => None,
    }
}

/// [`known`] for the saved name `v` of a set.
fn known_name(v: &Value) -> Option<Mojikumi> {
    known(serde_json::from_value(v.clone()).ok()?)
}

/// The fallback for a late preset on a paragraph without a custom set.
fn known_for(p: &ParaStyle) -> Option<Mojikumi> {
    if p.mojikumi_set.is_some() {
        return None;
    }
    known(p.mojikumi)
}

/// Do the paragraphs of `n`'s type or of its graph's labels name a set earlier apps lack?
fn has_late(n: &Node) -> bool {
    let late = |p: &ParaStyle| known_for(p).is_some();
    let labels = n.extras().graph.as_deref().map(|g| &g.label_styles);
    let mut labels = labels.into_iter().flat_map(|l| [&l.values_para, &l.categories_para, &l.legend_para]).flatten();
    labels.any(late) || matches!(&n.kind, NodeKind::Text(t) if t.para_styles().any(late))
}

/// Replace a late preset on `p` with its fallback.
fn store_para(p: &mut ParaStyle) {
    let Some(set) = known_for(p) else { return };
    p.mojikumi = set;
}

/// Look for late preset names in paragraph style attributes or brush art, skipping custom sets and effect parameters.
fn json_has_late(key: &str, v: &Value) -> bool {
    match (key, v) {
        (MOJIKUMI, v) => known_name(v).is_some(),
        ("mojikumi_set" | "params", _) => false,
        (_, Value::Object(m)) => {
            let custom = m.get("mojikumi_set").is_some_and(|set| !set.is_null());
            m.iter().any(|(k, v)| !(custom && k == MOJIKUMI) && json_has_late(k, v))
        }
        (_, Value::Array(a)) => a.iter().any(|v| json_has_late("", v)),
        _ => false,
    }
}

/// Replace the late preset names that [`json_has_late`] looks for, also beside a custom set.
fn store_json(key: &str, v: &mut Value) {
    match (key, v) {
        (MOJIKUMI, v) => {
            if let Some(set) = known_name(v) {
                *v = json!(set);
            }
        }
        ("mojikumi_set" | "params", _) => (),
        (_, Value::Object(m)) => m.iter_mut().for_each(|(k, v)| store_json(k, v)),
        (_, Value::Array(a)) => a.iter_mut().for_each(|v| store_json("", v)),
        _ => (),
    }
}

/// Put the known sets in `n`'s subtree, copying only the objects on the way to them. `masks` is for all the trees
/// of one document.
fn store_node(n: &mut Arc<Node>, masks: &mut ChangedMasks) {
    let mut store = |n: &mut Node| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.para_styles_mut().for_each(store_para);
        }
        if let Some(g) = n.extras_if_any().and_then(|x| x.graph.as_deref_mut()) {
            let l = &mut g.label_styles;
            [&mut l.values_para, &mut l.categories_para, &mut l.legend_para].into_iter().flatten().for_each(store_para);
        }
    };
    fix_objects(n, &has_late, &mut store, masks);
}

impl Document {
    /// Find late Mojikumi presets that require VectorCraft 0.28, excluding custom sets.
    pub fn has_late_mojikumi(&self) -> bool {
        self.any_saved_object(&has_late)
            || self
                .para_styles
                .iter()
                .any(|s| s.attrs.get("mojikumi_set").is_none_or(Value::is_null) && s.attrs.get(MOJIKUMI).is_some_and(|v| known_name(v).is_some()))
            || self.unknown.get(BRUSHES).is_some_and(|b| json_has_late(BRUSHES, b))
    }

    /// Put the base of a paragraph style's custom set back in its preset, where
    /// [`Document::store_known_mojikumi`] wrote the fallback of that base.
    pub fn restore_style_mojikumi(&mut self) {
        for s in &mut self.para_styles {
            let Some(base) = s.attrs.get("mojikumi_set").and_then(|set| set.get("base")).cloned() else { continue };
            let Some(fallback) = known_name(&base) else { continue };
            if let Some(preset) = s.attrs.get_mut(MOJIKUMI).filter(|v| **v == json!(fallback)) {
                *preset = base;
            }
        }
    }

    /// Store Mojikumi preset fallbacks for older apps, including beside the custom sets of paragraph styles and brush art.
    /// Returns `true` if a late preset without a custom set was replaced.
    pub fn store_known_mojikumi(&mut self) -> bool {
        let has_late = self.has_late_mojikumi();
        for s in &mut self.para_styles {
            if let Some(v) = s.attrs.get_mut(MOJIKUMI) {
                store_json(MOJIKUMI, v);
            }
        }
        if let Some(b) = self.unknown.get_mut(BRUSHES) {
            store_json(BRUSHES, b);
        }
        if !has_late {
            return false;
        }
        let mut masks = ChangedMasks::default();
        for l in &mut self.layers {
            store_node(l, &mut masks);
        }
        for s in &mut self.symbols {
            store_node(&mut s.art, &mut masks);
        }
        for p in self.patterns.iter_mut().chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut())) {
            p.art.iter_mut().for_each(|art| store_node(art, &mut masks));
        }
        for g in &mut self.graph_designs {
            store_node(&mut g.art, &mut masks);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CharStyle, Effect, MojikumiSet, OpacityMask, Symbol, TextObject, TextStyleDef};

    fn text(id: u64, para: ParaStyle) -> Node {
        let mut t = TextObject::point(craft_geom::Point::new(10.0, 10.0), "「あ」", CharStyle::default());
        t.para = para;
        Node::new(crate::NodeId(id), NodeKind::Text(Box::new(t)))
    }

    fn with_set(mojikumi: Mojikumi) -> ParaStyle {
        ParaStyle { mojikumi, ..ParaStyle::default() }
    }

    /// Late presets are replaced across saved art and styles, with custom sets and effect parameters preserved.
    #[test]
    fn late_mojikumi_sets_are_found_and_replaced_wherever_a_file_names_them() {
        let blank = || Document::new(100.0, 100.0);
        let with_text = |node: Node| {
            let mut d = blank();
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, node).unwrap();
            d
        };
        let typed = with_text(text(50, with_set(Mojikumi::BetaGumi)));
        let mask = OpacityMask::new(text(51, with_set(Mojikumi::BetaGumi)), true);
        let masked = with_text(text(50, ParaStyle::default()).with_mask(Some(Box::new(mask))));
        let mut labeled = Node::group(crate::NodeId(50), vec![]);
        let labels = crate::graph::LabelStyles { legend_para: Some(with_set(Mojikumi::BetaGumi)), ..Default::default() };
        labeled.extras_mut().graph = Some(Box::new(crate::graph::GraphSpec { label_styles: labels, ..Default::default() }));
        let labeled = with_text(labeled);
        let mut symbol = blank();
        symbol.symbols.push(Symbol { name: "S".into(), art: Arc::new(text(50, with_set(Mojikumi::BetaGumi))), dynamic: false });
        let mut brush = blank();
        brush.unknown.insert(BRUSHES.into(), json!([{"name": "B", "art": text(50, with_set(Mojikumi::BetaGumi))}]));
        let tile = |id| crate::PatternDef::new("T", vec![Arc::new(text(id, with_set(Mojikumi::BetaGumi)))]);
        let mut pattern = blank();
        pattern.patterns.push(tile(50));
        let mut edited = blank();
        let layer = edited.layers[0].id;
        edited.pattern_edit = Some(crate::PatternEdit { pattern: "T".into(), layer, original: Some(tile(50)) });
        let mut design = blank();
        design.graph_designs.push(crate::GraphDesign { name: "D".into(), art: Arc::new(text(50, with_set(Mojikumi::BetaGumi))) });
        for (place, mut d) in [
            ("type", typed),
            ("a mask", masked),
            ("graph labels", labeled),
            ("a symbol", symbol),
            ("a pattern", pattern),
            ("a pattern before its edit", edited),
            ("a graph design", design),
            ("a brush", brush),
        ] {
            assert!(d.has_late_mojikumi(), "{place}");
            assert!(d.store_known_mojikumi(), "{place}");
            assert!(!d.has_late_mojikumi(), "{place}");
            let saved = serde_json::to_string(&d).unwrap();
            assert!(!saved.contains("betaGumi"), "{place}: {saved}");
            assert!(saved.contains(r#""mojikumi":"lineEndHalf""#), "{place}: {saved}");
        }

        let set = MojikumiSet::new("Mine".into(), Mojikumi::BetaGumi);
        let custom_para = ParaStyle { mojikumi_set: Some(Arc::new(set.clone())), ..with_set(set.base) };
        let custom_type = text(50, custom_para);
        let mut custom = with_text(custom_type.clone());
        custom.mojikumi_sets.push(set.clone());
        let before = custom.clone();
        assert!(!custom.has_late_mojikumi());
        assert!(!custom.store_known_mojikumi());
        assert_eq!(custom, before);
        let saved = serde_json::to_string(&custom_type).unwrap();
        assert!(saved.contains(r#""mojikumi":"lineEndHalf""#), "{saved}");
        assert_eq!(serde_json::from_str::<Node>(&saved).unwrap(), custom_type);

        let mut effect_art = Node::group(crate::NodeId(50), vec![]);
        effect_art.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"mojikumi": "betaGumi"}), visible: true });
        let mut effect_brush = blank();
        effect_brush.unknown.insert(BRUSHES.into(), json!([{"name": "B", "art": effect_art}]));
        let before = effect_brush.clone();
        assert!(!effect_brush.has_late_mojikumi());
        assert!(!effect_brush.store_known_mojikumi());
        assert_eq!(effect_brush, before);

        let custom_value = json!(set);
        let attrs = [(MOJIKUMI.to_string(), json!("betaGumi")), ("mojikumi_set".to_string(), custom_value.clone())];
        effect_brush.para_styles.push(TextStyleDef::new("P", attrs.into_iter().collect()));
        assert!(!effect_brush.has_late_mojikumi());
        assert!(!effect_brush.store_known_mojikumi());
        assert_eq!(effect_brush.para_styles[0].attrs[MOJIKUMI], "lineEndHalf");
        assert_eq!(effect_brush.para_styles[0].attrs["mojikumi_set"], custom_value);
        assert_eq!(effect_brush.unknown, before.unknown);
        effect_brush.restore_style_mojikumi();
        assert_eq!(effect_brush.para_styles[0].attrs[MOJIKUMI], "betaGumi", "the base of its set again");
        effect_brush.para_styles[0].attrs[MOJIKUMI] = json!("none");
        effect_brush.restore_style_mojikumi();
        assert_eq!(effect_brush.para_styles[0].attrs[MOJIKUMI], "none", "not the fallback");

        let brush_with = |set: Value| {
            let mut d = blank();
            d.unknown.insert(BRUSHES.into(), json!([{"art": {"para": {"mojikumi": "betaGumi", "mojikumi_set": set}}}]));
            d
        };
        let mut custom_brush = brush_with(custom_value.clone());
        assert!(!custom_brush.has_late_mojikumi());
        assert!(!custom_brush.store_known_mojikumi());
        assert_eq!(custom_brush.unknown[BRUSHES][0]["art"]["para"], json!({"mojikumi": "lineEndHalf", "mojikumi_set": custom_value}));
        let mut preset_brush = brush_with(Value::Null);
        assert!(preset_brush.has_late_mojikumi());
        assert!(preset_brush.store_known_mojikumi());

        let mut preset_style = blank();
        let attrs = [(MOJIKUMI.to_string(), json!("betaGumi")), ("other".to_string(), json!({"mojikumi": "none"}))];
        preset_style.para_styles.push(TextStyleDef::new("P", attrs.into_iter().collect()));
        assert!(preset_style.has_late_mojikumi());
        assert!(preset_style.store_known_mojikumi());
        assert!(!preset_style.has_late_mojikumi());
        assert_eq!(preset_style.para_styles[0].attrs[MOJIKUMI], "lineEndHalf");

        let mut plain = with_text(text(50, with_set(Mojikumi::YakumonoHankaku)));
        let before = plain.clone();
        assert!(!plain.store_known_mojikumi());
        assert_eq!(plain, before);
    }
}
