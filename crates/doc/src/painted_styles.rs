//! Art with the built-in painted styles of VectorCraft 0.27 and earlier. Since 0.28 the filters of
//! those styles, with the settings they had, leave a flat shape black, white or without a texture, or
//! fade it toward one side. An appearance that is exactly one of those looks takes the look of the style of that name today when its document opens
//! ([`Document::migrate_painted_styles`]) or its graphic style library file (`.vcstyles`, before
//! version 3) is read ([`crate::style_libs::read`]). Any other appearance stays as it is, a painted
//! style with another color or setting too.

use std::cell::LazyCell;
use std::sync::{Arc, LazyLock};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::pucker_bloat::FULL_AMOUNT_SINCE;
use crate::style_libs::{StyleLibrary, builtin_style_library, fill, fx, stroke};
use crate::{Appearance, AppearanceItem, Document, Effect, Node, NodeKind, Shared, halftone_radii, placed_document, twist};

/// The first release (major, minor) whose painted styles have today's looks.
const TODAY_SINCE: (u64, u64) = (0, 28);

/// The looks of the painted styles that changed, each with the one its style has today.
static LOOKS: LazyLock<Vec<(Appearance, Shared<Appearance>)>> = LazyLock::new(|| {
    use AppearanceItem::{Fill as F, Stroke as S};
    let look = |library: &str, name: &str, items: Vec<AppearanceItem>, effect: Effect| {
        let today = builtin_style_library(library)?.style(name)?.appearance.clone();
        Some((Appearance { items, effects: vec![effect], contents_index: None }, Shared::new(today)))
    };
    [
        look(
            "painted-sketched",
            "Washed Blue",
            vec![F(fill("#8ab9c9"))],
            fx("artistic.watercolor", json!({"brushDetail": 8.0, "shadowIntensity": 2.0, "texture": 2.0})),
        ),
        look(
            "painted-sketched",
            "Bristle Ochre",
            vec![F(fill("#c4975a")), S(stroke("#76533d", 1.0))],
            fx("artistic.dryBrush", json!({"brushSize": 4.0, "brushDetail": 7.0, "texture": 2.0})),
        ),
        look(
            "painted-sketched",
            "Pastel Heather",
            vec![F(fill("#a78ca5"))],
            fx(
                "artistic.roughPastels",
                json!({
                    "strokeLength": 8.0,
                    "strokeDetail": 9.0,
                    "texture": "canvas",
                    "scaling": 100.0,
                    "relief": 5.0,
                    "lightDirection": "topLeft",
                    "invert": false
                }),
            ),
        ),
        look(
            "painted-sketched",
            "Charcoal Shade",
            vec![F(fill("#666666"))],
            fx("sketch.charcoal", json!({"thickness": 3.0, "detail": 3.0, "lightDarkBalance": 55.0})),
        ),
        look(
            "painted-sketched",
            "Ink Contour",
            vec![F(fill("#d9e2df")), S(stroke("#26323b", 1.0))],
            fx("brushStrokes.inkOutlines", json!({"strokeLength": 6.0, "darkIntensity": 24.0, "lightIntensity": 8.0})),
        ),
        look(
            "painted-sketched",
            "Wet Ink",
            vec![F(fill("#637b85"))],
            fx("brushStrokes.sumiE", json!({"strokeWidth": 7.0, "strokePressure": 5.0, "contrast": 20.0})),
        ),
        look(
            "textures",
            "Damp Paper",
            vec![F(fill("#4895ef")), S(stroke("#3f37c9", 1.0))],
            fx("sketch.waterPaper", json!({"fiberLength": 12.0, "brightness": 55.0, "contrast": 60.0})),
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
});

/// The look that `a` takes today when it is one of the earlier [`LOOKS`].
fn today(a: &Appearance) -> Option<&'static Shared<Appearance>> {
    // Each look has one effect on the whole object.
    if a.effects.len() != 1 {
        return None;
    }
    LOOKS.iter().find(|(before, _)| before == a).map(|(_, now)| now)
}

/// Give each of `looks` that `take` accepts its look of today.
fn update<'a>(looks: impl IntoIterator<Item = &'a mut Appearance>, take: &dyn Fn() -> bool) {
    for a in looks {
        if let Some(now) = today(a).filter(|_| take()) {
            a.clone_from(now);
        }
    }
}

