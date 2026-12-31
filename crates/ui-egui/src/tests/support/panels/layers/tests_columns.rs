/// The panel over the layer "Base" that holds, top down, the rectangles "B" and "A", with `locked` of [Base, B, A]
/// locked → (panel, [Base, B, A]).
fn rig(locked: [bool; 3]) -> (Panel, [NodeId; 3]) {
    let (mut app, base, [a, b]) = two_rects();
    let rows = [base, b, a];
    for ((id, name), locked) in rows.into_iter().zip(["Base", "B", "A"]).zip(locked) {
        name_row(&mut app, id, name);
        if locked {
            app.session.execute("layer.setProps", &json!({"ids": [id.0], "locked": true})).unwrap();
        }
    }
    (Panel::new(app, show), rows)
}
