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

fn option(panel: &Panel, key: &str) -> Value {
    let mut app = panel.app();
    selected(&mut app).unwrap()[key].clone()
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

/// The grid of the selected Repeater.
fn grid(panel: &Panel) -> vectorcraft_doc::repeater::RepeaterGrid {
    let app = panel.app();
    let st = app.session.active().unwrap();
    let grid = st.selection.objects.iter().find_map(|id| match st.doc.node(*id).map(|n| &n.kind) {
        Some(vectorcraft_doc::NodeKind::Repeat(spec)) => match &spec.kind {
            vectorcraft_doc::RepeatKind::Repeater(grid) => Some((**grid).clone()),
            _ => None,
        },
        _ => None,
    });
    grid.unwrap()
}

/// What the selected Repeater's flip does to its copies on the page, read from the layout:
/// whether the mirrored copies make up every other row of the page rather than every other
/// column, read from the nearest mirrored and kept copies and meaningful only while Shift X and
/// Shift Y leave those lines straight; whether they mirror nearer left to right than top to
/// bottom; and whether the mirror is tilted off the page's axes.
fn page_flip(panel: &Panel) -> (bool, bool, bool) {
    use craft_geom::{Affine, FillRule, Rect, shapes};
    use vectorcraft_doc::repeater::repeater_transforms;
    let source = Rect::new(0.0, 0.0, 20.0, 10.0);
    let grid = vectorcraft_doc::repeater::RepeaterGrid { clipped: false, ..grid(panel) };
    let boundary = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let copies = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
    let (mirrored, kept): (Vec<_>, Vec<_>) = copies.iter().partition(|m| m.determinant() < 0.0);
    assert!(!mirrored.is_empty() && !kept.is_empty(), "the flip mirrors some copies and keeps the others");
    // A mirror along the page's axes keeps x and y apart: its matrix has no `b` term.
    let look = |m: &Affine| {
        let [a, b, ..] = m.as_coeffs();
        (a < 0.0, b.abs() > 1e-9)
    };
    let (left_right, tilted) = look(mirrored[0]);
    assert!(mirrored.iter().all(|&m| look(m) == (left_right, tilted)), "every mirrored copy mirrors the same way");
    // Each transform takes the document point that the grid's source frame measures as the
    // source's center to the middle of the copy's cell. The nearest mirrored and kept copies are
    // in neighboring rows (or columns) of the grid, so the step between them runs nearer up and
    // down the page when the mirrored copies make up page rows.
    let middle = grid.source_frame().inverse() * source.center();
    let step =
        mirrored.iter().flat_map(|m| kept.iter().map(move |k| **k * middle - **m * middle)).min_by(|a, b| a.hypot2().total_cmp(&b.hypot2())).unwrap();
    (step.y.abs() > step.x.abs(), left_right, tilted)
}

/// Shows the panel twice and gives the rects of `controls`, each a name and a role.
fn rects(panel: &mut Panel, controls: &[(&'static str, Role)]) -> Vec<(&'static str, egui::Rect)> {
    panel.frame();
    panel.frame();
    controls.iter().map(|&(name, role)| (name, panel.rect_role(name, role))).collect()
}
