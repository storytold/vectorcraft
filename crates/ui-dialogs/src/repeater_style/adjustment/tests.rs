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
