//! The Scribble effect's angle in saved documents. Since document version 5
//! ([`COUNTERCLOCKWISE_SINCE`]) a positive angle turns the lines counterclockwise on the page, so at
//! 30 they rise to the right. Earlier documents counted it clockwise: their angles are negated when
//! they open ([`Document::migrate_scribble_angles`]) and negated back in a file for an earlier app
//! ([`Document::store_legacy_scribble_angles`]), so the same lines are drawn. Graphic style library
//! files (`.vcstyles`) before version 4 have their angles negated when they are read
//! ([`crate::style_libs::read`]), and again when one is written as version 2
//! ([`crate::style_libs::write`]).

use serde_json::{Value, json};

use crate::Document;
use crate::random_transform::num;
use crate::style_libs::StyleLibrary;

/// The Scribble effect's id.
pub const SCRIBBLE: &str = "stylize.scribble";
const ANGLE: &str = "angle";

/// The angle a Scribble without a readable one draws with, whichever way it is counted
/// (`vectorcraft-effects` reads a missing or unreadable `angle` as this).
const DEFAULT_ANGLE: f64 = 30.0;

/// The first document version whose Scribble angles turn counterclockwise for a positive value.
pub(crate) const COUNTERCLOCKWISE_SINCE: u32 = 5;

/// The angle, in degrees, of the same lines counted the other way round. Half a turn is 180 both
/// ways, the end of its range that the effect stores, and 0 stays 0, not -0.
pub fn turned(angle: f64) -> f64 {
    if angle.abs() == 180.0 { 180.0 } else { 0.0 - angle }
}

/// Counts the angle in a Scribble's `params` the other way round. The angle the effect draws with is
/// written when `params` has none it can read. A whole number stays one.
pub fn turn_params(params: &mut Value) {
    let angle = num(params, ANGLE, DEFAULT_ANGLE);
    let whole = params.get(ANGLE).and_then(Value::as_i64).and_then(i64::checked_neg);
    let angle = match whole {
        Some(-180) => json!(180),
        Some(whole) => json!(whole),
        None => json!(turned(angle)),
    };
    match params {
        Value::Object(m) => {
            m.insert(ANGLE.into(), angle);
        }
        p => *p = json!({ ANGLE: angle }),
    }
}

/// Count every Scribble angle of a graphic style library the other way round.
pub(crate) fn turn_library(lib: &mut StyleLibrary) {
    lib.each_effect(SCRIBBLE, &mut |e| turn_params(&mut e.params));
}

impl Document {
    /// Negate the clockwise Scribble angles in a document before version 5. This leaves the version
    /// as it is. The caller sets the version after all conversions, as the file reader does.
    pub fn migrate_scribble_angles(&mut self) {
        if self.version < COUNTERCLOCKWISE_SINCE {
            self.each_effect(SCRIBBLE, &mut |e| turn_params(&mut e.params));
        }
    }

