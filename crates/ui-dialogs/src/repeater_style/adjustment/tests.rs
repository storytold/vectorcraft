use super::*;
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use serde_json::json;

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
