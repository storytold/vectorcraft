//! The Pucker & Bloat effect's amount in saved documents. Since document version 4
//! ([`FULL_AMOUNT_SINCE`]) the amount is the share of its way to the center each anchor moves, so
//! 100 brings the anchors to the center. In earlier documents an anchor moved half its amount:
//! those amounts are halved when a document opens ([`Document::migrate_pucker_bloat`]) and doubled
//! back in a file for an earlier app ([`Document::store_legacy_pucker_bloat`]), so the anchors stay
//! where they were (an amount past 100 is capped in that file and is 100 when it opens here
//! again). Graphic style library files (`.vcstyles`) before version 3 have their amounts
//! halved when they are read ([`crate::style_libs::read`]).

use serde_json::{Value, json};

use crate::random_transform::number;
use crate::style_libs::StyleLibrary;
use crate::{Document, Effect};

const PUCKER_BLOAT: &str = "distort.puckerBloat";
const AMOUNT: &str = "amount";
/// The largest amount either way.
const LIMIT: f64 = 200.0;

/// The first document version whose anchors move their whole Pucker & Bloat amount.
pub(crate) const FULL_AMOUNT_SINCE: u32 = 4;

/// `e`'s amount, kept within the effect's range, times `k`, kept within it again: `true` when that
/// last limit changes the amount. An effect without a readable amount moves nothing and stays as
/// it is.
fn scale(e: &mut Effect, k: f64) -> bool {
    let Some(amount) = number(&e.params, AMOUNT) else { return false };
    let Value::Object(m) = &mut e.params else { return false };
    let scaled = amount.clamp(-LIMIT, LIMIT) * k;
    m.insert(AMOUNT.into(), json!(scaled.clamp(-LIMIT, LIMIT)));
    scaled.abs() > LIMIT
}

/// Halve every Pucker & Bloat amount of a graphic style library.
pub(crate) fn halve_library(lib: &mut StyleLibrary) {
    lib.each_effect(PUCKER_BLOAT, &mut |e| {
        scale(e, 0.5);
    });
}

impl Document {
    /// A document before version 4: halve each Pucker & Bloat amount, which moved an anchor half
    /// as far. Call it before [`Document::migrate_halftone_radii`], which brings the document to
    /// today's version; this leaves the version as it is.
    pub fn migrate_pucker_bloat(&mut self) {
        if self.version < FULL_AMOUNT_SINCE {
            self.each_effect(PUCKER_BLOAT, &mut |e| {
                scale(e, 0.5);
            });
        }
    }

    /// The reverse of [`Document::migrate_pucker_bloat`], for a file saved for an app before
    /// document version 4: double each Pucker & Bloat amount, within the 200% either way that app
    /// takes (an amount past 100% moves the anchors less there), and mark the document version 3,
    /// so reopening the file here halves them again. A document before version 4 is left as it is.
    /// Returns `true` when any amount, a hidden effect's too, is past 100% either way.
    pub fn store_legacy_pucker_bloat(&mut self) -> bool {
        let mut capped = false;
        if self.version >= FULL_AMOUNT_SINCE {
            self.version = FULL_AMOUNT_SINCE - 1;
            self.each_effect(PUCKER_BLOAT, &mut |e| capped |= scale(e, 2.0));
        }
        capped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, GraphicStyle, Node};

    fn effect(params: Value) -> Effect {
        Effect { id: PUCKER_BLOAT.into(), params, visible: true }
    }

    fn scaled(params: Value, k: f64) -> Value {
        let mut e = effect(params);
        scale(&mut e, k);
        e.params
    }

    #[test]
    fn amounts_are_read_as_the_effect_reads_them() {
        assert_eq!(scaled(json!({"amount": 50, "x": 1}), 0.5), json!({"amount": 25.0, "x": 1}));
        assert_eq!(scaled(json!({"amount": "-40 %"}), 0.5), json!({"amount": -20.0}));
        // An amount past the range drew at its end.
        assert_eq!(scaled(json!({"amount": 900.0}), 0.5), json!({"amount": 100.0}));
        assert_eq!(scaled(json!({"amount": 60.0}), 2.0), json!({"amount": 120.0}));
        assert_eq!(scaled(json!({"amount": -150.0}), 2.0), json!({"amount": -200.0}));
        for nothing in [json!({}), json!({"amount": null}), Value::Null] {
            assert_eq!(scaled(nothing.clone(), 0.5), nothing);
        }
    }