    /// The reverse of [`Document::migrate_scribble_angles`], for a file saved for an app before
    /// document version 5: negate each Scribble angle and mark the document version 4, so reopening
    /// the file here negates them again. A document before version 5 is left as it is. Call it before
    /// the conversions that mark the document a still earlier version.
    pub fn store_legacy_scribble_angles(&mut self) {
        if self.version >= COUNTERCLOCKWISE_SINCE {
            self.version = COUNTERCLOCKWISE_SINCE - 1;
            self.each_effect(SCRIBBLE, &mut |e| turn_params(&mut e.params));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{Appearance, Effect, GraphicStyle, Node, NodeId, PatternDef, twist};

    fn scribble(params: Value) -> Effect {
        Effect { id: SCRIBBLE.into(), params, visible: true }
    }

    #[test]
    fn angles_are_read_as_the_effect_reads_them() {
        for (saved, want) in [
            (json!({"angle": 45.5, "seed": 3}), json!({"angle": -45.5, "seed": 3})),
            (json!({"angle": 30}), json!({"angle": -30})),
            (json!({"angle": "-40 deg"}), json!({"angle": 40.0})),
            (json!({"angle": 0.0}), json!({"angle": 0.0})),
            (json!({"angle": 180.0}), json!({"angle": 180.0})),
            (json!({"angle": 180}), json!({"angle": 180})),
            (json!({"angle": -180.0}), json!({"angle": 180.0})),
            (json!({"seed": 3}), json!({"angle": -30.0, "seed": 3})),
            (json!({"angle": null}), json!({"angle": -30.0})),
            (Value::Null, json!({"angle": -30.0})),
        ] {
            let mut params = saved.clone();
            turn_params(&mut params);
            assert_eq!(params, want, "{saved}");
        }
    }

    /// The object's effect, a graphic style and a stored brush are converted, other effects are not,
    /// and converting again changes nothing once the version says it is done.
    #[test]
    fn documents_before_version_5_are_turned_and_turned_back() {
        let mut d = Document::new(100.0, 100.0);
        let mut look = Appearance::default_art();
        look.effects = vec![scribble(json!({"angle": 45.0})), Effect { id: twist::TWIST.into(), params: json!({"angle": 45.0}), visible: true }];
        let id = d.alloc_id();
        let l = d.layers[0].id;
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        d.insert(Some(l), 0, Node::path(id, square, look.clone())).unwrap();
        d.graphic_styles.push(GraphicStyle::new("G", look));
        d.unknown.insert("brushes".into(), json!([{"id": SCRIBBLE, "params": {"angle": 45.0}}]));
        let angles = |d: &Document| {
            let of = |a: &Appearance| [a.effects[0].params[ANGLE].as_f64(), a.effects[1].params[ANGLE].as_f64()];
            let style = &d.graphic_styles.last().unwrap().appearance;
            (of(&d.node(id).unwrap().appearance), of(style), d.unknown["brushes"][0]["params"][ANGLE].as_f64())
        };
        let (own, turned) = ([Some(45.0), Some(45.0)], [Some(-45.0), Some(45.0)]);
        d.migrate_scribble_angles();
        assert_eq!(angles(&d), (own, own, Some(45.0)), "today's document stays");
        d.store_legacy_scribble_angles();
        assert_eq!((d.version, angles(&d)), (4, (turned, turned, Some(-45.0))));
        d.store_legacy_scribble_angles();
        assert_eq!((d.version, angles(&d)), (4, (turned, turned, Some(-45.0))), "only once");
        d.migrate_scribble_angles();
        assert_eq!(angles(&d), (own, own, Some(45.0)));
    }

    #[test]
    fn style_libraries_before_version_4_are_turned() {
        let mut look = Appearance::default_art();
        look.effects = vec![scribble(json!({"angle": 45.0}))];
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let tile = Arc::new(Node::path(NodeId(1), square, look.clone()));
        let brush = json!({"name": "B", "type": "art", "art": {"appearance": look}});
        let lib = StyleLibrary {
            styles: vec![GraphicStyle::new("G", look)],
            patterns: vec![PatternDef::new("P", vec![tile])],
            brushes: vec![brush],
            ..Default::default()
        };
        let text = crate::style_libs::write(&lib);
        let angles = |text: &str| {
            let lib = crate::style_libs::read(text, "L").unwrap();
            [
                lib.styles[0].appearance.effects[0].params[ANGLE].as_f64(),
                lib.patterns[0].art[0].appearance.effects[0].params[ANGLE].as_f64(),
                lib.brushes[0]["art"]["appearance"]["effects"][0]["params"][ANGLE].as_f64(),
            ]
        };
        // The file is a version 2 one, which earlier apps read, with the angles clockwise.
        assert_eq!(angles(&text), [Some(45.0); 3]);
        assert_eq!(text.matches(r#""angle": -45.0"#).count(), 3, "{text}");
        for version in 1..=4 {
            let mut file: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(file["version"], 2);
            file["version"] = version.into();
            let want = if version < 4 { 45.0 } else { -45.0 };
            assert_eq!(angles(&file.to_string()), [Some(want); 3], "version {version}");
        }
        // A Pucker & Bloat amount past 100% makes it a version 4 file, whose angles stay as they are.
        let mut capped = lib;
        let amount = Effect { id: "distort.puckerBloat".into(), params: json!({"amount": 150.0}), visible: true };
        capped.styles[0].appearance.effects.push(amount);
        let text = crate::style_libs::write(&capped);
        assert_eq!(text.matches(r#""angle": 45.0"#).count(), 3, "{text}");
        assert_eq!(angles(&text), [Some(45.0); 3]);
    }
}
