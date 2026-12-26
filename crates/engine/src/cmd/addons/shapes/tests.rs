use craft_geom::Affine;
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_tools::addons::box3d::CustomShape;

use crate::Session;

include!("../../../tests/support/cmd/addons/shapes/tests.rs");

#[test]
fn inferred_shapes_keep_selection_only_when_the_outline_stays_equal() {
    for (command, params) in [
        ("addon.shapes.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 60})),
        ("addon.shapes.ellipse", json!({"x": 0, "y": 0, "width": 100, "height": 60})),
        ("addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 60, "sides": 6})),
        ("addon.shapes.spiral", json!({"cx": 100, "cy": 100, "radius": 60, "turns": 3})),
    ] {
        let mut s = new_session();
        let id = NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap());
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let old = CustomShape::read(n).unwrap();
        let mut new = old.clone();
        match &mut new {
            CustomShape::Rectangle { xf, .. } | CustomShape::Ellipse { xf, .. } | CustomShape::Polygon { xf, .. } => {
                *xf = Affine::translate((10.0, 0.0)) * *xf;
            }
            CustomShape::Spiral { center, .. } => center.x += 10.0,
            _ => panic!("{command}"),
        }
        assert!(!super::relaid(n, &old, &new), "{command}: a recognized shape keeps its layout");
        let plain = vectorcraft_doc::Node::path(id, old.to_path(), vectorcraft_doc::Appearance::default_art());
        assert!(CustomShape::read(&plain).is_none(), "{command}");
        assert!(super::relaid(&plain, &old, &new), "{command}: inferred anchors have no established layout");
        assert!(!super::relaid(&plain, &old, &old), "{command}: equal outlines keep their layout");
    }
}

/// A file can hold any number as a polygon's kept ratio. One outside a star's range is not used.
#[test]
fn a_kept_ratio_outside_a_stars_range_gives_the_default() {
    let mut s = new_session();
    let poly = id_of(&mut s, "addon.shapes.polygon", json!({"cx": 50.0, "cy": 50.0, "radius": 40.0, "sides": 5}));
    for (kept, want) in [(5.0, 0.5), (-1.0, 0.5), (0.3, 0.3)] {
        let mut shape = shape_of(&s, poly);
        let CustomShape::Polygon { star_ratio, .. } = &mut shape else { panic!("a polygon") };
        *star_ratio = Some(kept);
        assert!(super::apply_shape_params(&mut shape, &json!({"isStar": true}), false));
        assert!(matches!(shape, CustomShape::Polygon { spoke_ratio: Some(r), star_ratio: None, .. } if r == want), "{kept}: {shape:?}");
    }
}
