//! Path Effects (`addon.path.*`) through the session: live on the canvas, the document's path left
//! alone, and Expand Appearance and a save keeping what they draw.

use crate::Session;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId};

include!("../../../tests/support/cmd/addons/pathtools/effect_tests.rs");

/// A linked group without a look of its own takes the redefined style as its own, with the map of the
/// placement that its members have: none when they were placed at different angles, or one was not placed.
#[test]
fn a_linked_group_takes_only_a_map_that_its_members_share() {
    let turned = json!([0.8, 0.6, -0.6, 0.8]);
    // The same turn of art stretched to twice its width: the reference point is on the same corner.
    let stretched = json!([1.6, 1.2, -0.6, 0.8]);
    // The same turn of art mirrored across its diagonal, which keeps the top left corner.
    let mirrored = json!([-0.6, 0.8, 0.8, 0.6]);
    let other = json!([0.6, 0.8, -0.8, 0.6]);
    let cases = [
        ("one turn and a mirrored member", Some(&mirrored), true),
        ("one turn", Some(&turned), true),
        ("one turn and a stretch", Some(&stretched), true),
        ("two turns", Some(&other), false),
        ("one turn and a member that was not placed", None, false),
    ];
    for (what, second, kept) in cases {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let mut rectangle = |x: f64, map: Option<&Value>| {
            let id = s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            let mut params = json!({"rotate": 30, "reference": 0});
            if let Some(map) = map {
                params["referenceMap"] = map.clone();
            }
            s.execute("effect.apply", &json!({"ids": [id], "effect": "distort.transform", "item": null, "params": params})).unwrap();
            id
        };
        let (a, b, source) = (rectangle(10.0, Some(&turned)), rectangle(60.0, second), rectangle(110.0, None));
        s.execute("effect.setParams", &json!({"ids": [source], "index": 0, "item": null, "params": {"rotate": 40}})).unwrap();
        s.select(|_, sel| sel.set([NodeId(a), NodeId(b)])).unwrap();
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("graphicStyle.new", &json!({"name": "Turned", "id": group.0})).unwrap();

        s.execute("graphicStyle.redefine", &json!({"name": "Turned", "id": source})).unwrap();

        let map_of = |id| node(&s, id).appearance.effects.first().map(|e| (e.params["rotate"].as_f64(), e.params.get("referenceMap").cloned()));
        assert_eq!(map_of(group), Some((Some(40.0), kept.then(|| turned.clone()))), "{what}");
        let members = [map_of(NodeId(a)), map_of(NodeId(b))];
        assert_eq!(members, [Some((Some(30.0), Some(turned.clone()))), Some((Some(30.0), second.cloned()))], "{what}: the members keep theirs");
    }
}
