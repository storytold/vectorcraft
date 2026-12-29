/// A panel over a non-square source and a 100 point boundary made into a Repeater.
fn panel() -> Panel {
    panel_with(show)
}

/// Draws a panel over the same Repeater with the supplied drawing function.
fn panel_with(draw: fn(&mut VectorcraftApp, &mut Ui)) -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.repeater.make", json!({})).unwrap();
    Panel::new(app, draw)
}

/// The text the latest frames paint once the pointer has rested on `name`, its tooltip included.
fn tip(panel: &mut Panel, name: &str) -> String {
    panel.hover(name);
    panel.advance(2.0);
    panel.frame();
    panel.frame();
    panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>().join("\n")
}

/// Whether the footer's Make, Release, Options…, Expand and Convert to Symbol Set buttons are on.
fn footer(panel: &Panel) -> [bool; 5] {
    ["Make", "Release", "Options…", "Expand", "Convert to Symbol Set"].map(|name| panel.enabled(name))
}

/// Shows the panel twice and gives the rects of `controls`, each a name and a role.
fn rects(panel: &mut Panel, controls: &[(&'static str, Role)]) -> Vec<(&'static str, egui::Rect)> {
    panel.frame();
    panel.frame();
    controls.iter().map(|&(name, role)| (name, panel.rect_role(name, role))).collect()
}
