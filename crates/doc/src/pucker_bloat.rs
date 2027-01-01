//! The Pucker & Bloat effect's amount in saved documents. Since document version 4
//! ([`FULL_AMOUNT_SINCE`]) the amount is the share of its way to the center each anchor moves, so
//! 100 brings the anchors to the center. In earlier documents an anchor moved half its amount:
//! those amounts are halved when a document opens ([`Document::migrate_pucker_bloat`]) and doubled
//! back in a file for an earlier app ([`Document::store_legacy_pucker_bloat`]), so the anchors stay
//! where they were (an amount past 100 is capped in that file and is 100 when it opens here
//! again). Graphic style library files (`.vcstyles`) before version 3 have their amounts
//! halved when they are read ([`crate::style_libs::read`]), and one is written as version 2 with
//! the amounts doubled unless one is past 100 ([`crate::style_libs::write`]). Saved action steps are
//! converted with [`halve_params`] and [`double_params`].

use serde_json::{Value, json};

use crate::Document;
use crate::random_transform::number;
use crate::style_libs::StyleLibrary;

/// The effect's id.
pub const PUCKER_BLOAT: &str = "distort.puckerBloat";
const AMOUNT: &str = "amount";
/// The largest amount either way.
const LIMIT: f64 = 200.0;

/// The first document version whose anchors move their whole Pucker & Bloat amount.
pub(crate) const FULL_AMOUNT_SINCE: u32 = 4;

/// The amount in a Pucker & Bloat's `params`, kept within the effect's range, times `k`, kept within
/// it again: `true` when that last limit changes the amount. Params without a readable amount move
/// nothing and stay as they are. A whole number stays one when the result is whole.
fn scale(params: &mut Value, k: f64) -> bool {
    let Some(amount) = number(params, AMOUNT) else { return false };
    let Value::Object(m) = params else { return false };
    let scaled = amount.clamp(-LIMIT, LIMIT) * k;
    let kept = scaled.clamp(-LIMIT, LIMIT);
    let whole = kept.fract() == 0.0 && m.get(AMOUNT).is_some_and(Value::is_i64);
    m.insert(AMOUNT.into(), if whole { json!(kept as i64) } else { json!(kept) });
    scaled.abs() > LIMIT
}

/// Halves the amount in a Pucker & Bloat's `params`, given for an app that moves an anchor half its
/// amount.
pub fn halve_params(params: &mut Value) {
    scale(params, 0.5);
}

/// Doubles the amount in a Pucker & Bloat's `params`, for an app that moves an anchor half its
/// amount. One that [`is_past_full`] becomes the largest that app takes.
pub fn double_params(params: &mut Value) {
    scale(params, 2.0);
}

/// Whether the amount in a Pucker & Bloat's `params` is past 100% either way: more than an app that
/// moves an anchor half its amount can move it.
pub fn is_past_full(params: &Value) -> bool {
    number(params, AMOUNT).is_some_and(|amount| amount.abs() * 2.0 > LIMIT)
}

/// Double every Pucker & Bloat amount of a graphic style library, for an app that moves an anchor
/// half its amount. Returns `true` when an amount is past 100% either way, which that app can't
/// hold.
pub(crate) fn double_library(lib: &mut StyleLibrary) -> bool {
    let mut capped = false;
    lib.each_effect(PUCKER_BLOAT, &mut |e| capped |= scale(&mut e.params, 2.0));
    capped
}

/// Halve every Pucker & Bloat amount of a graphic style library.
pub(crate) fn halve_library(lib: &mut StyleLibrary) {
    lib.each_effect(PUCKER_BLOAT, &mut |e| halve_params(&mut e.params));
}

impl Document {
    /// A document before version 4: halve each Pucker & Bloat amount, which moved an anchor half
    /// as far. Call it before [`Document::migrate_halftone_radii`], which brings the document to
    /// today's version; this leaves the version as it is.
    pub fn migrate_pucker_bloat(&mut self) {
        if self.version < FULL_AMOUNT_SINCE {
            self.each_effect(PUCKER_BLOAT, &mut |e| halve_params(&mut e.params));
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
            self.each_effect(PUCKER_BLOAT, &mut |e| capped |= scale(&mut e.params, 2.0));
        }
        capped
    }

    /// Would [`Document::store_legacy_pucker_bloat`] cap an amount: is any, a hidden effect's too,
    /// past 100% either way?
    pub fn has_uncapped_pucker_bloat(&self) -> bool {
        self.version >= FULL_AMOUNT_SINCE && self.any_effect(PUCKER_BLOAT, &is_past_full)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, Effect, GraphicStyle, Node};

