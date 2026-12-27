const APPEARANCE_WARNING: &str = "Expand Appearance left some objects as they were because a geometry effect could not be applied in full";

/// The effect of a live-effect plug-in that is not installed.
fn missing_plugin() -> Effect {
    Effect { id: "plugin.test.engine.expandabsent".into(), params: json!({}), visible: true }
}

fn rect(s: &mut Session, x: i32) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 20, "height": 20})).unwrap())
}

/// A rectangle that Expand Appearance expands in full.
fn rect_with_offset(s: &mut Session) -> NodeId {
    let id = rect(s, 120);
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "path.offsetPath", "params": {"offset": 4}, "item": null})).unwrap();
    id
}

fn edit(s: &mut Session, id: NodeId, change: impl FnOnce(&mut Node)) {
    s.edit("Set up", |d, _| {
        change(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

fn add_effect(s: &mut Session, id: NodeId, effect: Effect) {
    edit(s, id, |n| n.appearance.effects.push(effect));
}