/// [`update`] the looks of `n` and its subtree, its opacity masks, type paths and Shaper edits included.
fn update_tree(n: &mut Arc<Node>, take: &dyn Fn() -> bool) {
    let n = Arc::make_mut(n);
    if let Some(now) = today(&n.appearance).filter(|_| take()) {
        // Objects with one style go on sharing one look.
        n.appearance = now.clone();
    }
    if let NodeKind::Text(t) = &mut n.kind {
        update(t.type_path_paint.as_deref_mut(), take);
    }
    if let Some(x) = n.extras_if_any() {
        if let Some(m) = x.mask.as_mut() {
            update_tree(&mut m.art, take);
        }
        if let Some(s) = x.shaper.as_mut() {
            update(s.looks_mut(), take);
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        update_tree(c, take);
    }
}

/// [`update`] the looks in JSON `v` (brush definitions): those of objects, type paths and Shaper
/// edits are the JSON objects with `items` and `effects`. Their other members are kept.
fn update_brushes(v: &mut Value, take: &dyn Fn() -> bool) {
    let is_look = v.get("items").is_some() && v.get("effects").is_some();
    let now = if is_look { Appearance::deserialize(&*v).ok().and_then(|a| today(&a)) } else { None };
    let now = now.filter(|_| take()).and_then(|now| serde_json::to_value(&**now).ok());
    match (v, now) {
        (Value::Object(look), Some(Value::Object(now))) => look.extend(now),
        (v, _) => update_members(v, take),
    }
}

/// [`update_brushes`] the members of `v`.
fn update_members(v: &mut Value, take: &dyn Fn() -> bool) {
    match v {
        Value::Object(m) => m.values_mut().for_each(|v| update_brushes(v, take)),
        Value::Array(a) => a.iter_mut().for_each(|v| update_brushes(v, take)),
        _ => {}
    }
}

/// Give the painted styles of a graphic style library, its patterns and its brushes their looks of today.
pub(crate) fn update_library(lib: &mut StyleLibrary) {
    let take = || true;
    update(lib.styles.iter_mut().map(|g| &mut g.appearance), &take);
    lib.patterns.iter_mut().flat_map(|p| &mut p.art).for_each(|n| update_tree(n, &take));
    lib.brushes.iter_mut().for_each(|b| update_brushes(b, &take));
}

impl Document {
    /// A document that VectorCraft 0.27 or earlier saved: give each appearance that is exactly a
    /// built-in painted style of that time the look the style has today, in the art, symbols,
    /// patterns (and the one being edited as it was), graph designs, opacity masks, Shaper edits,
    /// type paths, graphic styles and brushes. `generator` gives the app named in the file and is
    /// called only when there is such an appearance. A document of version 4 or later stays as it is,
    /// as only 0.28 and later write one. Call it before the conversions that bring the
    /// document to today's version.
    pub fn migrate_painted_styles(&mut self, generator: impl FnOnce() -> Option<String>) {
        if self.version >= FULL_AMOUNT_SINCE {
            return;
        }
        let earlier = LazyCell::new(|| !twist::written_since(generator().as_deref(), TODAY_SINCE));
        let take = || *earlier;
        placed_document::roots_mut(self).for_each(|n| update_tree(n, &take));
        let edited = self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut());
        edited.flat_map(|p| &mut p.art).for_each(|n| update_tree(n, &take));
        update(self.graphic_styles.iter_mut().map(|g| &mut g.appearance), &take);
        if let Some(b) = self.unknown.get_mut(halftone_radii::BRUSHES) {
            update_brushes(b, &take);
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};

    use super::*;
    use crate::{GraphicStyle, NodeId, PatternDef};

    const EARLIER: &str = "VectorCraft 0.27.0";

    fn square(id: u64, look: Appearance) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
    }

    /// A version 3 document with `look` on an object, a mask, a pattern tile, a style and a brush.
    fn document(look: &Appearance) -> Document {
        let mut d = Document::new(100.0, 100.0);
        d.version = 3;
        let id = d.alloc_id();
        let l = d.layers[0].id;
        let mask = crate::OpacityMask::new(square(900, look.clone()), true);
        d.insert(Some(l), 0, square(id.0, look.clone()).with_mask(Some(Box::new(mask)))).unwrap();
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(901, look.clone()))]));
        d.graphic_styles.push(GraphicStyle::new("Painted", look.clone()));
        d.unknown.insert(halftone_radii::BRUSHES.into(), json!([{"art": serde_json::to_value(square(902, look.clone())).unwrap()}]));
        d
    }

    /// The looks that [`document`] put into `d`.
    fn looks(d: &Document) -> [Appearance; 5] {
        let n = &d.layers[0].children().unwrap()[0];
        let brush: Node = serde_json::from_value(d.unknown[halftone_radii::BRUSHES][0]["art"].clone()).unwrap();
        [
            (*n.appearance).clone(),
            (*n.extras().mask.as_ref().unwrap().art.appearance).clone(),
            (*d.patterns.last().unwrap().art[0].appearance).clone(),
            d.graphic_styles.last().unwrap().appearance.clone(),
            (*brush.appearance).clone(),
        ]
    }

    fn all(look: &Appearance) -> [Appearance; 5] {
        std::array::from_fn(|_| look.clone())
    }

    #[test]
    fn earlier_painted_styles_take_their_looks_of_today_everywhere() {
        assert_eq!(LOOKS.len(), 7);
        for (before, now) in LOOKS.iter() {
            let mut d = document(before);
            d.migrate_painted_styles(|| Some(EARLIER.into()));
            assert_eq!(looks(&d), all(now));
        }
    }

    /// Shaper edits, type paths, symbols, graph designs and the pattern that Cancel puts back.
    #[test]
    fn earlier_painted_styles_change_in_edits_type_paths_and_definitions() {
        use crate::shaper::{FaceEdit, FaceSelector, ShaperSpec};
        let (before, now) = &LOOKS[0];
        let mut d = Document::new(100.0, 100.0);
        d.version = 3;
        let face = FaceEdit {
            selector: FaceSelector { sources: vec![0], anchor: craft_geom::Point::ZERO },
            erase: false,
            erase_edges: false,
            paint_source: None,
            merge: None,
            paint: Some(before.clone()),
        };
        let mut shaper = Node::group(d.alloc_id(), vec![]);
        shaper.extras_mut().shaper = Some(Box::new(ShaperSpec { faces: vec![face], edges: vec![] }));
        let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "a", crate::CharStyle::default());
        text.type_path_paint = Some(Box::new(before.clone()));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, shaper).unwrap();
        d.insert(Some(l), 1, text).unwrap();
        let art = |id| Arc::new(square(id, before.clone()));
        d.symbols.push(crate::Symbol { name: "Mark".into(), art: art(900), dynamic: false });
        d.graph_designs.push(crate::GraphDesign { name: "Bar".into(), art: art(901) });
        let original = PatternDef::new("Tile", vec![art(902)]);
        d.pattern_edit = Some(crate::PatternEdit { pattern: "Tile".into(), layer: l, original: Some(original) });
        d.migrate_painted_styles(|| Some(EARLIER.into()));
        let children = d.layers[0].children().unwrap();
        let NodeKind::Text(text) = &children[1].kind else { panic!("the second object is text") };
        let original = d.pattern_edit.as_ref().and_then(|e| e.original.as_ref()).unwrap();
        let got = [
            children[0].extras().shaper.as_ref().unwrap().faces[0].paint.as_ref().unwrap(),
            text.type_path_paint.as_deref().unwrap(),
            &*d.symbols.last().unwrap().art.appearance,
            &*d.graph_designs.last().unwrap().art.appearance,
            &*original.art[0].appearance,
        ];
        assert_eq!(got, [&**now; 5]);
    }

    /// A brush keeps the members this version does not read, and a look it cannot read.
    #[test]
    fn a_brush_keeps_its_other_members() {
        let (before, now) = &LOOKS[0];
        let mut look = serde_json::to_value(before).unwrap();
        look["later"] = json!(1);
        let broken = json!({"items": 5, "effects": []});
        let mut brush = json!({"typePath": look, "appearance": broken});
        update_brushes(&mut brush, &|| true);
        assert_eq!((&brush["typePath"]["later"], &brush["appearance"]), (&json!(1), &broken));
        assert_eq!(Appearance::deserialize(&brush["typePath"]).unwrap(), **now);
    }

    #[test]
    fn painted_styles_stay_in_a_document_a_later_app_saved() {
        let (before, _) = &LOOKS[0];
        let mut d = document(before);
        d.migrate_painted_styles(|| Some("VectorCraft 0.28.0-rc.44".into()));
        assert_eq!(looks(&d), all(before));
        d.version = FULL_AMOUNT_SINCE;
        d.migrate_painted_styles(|| Some(EARLIER.into()));
        assert_eq!(looks(&d), all(before), "a document of version 4");
        d.migrate_painted_styles(|| panic!("the app is not read for a document of version 4"));
        // A file that names no app is from an earlier one.
        d.version = 1;
        d.migrate_painted_styles(|| None);
        assert_eq!(looks(&d), all(&LOOKS[0].1));
    }

    #[test]
    fn only_the_exact_look_of_a_painted_style_changes() {
        let (before, _) = &LOOKS[0];
        let recolored = Appearance { items: vec![AppearanceItem::Fill(fill("#8ab9ca"))], ..before.clone() };
        let mut deeper = before.clone();
        deeper.effects[0].params["shadowIntensity"] = json!(3.0);
        let mut hidden = before.clone();
        hidden.effects[0].visible = false;
        let mut two = before.clone();
        two.effects.push(before.effects[0].clone());
        for look in [recolored, deeper, hidden, two] {
            let mut d = document(&look);
            d.migrate_painted_styles(|| panic!("the app is read only for a painted style"));
            assert_eq!(looks(&d), all(&look));
        }
    }

    #[test]
    fn a_library_file_before_version_3_takes_the_looks_of_today() {
        let (before, now) = &LOOKS[0];
        let lib = StyleLibrary {
            name: "Mine".into(),
            styles: vec![GraphicStyle::new("Painted", before.clone())],
            patterns: vec![PatternDef::new("Tile", vec![Arc::new(square(1, before.clone()))])],
            brushes: vec![json!({"typePath": before})],
            brush_seed_names: Default::default(),
        };
        let mut file: Value = serde_json::from_str(&crate::style_libs::write(&lib)).unwrap();
        for (version, want) in [(2, &**now), (3, before)] {
            file["version"] = json!(version);
            let read = crate::style_libs::read(&file.to_string(), "Mine").unwrap();
            let brush: Appearance = serde_json::from_value(read.brushes[0]["typePath"].clone()).unwrap();
            assert_eq!([&read.styles[0].appearance, &*read.patterns[0].art[0].appearance, &brush], [want; 3], "version {version}");
        }
    }
}