    #[test]
    fn documents_before_version_4_are_halved_and_doubled_back() {
        let mut d = Document::new(100.0, 100.0);
        let mut look = Appearance::default_art();
        look.effects = vec![effect(json!({"amount": 50.0})), Effect { id: "blur.gaussian".into(), params: json!({"amount": 8.0}), visible: true }];
        let id = d.alloc_id();
        let l = d.layers[0].id;
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        d.insert(Some(l), 0, Node::path(id, square, look.clone())).unwrap();
        d.graphic_styles.push(GraphicStyle::new("G", look));
        let amounts = |d: &Document| {
            let art = d.node(id).unwrap().appearance.effects.clone();
            let style = d.graphic_styles.last().unwrap().appearance.effects.clone();
            assert_eq!((art[1].params.clone(), style[1].params.clone()), (json!({"amount": 8.0}), json!({"amount": 8.0})), "other effects stay");
            (art[0].params[AMOUNT].as_f64().unwrap(), style[0].params[AMOUNT].as_f64().unwrap())
        };
        d.migrate_pucker_bloat();
        assert_eq!(amounts(&d), (50.0, 50.0), "a new document's amounts are whole");
        for version in 1..FULL_AMOUNT_SINCE {
            let mut old = d.clone();
            old.version = version;
            old.migrate_pucker_bloat();
            assert_eq!((amounts(&old), old.version), ((25.0, 25.0), version), "version {version}");
        }
        d.store_legacy_pucker_bloat();
        assert_eq!((amounts(&d), d.version), ((100.0, 100.0), 3), "doubled for an earlier app");
        let doubled = d.clone();
        d.store_legacy_pucker_bloat();
        assert_eq!(d, doubled, "doubled once");
        d.migrate_pucker_bloat();
        assert_eq!(amounts(&d), (50.0, 50.0), "halved again when it opens here");
    }

    /// An amount past 100% either way doesn't fit once doubled, in a style, a symbol, a brush or a
    /// hidden effect too.
    #[test]
    fn amounts_an_earlier_app_cannot_take_are_reported() {
        let look = |amount: f64, visible: bool| {
            let mut a = Appearance::default_art();
            a.effects = vec![Effect { visible, ..effect(json!({"amount": amount})) }];
            a
        };
        let square = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let art = |look: Appearance| {
            let mut d = Document::new(100.0, 100.0);
            let (id, l) = (d.alloc_id(), d.layers[0].id);
            d.insert(Some(l), 0, Node::path(id, square(), look)).unwrap();
            d
        };
        for (amount, capped) in [(0.0, false), (100.0, false), (-100.0, false), (100.5, true), (-150.0, true), (200.0, true)] {
            for visible in [true, false] {
                let mut d = art(look(amount, visible));
                assert_eq!(d.store_legacy_pucker_bloat(), capped, "{amount}%, visible: {visible}");
                assert!(!d.store_legacy_pucker_bloat(), "{amount}%: a document of an earlier version is left as it is");
            }
        }
        // One amount past the limit among others that fit, whichever comes last.
        let mut d = art(look(150.0, true));
        let (id, l) = (d.alloc_id(), d.layers[0].id);
        d.insert(Some(l), 1, Node::path(id, square(), look(50.0, true))).unwrap();
        assert!(d.store_legacy_pucker_bloat(), "beside an amount that fits");
        let mut styled = art(Appearance::default_art());
        styled.graphic_styles.push(GraphicStyle::new("G", look(150.0, true)));
        assert!(styled.store_legacy_pucker_bloat(), "a graphic style");
        let mut symbol = art(Appearance::default_art());
        let id = symbol.alloc_id();
        let drawn = std::sync::Arc::new(Node::path(id, square(), look(-150.0, true)));
        symbol.symbols.push(crate::Symbol { name: "S".into(), art: drawn, dynamic: false });
        assert!(symbol.store_legacy_pucker_bloat(), "a symbol");
        let mut brush = art(Appearance::default_art());
        brush.unknown.insert("brushes".into(), json!([{"name": "B", "art": {"id": 99, "appearance": look(150.0, true)}}]));
        assert!(brush.store_legacy_pucker_bloat(), "a brush");
    }