    fn effect(params: Value) -> Effect {
        Effect { id: PUCKER_BLOAT.into(), params, visible: true }
    }

    fn scaled(mut params: Value, k: f64) -> Value {
        scale(&mut params, k);
        params
    }

    #[test]
    fn amounts_are_read_as_the_effect_reads_them() {
        assert_eq!(scaled(json!({"amount": 50, "x": 1}), 0.5), json!({"amount": 25, "x": 1}));
        assert_eq!(scaled(json!({"amount": 25}), 2.0), json!({"amount": 50}), "a whole number stays one");
        assert_eq!(scaled(json!({"amount": 25}), 0.5), json!({"amount": 12.5}));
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
        // Found before the conversion as the conversion reports it.
        let capped_in = |d: &mut Document| {
            let found = d.has_uncapped_pucker_bloat();
            assert_eq!(d.store_legacy_pucker_bloat(), found);
            found
        };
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
                assert_eq!(capped_in(&mut d), capped, "{amount}%, visible: {visible}");
                assert!(!capped_in(&mut d), "{amount}%: a document of an earlier version is left as it is");
            }
        }
        // One amount past the limit among others that fit, whichever comes last.
        let mut d = art(look(150.0, true));
        let (id, l) = (d.alloc_id(), d.layers[0].id);
        d.insert(Some(l), 1, Node::path(id, square(), look(50.0, true))).unwrap();
        assert!(capped_in(&mut d), "beside an amount that fits");
        let mut styled = art(Appearance::default_art());
        styled.graphic_styles.push(GraphicStyle::new("G", look(150.0, true)));
        assert!(capped_in(&mut styled), "a graphic style");
        let mut symbol = art(Appearance::default_art());
        let id = symbol.alloc_id();
        let drawn = std::sync::Arc::new(Node::path(id, square(), look(-150.0, true)));
        symbol.symbols.push(crate::Symbol { name: "S".into(), art: drawn, dynamic: false });
        assert!(capped_in(&mut symbol), "a symbol");
        let mut brush = art(Appearance::default_art());
        brush.unknown.insert("brushes".into(), json!([{"name": "B", "art": {"id": 99, "appearance": look(150.0, true)}}]));
        assert!(capped_in(&mut brush), "a brush");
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
        assert!(d.any_effect(PUCKER_BLOAT, &|params| params[AMOUNT] == json!(50.0)), "found");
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
        assert!(d.any_effect(PUCKER_BLOAT, &|params| params[AMOUNT] == json!(50.0)), "found");
        d.store_legacy_pucker_bloat();
        assert_eq!(amount(&d), Some(100.0), "doubled for an earlier app");
        d.migrate_pucker_bloat();
        assert_eq!(amount(&d), Some(50.0), "halved when it opens here");
    }

    /// A library file holds the amounts doubled in version 2, which earlier apps read, and as they
    /// are in version 4, which one with an amount past 100% is written in.
    #[test]
    fn style_libraries_before_version_3_have_their_amounts_halved() {
        let library = |amount: f64| {
            let mut look = Appearance::default_art();
            look.effects = vec![effect(json!({"amount": amount}))];
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let tile = std::sync::Arc::new(Node::path(crate::NodeId(1), square, look.clone()));
            let brush = json!({"name": "B", "type": "art", "art": {"appearance": look}});
            StyleLibrary {
                name: "L".into(),
                styles: vec![GraphicStyle::new("G", look)],
                patterns: vec![crate::PatternDef::new("P", vec![tile])],
                brushes: vec![brush],
                brush_seed_names: Default::default(),
            }
        };
        for (amount, written, stored) in [(50.0, 2, 100.0), (100.0, 2, 200.0), (150.0, 4, 150.0)] {
            let text = crate::style_libs::write(&library(amount));
            let mut file: Value = serde_json::from_str(&text).unwrap();
            assert_eq!((&file["version"], text.matches(&format!(r#""amount": {stored:.1}"#)).count()), (&json!(written), 3), "{amount}%: {text}");
            assert_eq!(crate::style_libs::read(&text, "x").unwrap(), library(amount), "{amount}% reads as written");
            for version in 1..=4 {
                file["version"] = json!(version);
                let want = if version < 3 { stored / 2.0 } else { stored };
                assert_eq!(crate::style_libs::read(&file.to_string(), "x").unwrap(), library(want), "{amount}%, version {version}");
            }
        }
    }
}
