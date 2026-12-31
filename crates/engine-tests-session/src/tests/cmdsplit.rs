//! The split command modules (`cmd/{appearance,gradient,stroke,style,swatch}.rs`) and the shared
//! helpers in `cmd/mod.rs` (`leaf_targets`, `paint_targets`, `unique_name`).

use serde_json::json;

use crate::*;

include!("../../../engine/src/tests/support/cmdsplit.rs");

#[test]
fn moved_commands_keep_their_ids() {
    let ids = [
        "appearance.addFill",
        "appearance.addStroke",
        "appearance.clear",
        "appearance.reduceToBasic",
        "appearance.setItem",
        "appearance.removeItem",
        "appearance.addEffect",
        "appearance.duplicateItem",
        "appearance.moveItem",
        "appearance.copyFrom",
        "paint.editGradient",
        "paint.setGradientGeom",
        "stroke.set",
        "stroke.setAdvanced",
        "graphicStyle.apply",
        "graphicStyle.new",
        "graphicStyle.delete",
        "graphicStyle.duplicate",
        "swatch.new",
        "swatch.delete",
        "swatch.newGroup",
        "swatch.duplicate",
        "swatch.sortByName",
    ];
    let pos = |id: &str| command_specs().iter().position(|c| c.id == id).unwrap_or_else(|| panic!("{id}"));
    let (paint_end, after_paint) = (pos("transparency.set"), pos("transparency.makeOpacityMask"));
    for id in ids {
        assert_eq!(command_specs().iter().filter(|c| c.id == id).count(), 1, "{id}");
        // Registered right after `paint` (where they lived), so the command palette, which lists
        // the first matches in registry order, still shows them (e.g. Stroke Options for "stroke").
        assert!((paint_end..after_paint).contains(&pos(id)), "{id}");
    }
}

#[test]
fn duplicate_names_stay_unique() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Sky", "color": "#3399ff"})).unwrap();
    assert_eq!(s.execute("swatch.duplicate", &json!({"name": "Sky"})).unwrap()["name"], "Sky copy");
    assert_eq!(s.execute("swatch.duplicate", &json!({"name": "Sky"})).unwrap()["name"], "Sky copy 2");
    // Colour-group names share the swatch namespace.
    assert_eq!(s.execute("swatch.newGroup", &json!({"name": "Sky"})).unwrap()["name"], "Sky 2");
    // New swatches from a colour are named by their RGB values (also inside new groups).
    assert_eq!(s.execute("swatch.new", &json!({"color": "#ff8000"})).unwrap()["name"], "R=255 G=128 B=0");
    s.execute("swatch.newGroup", &json!({"name": "G", "colors": ["#00ff00"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.swatch_groups.iter().find(|g| g.name == "G").unwrap().swatches[0].name, "R=0 G=255 B=0");

    let id = rect(&mut s, 0.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("graphicStyle.new", &json!({"name": "Look"})).unwrap();
    assert_eq!(s.execute("graphicStyle.duplicate", &json!({"name": "Look"})).unwrap()["name"], "Look copy");
    assert_eq!(s.execute("graphicStyle.duplicate", &json!({"name": "Look"})).unwrap()["name"], "Look copy 2");
}