    /// Area type's frame has fills, strokes and effects of its own.
    #[test]
    fn a_type_paths_own_effects_are_converted_both_ways() {
        let mut look = Appearance::default_art();
        look.effects = vec![effect(json!({"amount": 50.0}))];
        let frame = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut text = crate::TextObject::point(craft_geom::Point::new(10.0, 10.0), "Hi", crate::CharStyle::default());
        text.kind = crate::TextKind::Area { frame };
        text.type_path_paint = Some(Box::new(look));
        let mut d = Document::new(100.0, 100.0);
        let id = d.alloc_id();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(id, crate::NodeKind::Text(Box::new(text)))).unwrap();
        let amount = |d: &Document| {
            let crate::NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("the type") };
            t.type_path_paint.as_ref().unwrap().effects[0].params[AMOUNT].as_f64()
        };
        d.store_legacy_pucker_bloat();
        assert_eq!(amount(&d), Some(100.0), "doubled for an earlier app");
        d.migrate_pucker_bloat();
        assert_eq!(amount(&d), Some(50.0), "halved when it opens here");
    }

    /// A Repeater keeps a list of its boundary's effects besides the boundary's own.
    #[test]
    fn a_repeaters_stored_boundary_effects_are_converted_both_ways() {
        let square = |id, side| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, side, side));
            std::sync::Arc::new(Node::path(crate::NodeId(id), path, Appearance::default_art()))
        };
        let mut d = Document::new(100.0, 100.0);
        let [id, tile, boundary] = [d.alloc_id(), d.alloc_id(), d.alloc_id()];
        let mut spec = crate::RepeatSpec::repeater(vec![square(tile.0, 10.0)], square(boundary.0, 100.0));
        let crate::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        let effects = vec![effect(json!({"amount": 50.0}))];
        grid.boundary_distortion = Some(Box::new(crate::repeater::BoundaryDistortion { outline: None, effects }));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(id, crate::NodeKind::Repeat(spec))).unwrap();
        let amount = |d: &Document| {
            let crate::NodeKind::Repeat(r) = &d.node(id).unwrap().kind else { panic!("the Repeater") };
            let crate::RepeatKind::Repeater(grid) = &r.kind else { panic!("a Repeater") };
            grid.boundary_distortion.as_ref().unwrap().effects[0].params[AMOUNT].as_f64()
        };
        d.store_legacy_pucker_bloat();
        assert_eq!(amount(&d), Some(100.0), "doubled for an earlier app");
        d.migrate_pucker_bloat();
        assert_eq!(amount(&d), Some(50.0), "halved when it opens here");
    }

    #[test]
    fn style_libraries_before_version_3_have_their_amounts_halved() {
        let mut look = Appearance::default_art();
        look.effects = vec![effect(json!({"amount": 50.0}))];
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let tile = std::sync::Arc::new(Node::path(crate::NodeId(1), square, look.clone()));
        let brush = json!({"name": "B", "type": "art", "art": {"appearance": look}});
        let lib = StyleLibrary {
            name: "L".into(),
            styles: vec![GraphicStyle::new("G", look)],
            patterns: vec![crate::PatternDef::new("P", vec![tile])],
            brushes: vec![brush],
        };
        let text = crate::style_libs::write(&lib);
        assert!(text.contains(r#""version": 4"#), "{text}");
        for version in ["3", "4"] {
            let since = text.replacen(r#""version": 4"#, &format!(r#""version": {version}"#), 1);
            assert_eq!(crate::style_libs::read(&since, "x").unwrap(), lib, "a version {version} file reads as written");
        }
        for version in ["1", "2"] {
            let old = text.replacen(r#""version": 4"#, &format!(r#""version": {version}"#), 1);
            let old = crate::style_libs::read(&old, "x").unwrap();
            assert_eq!(old.styles[0].appearance.effects[0].params, json!({"amount": 25.0}), "version {version}");
            assert_eq!(old.patterns[0].art[0].appearance.effects[0].params, json!({"amount": 25.0}), "version {version}");
            assert_eq!(old.brushes[0]["art"]["appearance"]["effects"][0]["params"], json!({"amount": 25.0}), "version {version}");
        }
    }
}
