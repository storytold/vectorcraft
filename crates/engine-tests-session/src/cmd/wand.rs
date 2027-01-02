use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

pub(crate) use vectorcraft_engine::cmd::wand::*;

mod tests {
    use super::*;

    include!("../../../engine/src/tests/support/cmd/wand/tests.rs");

    #[test]
    fn fill_tolerance_stroke_weight_and_modes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let a = rect(&mut s, 0.0, "#ffffff", 1.0);
        let b = rect(&mut s, 20.0, "#fafafa", 4.0);
        let c = rect(&mut s, 40.0, "#ff0000", 1.0);
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b]);
        s.execute("magicWand.set", &json!({"fillTolerance": 0})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a]);
        s.execute("select.magicWand", &json!({"id": c, "mode": "add"})).unwrap();
        assert_eq!(selected(&s), [a, c]);
        // Stroke weight only (fill off): a and c share 1 pt.
        s.execute("magicWand.set", &json!({"fillColor": false, "strokeWeight": true, "weightTolerance": 0.5})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, c]);
        s.execute("select.magicWand", &json!({"id": a, "mode": "subtract"})).unwrap();
        assert!(selected(&s).is_empty());
        // Settings survive tool switches and reset to Illustrator's defaults.
        s.select_tool("pen", Default::default()).unwrap();
        assert_eq!(s.execute("magicWand.options", &json!({})).unwrap()["strokeWeight"], true);
        assert_eq!(s.execute("magicWand.set", &json!({"reset": true})).unwrap(), json!(WandSettings::default()));
    }

    /// Alt-click on an object of a selected group: the objects like it leave the selection, and
    /// the group's other objects stay selected.
    #[test]
    fn subtract_takes_objects_out_of_a_selected_group() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let a = rect(&mut s, 0.0, "#ff0000", 1.0);
        let b = rect(&mut s, 20.0, "#00ff00", 1.0);
        let c = rect(&mut s, 40.0, "#ff0000", 1.0);
        let other = rect(&mut s, 60.0, "#0000ff", 1.0);
        s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [group, other]})).unwrap();
        s.execute("select.magicWand", &json!({"id": a, "mode": "subtract"})).unwrap();
        assert_eq!(selected(&s), [b, other]);
        // With no object of the group like the one clicked, the group stays selected whole.
        s.execute("select.set", &json!({"ids": [group, other]})).unwrap();
        s.execute("select.magicWand", &json!({"id": other, "mode": "subtract"})).unwrap();
        assert_eq!(selected(&s), [group]);
    }

    #[test]
    fn subtracting_a_locked_guide_keeps_its_group_selected() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let guide = rect(&mut s, 0.0, "#ff0000", 1.0);
        let sibling = rect(&mut s, 20.0, "#00ff00", 1.0);
        s.execute("select.set", &json!({"ids": [guide, sibling]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(NodeKind::Path { guide: flag, .. }) = doc.node_mut(NodeId(guide)).map(|n| &mut n.kind) else { panic!("a path") };
        *flag = true;
        s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
        for (command, params) in [
            ("select.anchorsMany", json!({"items": [{"id": guide, "anchors": [[0, 0]]}], "mode": "subtract"})),
            ("select.magicWand", json!({"id": guide, "mode": "subtract"})),
        ] {
            s.execute("select.set", &json!({"ids": [group]})).unwrap();
            s.execute(command, &params).unwrap();
            assert_eq!(selected(&s), [group], "{command}");
        }
    }

    #[test]
    fn opacity_and_blending_mode() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let a = rect(&mut s, 0.0, "#000000", 1.0);
        let b = rect(&mut s, 20.0, "#000000", 1.0);
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50, "blend": "Multiply"})).unwrap();
        s.execute("magicWand.set", &json!({"opacity": true})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a]);
        s.execute("magicWand.set", &json!({"opacity": false, "blendingMode": true})).unwrap();
        s.execute("select.magicWand", &json!({"id": b})).unwrap();
        assert_eq!(selected(&s), [b]);
    }

    /// A 10 × 10 rectangle at `x` filled and stroked with the given colors (JSON color values).
    fn painted(s: &mut Session, x: f64, fill: Value, stroke: Value) -> u64 {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({ "color": fill })).unwrap();
        s.execute("paint.setStroke", &json!({ "color": stroke })).unwrap();
        id
    }

    fn cmyk(c: f64, m: f64, y: f64, k: f64) -> Value {
        json!({"model": "cmyk", "c": c, "m": m, "y": y, "k": k})
    }

    #[test]
    fn cmyk_document_compares_fill_and_stroke_colors_in_cmyk() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200, "colorMode": "cmyk"})).unwrap();
        let white = cmyk(0.0, 0.0, 0.0, 0.0);
        let a = painted(&mut s, 0.0, cmyk(0.1, 0.0, 0.0, 0.0), white.clone());
        let b = painted(&mut s, 20.0, cmyk(0.0, 0.0, 0.0, 0.0), white.clone());
        let c = painted(&mut s, 40.0, cmyk(0.0, 0.1, 0.0, 0.0), white.clone());
        // a to b is 10 points of cyan; a to c is 10 points of cyan and 10 of magenta (14.1).
        s.execute("magicWand.set", &json!({"fillTolerance": 10})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b]);
        s.execute("magicWand.set", &json!({"fillTolerance": 9.9})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a]);
        s.execute("magicWand.set", &json!({"fillTolerance": 14.2})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b, c]);
        // Stroke Color alone, the same rule: d's stroke is 5 points of black from a's.
        let d = painted(&mut s, 60.0, cmyk(1.0, 1.0, 1.0, 1.0), cmyk(0.0, 0.0, 0.0, 0.05));
        s.execute("magicWand.set", &json!({"fillColor": false, "strokeColor": true, "strokeTolerance": 5})).unwrap();
        s.execute("select.magicWand", &json!({"id": d})).unwrap();
        assert_eq!(selected(&s), [a, b, c, d]);
        s.execute("magicWand.set", &json!({"strokeTolerance": 4.9})).unwrap();
        s.execute("select.magicWand", &json!({"id": d})).unwrap();
        assert_eq!(selected(&s), [d]);
    }

    #[test]
    fn cmyk_document_compares_gray_as_black_ink() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200, "colorMode": "cmyk"})).unwrap();
        let none = cmyk(0.0, 0.0, 0.0, 0.0);
        let a = painted(&mut s, 0.0, json!({"gray": 0.5}), none.clone());
        let b = painted(&mut s, 20.0, cmyk(0.0, 0.0, 0.0, 0.5), none.clone());
        let c = painted(&mut s, 40.0, cmyk(0.0, 0.0, 0.0, 0.6), none);
        s.execute("magicWand.set", &json!({"fillTolerance": 0})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b]);
        s.execute("magicWand.set", &json!({"fillTolerance": 10})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b, c]);
    }

    #[test]
    fn rgb_document_keeps_the_rgb_distance() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let a = rect(&mut s, 0.0, "#000000", 1.0);
        let b = rect(&mut s, 20.0, "#0a0000", 1.0);
        s.execute("magicWand.set", &json!({"fillTolerance": 10})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b]);
        s.execute("magicWand.set", &json!({"fillTolerance": 9.9})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a]);
        assert_eq!(s.execute("magicWand.set", &json!({"fillTolerance": 255})).unwrap()["fillTolerance"], 255.0);
    }

    #[test]
    fn set_rejects_tolerances_out_of_range_and_changes_nothing() {
        let mut s = Session::new();
        // With no document the color range is the RGB one.
        assert!(s.execute("magicWand.set", &json!({"fillTolerance": 256})).is_err());
        s.execute("magicWand.set", &json!({"fillTolerance": 200})).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 200, "colorMode": "cmyk"})).unwrap();
        s.execute("magicWand.set", &json!({"fillTolerance": 40, "strokeTolerance": 50})).unwrap();
        let before = s.execute("magicWand.options", &json!({})).unwrap();
        for bad_value in [
            json!({"fillTolerance": 101}),
            json!({"strokeTolerance": 100.5}),
            json!({"fillTolerance": -1}),
            json!({"fillTolerance": "40"}),
            json!({"weightTolerance": 1001}),
            json!({"opacityTolerance": -0.5}),
            json!({"fillColor": "yes"}),
            json!({"fillTolerance": null}),
            json!({"strokeColor": null}),
            json!({"reset": "yes", "fillColor": false}),
            json!({"reset": true, "fillTolerance": 101}),
            json!({"fillColor": false, "strokeTolerance": 101}),
        ] {
            let e = s.execute("magicWand.set", &bad_value).unwrap_err().to_string();
            assert!(e.contains("magicWand.set"), "{bad_value}: {e}");
            assert_eq!(s.execute("magicWand.options", &json!({})).unwrap(), before, "{bad_value} changed the settings");
        }
        assert!(s.execute("magicWand.set", &json!({"fillTolerance": 101})).unwrap_err().to_string().contains("from 0 to 100"));
        assert_eq!(s.execute("magicWand.set", &json!({"fillTolerance": 100})).unwrap()["fillTolerance"], 100.0);
        // An omitted value keeps its setting.
        assert_eq!(s.execute("magicWand.set", &json!({"strokeColor": true})).unwrap()["strokeTolerance"], 50.0);
    }

    #[test]
    fn a_larger_rgb_tolerance_applies_as_100_in_a_cmyk_document_and_comes_back() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        s.execute("magicWand.set", &json!({"fillTolerance": 200, "strokeTolerance": 60})).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 200, "colorMode": "cmyk"})).unwrap();
        let o = s.execute("magicWand.options", &json!({})).unwrap();
        assert_eq!((o["fillTolerance"].as_f64(), o["strokeTolerance"].as_f64()), (Some(100.0), Some(60.0)));
        // Setting another field does not overwrite the stored fill tolerance.
        assert_eq!(s.execute("magicWand.set", &json!({"opacity": true})).unwrap()["fillTolerance"], 100.0);
        // 100 applies: two colors 100 points apart in one channel match, 100 apart in two do not.
        let none = cmyk(0.0, 0.0, 0.0, 0.0);
        let a = painted(&mut s, 0.0, cmyk(0.0, 0.0, 0.0, 0.0), none.clone());
        let b = painted(&mut s, 20.0, cmyk(1.0, 0.0, 0.0, 0.0), none.clone());
        let c = painted(&mut s, 40.0, cmyk(1.0, 1.0, 0.0, 0.0), none);
        s.execute("magicWand.set", &json!({"opacity": false})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b]);
        assert!(!selected(&s).contains(&c));
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        assert_eq!(s.execute("magicWand.options", &json!({})).unwrap()["fillTolerance"], 200.0);
        // Reset gives 32 in either mode.
        s.execute("document.activate", &json!({"index": 1})).unwrap();
        let o = s.execute("magicWand.set", &json!({"reset": true})).unwrap();
        assert_eq!((o["fillTolerance"].as_f64(), o["strokeTolerance"].as_f64()), (Some(32.0), Some(32.0)));
    }

    #[test]
    fn isolation_mode_limits_the_wand_to_the_isolated_group() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let a = rect(&mut s, 0.0, "#ff0000", 1.0);
        let b = rect(&mut s, 20.0, "#ff0000", 1.0);
        let outside = rect(&mut s, 40.0, "#ff0000", 1.0);
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.isolate", &json!({"id": g})).unwrap();
        s.execute("select.magicWand", &json!({"id": a})).unwrap();
        assert_eq!(selected(&s), [a, b]);
        assert!(!selected(&s).contains(&outside));
    }
}
