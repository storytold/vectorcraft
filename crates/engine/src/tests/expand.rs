//! Object → Expand Appearance: fills and strokes as objects, baked geometry effects, raster
//! effects as images, brushes as art, and the enable rule.

use serde_json::{Value, json};
use vectorcraft_doc::Node;

use crate::*;

include!("support/expand.rs");

/// Object Expand reaches the fill and stroke made from a directly selected clipping path.
#[test]
fn object_expand_direct_clipping_path_paint() {
    use vectorcraft_color::{Gradient, GradientPaint, Paint};

    for fill_effect in [true, false] {
        let mut s = session();
        let (art, a, b) = (square(&mut s), square(&mut s), small_square(&mut s, 70.0));
        let appearance = node(&s, a).appearance;
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let mask = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
        let g = clip(&mut s, mask, art);
        s.edit("Add clipping paint effect", |d, _| {
            let n = d.node_mut(mask).unwrap();
            n.appearance = appearance;
            n.appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            let item = n.appearance.items.iter_mut().find(|item| item.is_fill() == fill_effect).unwrap();
            item.effects_mut().push(vectorcraft_render::effects::new_effect(OFFSET, &json!({"offset": 3})).unwrap());
            Ok(())
        })
        .unwrap();
        apply(&mut s, art, OFFSET);
        let before = node(&s, art);
        let want = region(&node(&s, g));
        run(&mut s, "select.set", json!({"ids": [mask.0]}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!(info["object"], json!(true));
        assert_eq!(info["appearance"], json!(true));
        let result = run(&mut s, "object.expand", json!({"steps": 8}));
        let group = node(&s, g);
        assert_same_region("direct clipping paint", region(&first_clip(&group).unwrap()), want);
        assert_eq!(node(&s, art), before);
        let mut stroke = false;
        let mut gradient = false;
        let mut leaves = vec![];
        crate::cmd::pathops::leaves(&group, &mut leaves);
        for n in leaves.iter().filter(|n| n.id != art) {
            assert!(n.appearance.effects.is_empty());
            for item in &n.appearance.items {
                assert!(item.effects().is_empty());
                stroke |= !item.is_fill() && !item.paint().is_none();
                gradient |= matches!(item.paint(), Paint::Gradient(_));
            }
        }
        assert!(!stroke, "the separated stroke must be outlined");
        assert!(!gradient, "the separated gradient must be expanded");
        let ids = result["ids"].as_array().unwrap();
        assert!(!ids.contains(&json!(art.0)));
        let outer_stroke = group.children().unwrap().iter().find(|c| !c.clips()).unwrap();
        assert!(ids.contains(&json!(outer_stroke.id.0)), "the outlined stroke stays selected");
    }
}
