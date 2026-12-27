fn text_of(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// The undo steps of the active document.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The Tabs panel over a text whose stops are at `positions`, each with its own leader (`a`, `b`, …), with stop `picked`
/// picked, and the text's id.
fn stops_panel(positions: &[f64], picked: usize) -> (crate::tests::panel_harness::Panel, u64) {
    let (mut app, ids) = decimal_stops_app(1, positions);
    let stops: Vec<_> = positions.iter().zip('a'..).map(|(p, leader)| json!({"position": p, "leader": leader.to_string()})).collect();
    app.run("text.tabs.set", json!({"stops": stops})).unwrap();
    app.ui.set_tabs_stop(picked);
    (crate::tests::panel_harness::Panel::new(app, show), ids[0])
}

/// Each stop's position and leader in the panel's document.
fn led_stops(panel: &crate::tests::panel_harness::Panel, id: u64) -> Vec<(f64, String)> {
    stops_of(&panel.app(), id).into_iter().map(|(position, leader, _)| (position, leader)).collect()
}

fn led(stops: &[(f64, &str)]) -> Vec<(f64, String)> {
    stops.iter().map(|(position, leader)| (*position, (*leader).to_string())).collect()
}

/// An app with area texts that each have decimal stops, aligned on a period with no leader, at
/// `positions`, and the first text selected. → the app and the texts' ids.
fn decimal_stops_app(texts: usize, positions: &[f64]) -> (VectorcraftApp, Vec<u64>) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let stops: Vec<_> = positions.iter().map(|p| json!({"position": p, "align": "decimal"})).collect();
    let ids: Vec<u64> = (0..texts)
        .map(|i| {
            let y = 20.0 + 80.0 * i as f64;
            let id = app.run("text.create", json!({"x": 10, "y": y, "text": "a\t1.5", "area": {"width": 300, "height": 60}})).unwrap();
            let id = id["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("text.tabs.set", json!({"stops": stops})).unwrap();
            id
        })
        .collect();
    app.run("select.set", json!({"ids": [ids[0]]})).unwrap();
    (app, ids)
}

/// The stops of the first paragraph of text `id` as (position, leader, align on).
fn stops_of(app: &VectorcraftApp, id: u64) -> Vec<(f64, String, char)> {
    text_of(app, id).para_at(0).tabs.iter().map(|s| (s.position, s.leader.clone(), s.align_on)).collect()
}

/// Selects all of the focused field's text, types `text` and leaves it unentered.
fn draft(panel: &mut crate::tests::panel_harness::Panel, label: &str, role: craft::ui::contract::Role, text: &str) {
    panel.click_role(label, role);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
}

/// The stops of every paragraph of text `id` as (position, leader, align on).
fn paragraph_stops(app: &VectorcraftApp, id: u64) -> Vec<Vec<(f64, String, char)>> {
    let t = text_of(app, id);
    (0..t.paragraph_count()).map(|i| t.para_at(i).tabs.iter().map(|s| (s.position, s.leader.clone(), s.align_on)).collect()).collect()
}
