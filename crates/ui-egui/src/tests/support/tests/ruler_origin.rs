fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.rulers = true;
    app.ui.control_bar = true;
    app
}

fn context() -> egui::Context {
    crate::testing::ui_context()
}

/// One frame of `draw` with `events`. The window is wide enough for the Control bar to keep its inline X/Y/W/H fields
/// beside the align strip.
fn output(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>, draw: fn(&mut VectorcraftApp, &mut Ui)) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2200.0, 900.0))),
        time: Some(ctx.input(|i| i.time) + 0.05),
        events,
        ..Default::default()
    };
    crate::testing::part_frame(app, ctx, raw, draw)
}

/// The texts one frame of `draw` with `events` painted ([`output`]), and where.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Vec<(String, Rect)> {
    let out = output(app, ctx, events, draw);
    crate::tests_labels::text_shapes(&out)
        .into_iter()
        .map(|(t, transform)| (t.galley.text().to_string(), transform * Rect::from_min_size(t.pos, t.galley.size())))
        .collect()
}

/// How many fields show `v` points: painted as one run, or as its number with the unit as the next run on its row.
fn shown(texts: &[(String, Rect)], v: f64) -> usize {
    let whole = Unit::Points.format(v);
    let Some((number, unit)) = whole.rsplit_once(' ') else { return texts.iter().filter(|(t, _)| *t == whole).count() };
    let unit_next = |r: &Rect| {
        texts
            .iter()
            .filter(|(_, u)| u.left() >= r.right() && (u.center().y - r.center().y).abs() < 4.0)
            .min_by(|a, b| a.1.left().total_cmp(&b.1.left()))
            .is_some_and(|(t, _)| t == unit)
    };
    texts.iter().filter(|(t, r)| *t == whole || (t == number && unit_next(r))).count()
}

fn press(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

fn key(key: Key) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

// View › Rulers › Change to Global / Artboard Rulers (public documentation:
// https://helpx.adobe.com/illustrator/desktop/measure-and-align/grids-and-guides/about-rulers.html):
// artboard rulers, a new document's, count from the active artboard's top-left corner; global
// rulers from one zero point for the whole document.

/// A document with a second artboard at (700, -250) and a rectangle on it at (720, -230).
fn two_boards() -> (VectorcraftApp, NodeId) {
    let mut app = app();
    app.run("artboard.new", json!({"x": 700, "y": -250, "width": 200, "height": 150})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 720, "y": -230, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
    (app, id)
}
