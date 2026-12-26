//! Appearance stacks: the active item that paint, stroke, gradient and transparency edits target
//! (`appearance.setActiveItem`, the `item` param).

use serde_json::{Value, json};
use vectorcraft_doc::Node;

use crate::*;

include!("support/appearance.rs");

#[test]
fn aligned_multi_index_effect_edits_match_each_target_once() {
    use crate::cmd::{appearance::stacks_matched, effect_lists_matched};

    let mut s = session();
    let (first, other) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    run(&mut s, "appearance.setItem", json!({"id": other.0, "index": 0, "color": "#123456"}));
    for (id, effects) in [(first, &["distort.twist", "distort.roughen"][..]), (other, &["distort.roughen"][..])] {
        for effect in effects {
            run(&mut s, "effect.apply", json!({"id": id.0, "item": 0, "effect": effect}));
        }
    }
    run(&mut s, "select.set", json!({"ids": [first.0, other.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let params = json!({"aligned": true, "indices": [0, 1]});
    for (cmd, sizes) in [("effect.duplicate", [4, 2]), ("effect.remove", [0, 0])] {
        let (stacks, effects) = (stacks_matched(), effect_lists_matched());
        let result = run(&mut s, cmd, params.clone());
        assert_eq!(stacks_matched() - stacks, 1, "{cmd} aligned the same stacks again");
        assert_eq!(effect_lists_matched() - effects, 1, "{cmd} aligned the same effect lists again");
        assert_eq!(result["ids"], json!([first.0, other.0]));
        for (id, size) in [first, other].into_iter().zip(sizes) {
            assert_eq!(node(&s, id).appearance.effects_at(Some(0)).unwrap().len(), size);
        }
        run(&mut s, "edit.undo", json!({}));
    }

    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    let bad_indices = json!({"aligned": true, "indices": [0, 2]});
    assert!(s.execute("effect.remove", &bad_indices).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(history(&s), steps);

    let reply = run(&mut s, "effect.duplicate", json!({"ids": [first.0, first.0], "item": 0, "indices": [0, 1]}));
    assert_eq!(reply["ids"], json!([first.0]));
    assert_eq!(node(&s, first).appearance.effects_at(Some(0)).unwrap().len(), 4);
}
