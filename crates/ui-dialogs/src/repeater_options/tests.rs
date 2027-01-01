use super::*;
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use serde_json::json;

/// The Rotation row is hidden while a hex grid matches the angle of its shape. The other layouts have no hex grid.
#[test]
fn rotation_is_hidden_while_the_hex_grid_matches_its_shape() {
    let points = LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0);
    for (geometry, hex, shown) in [("grid", "none", true), ("grid", "auto", true), ("grid", "matchShape", false), ("alongPath", "matchShape", true)] {
        let values = json!({ "geometry": geometry, "hexGrid": hex, "angle": 0.0 });
        let values = values.as_object().unwrap();
        let rows = fields(values, points);
        let row = rows.iter().find(|row| row.key == "angle").unwrap();
        assert_eq!(row.visible(&opening(&rows, values)), shown, "{geometry} {hex}");
    }
}

/// A row that the other options turn off is dimmed, and the option that turns it on is the one the panel names.
#[test]
fn a_row_is_dimmed_while_the_other_options_turn_it_off() {
    let points = LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0);
    for (key, change, on) in [
        ("scaleMin", json!({}), false),
        ("scaleMin", json!({ "scaling": "backdropContent" }), true),
        ("scaleMax", json!({}), false),
        ("scaleMax", json!({ "scaling": "backdropContent" }), true),
        ("toneRotation", json!({}), false),
        ("toneRotation", json!({ "rotateByTone": true }), true),
        ("resizeChangesCount", json!({}), true),
        ("resizeChangesCount", json!({ "templateAreas": 1 }), false),
        ("angle", json!({}), true),
        ("angle", json!({ "geometry": "alongPath" }), false),
        ("angle", json!({ "geometry": "alongPath", "pathOptions": { "shape": "ellipse" } }), true),
        ("angle", json!({ "geometry": "spiral" }), true),
        ("copyRotation", json!({ "geometry": "alongPath" }), true),
    ] {
        let mut values = json!({
            "geometry": "grid", "hexGrid": "none", "pathOptions": { "shape": "default" }, "templateAreas": 0, "resizeChangesCount": false,
            "scaling": "none", "scaleMin": 20.0, "scaleMax": 100.0, "rotateByTone": false, "toneRotation": 45.0, "angle": 0.0, "copyRotation": 0.0,
        });
        let values = values.as_object_mut().unwrap();
        values.extend(change.as_object().unwrap().clone());
        let rows = fields(values, points);
        let row = rows.iter().find(|row| row.key == key).unwrap();
        let shown = opening(&rows, values);
        assert!(row.visible(&shown), "{key} {change}");
        assert_eq!(row.enabled(&shown), on, "{key} {change}");
    }
}

/// The rows are in the order of the Repeater panel, which `the_options_are_in_the_order_of_repeat_options` checks there.
/// The scale limits follow Scaling, and Tone Rotation follows Rotate by Tone.
#[test]
fn the_rows_are_in_the_order_of_the_panel() {
    let points = LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0);
    let grid = [
        "extentW",
        "extentH",
        "hexGrid",
        "hexGap",
        "spaceX",
        "spaceY",
        "shiftX",
        "shiftY",
        "content",
        "angle",
        "fixedTileCount",
        "verticalFirst",
        "resizeChangesCount",
        "flipRowsHorizontal",
        "flipRowsVertical",
        "flipColumnsHorizontal",
        "flipColumnsVertical",
    ];
    let spacing = ["spaceX", "spaceY", "shiftX", "shiftY", "fixedTileCount"];
    let shared = ["copyRotation", "colorizer", "scaling", "scaleMin", "scaleMax", "rotateByTone", "toneRotation"];
    let mut values = json!({
        "extentW": 20.0, "extentH": 10.0, "hexGrid": "none", "hexGap": 0.0, "spaceX": 5.0, "spaceY": 2.5, "shiftX": 0.0, "shiftY": 0.0,
        "content": 100.0, "angle": 0.0, "fixedTileCount": false, "verticalFirst": false, "resizeChangesCount": false,
        "flipRowsHorizontal": false, "flipRowsVertical": false, "flipColumnsHorizontal": false, "flipColumnsVertical": false,
        "copyRotation": 0.0, "colorizer": "none", "scaling": "none", "scaleMin": 20.0, "scaleMax": 100.0, "rotateByTone": false,
        "toneRotation": 45.0,
    });
    for (geometry, hex, own, hidden) in [
        ("grid", "none", &grid[..], &["hexGap"][..]),
        ("grid", "auto", &grid[..], &spacing[..]),
        ("grid", "matchShape", &grid[..], &[&spacing[..], &["angle"]].concat()[..]),
        ("alongPath", "none", &["angle"][..], &[][..]),
    ] {
        values["geometry"] = json!(geometry);
        values["hexGrid"] = json!(hex);
        let values = values.as_object().unwrap();
        let rows = fields(values, points);
        let opened = opening(&rows, values);
        let shown: Vec<&str> =
            rows.iter().filter(|row| row.visible(&opened)).map(|row| row.key.as_str()).filter(|key| values.contains_key(*key)).collect();
        let expected: Vec<&str> = own.iter().chain(&shared).copied().filter(|key| !hidden.contains(key)).collect();
        assert_eq!(shown, expected, "{geometry} {hex}");
    }
}

#[test]
fn grid_options_are_offered_only_for_the_grid_layout() {
    let mut row = json!({
        "extentW": 20.0, "extentH": 10.0, "spaceX": 5.0, "spaceY": 2.5, "shiftX": 0.0, "shiftY": 0.0, "content": 100.0,
        "fixedTileCount": false, "verticalFirst": false, "resizeChangesCount": false, "flipRowsHorizontal": false, "flipRowsVertical": false,
        "flipColumnsHorizontal": false, "flipColumnsVertical": false, "angle": 0.0, "hexGrid": "none",
    });
    let grid_only: Vec<String> = row.as_object().unwrap().keys().filter(|key| *key != "angle").cloned().collect();
    let points = LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0);
    for (geometry, offered) in [("grid", true), ("alongPath", false), ("sunflower", false), ("recursion", false)] {
        row["geometry"] = json!(geometry);
        let keys: Vec<String> = fields(row.as_object().unwrap(), points).into_iter().map(|p| p.key).collect();
        for key in &grid_only {
            assert_eq!(keys.contains(key), offered, "{geometry} {key}: {keys:?}");
        }
        assert!(keys.iter().any(|key| key == "angle"), "{geometry}: {keys:?}");
    }
}
