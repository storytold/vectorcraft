/// Run a real tab-strip/canvas frame and return title bounds for pointer-driven gestures.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, events: Vec<Event>) -> Vec<egui::Rect> {
    app.sync_views();
    let focused = events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::WindowFocused(focused) => Some(*focused),
            _ => None,
        })
        .unwrap_or(true);
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 700.0))),
            time: Some(time),
            focused,
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                chrome::doc_tabs(app, ui);
                canvas::show(app, ui);
            });
        },
    );
    out.textures_delta.clear();
    // A tab's title starts with its document's name (an inactive tab shows the name alone).
    let names: Vec<String> = app.session.documents().iter().map(|d| d.title()).collect();
    let mut titles: Vec<_> = crate::tests_labels::text_shapes(&out)
        .into_iter()
        .filter(|(t, _)| names.iter().any(|n| t.galley.text().starts_with(n.as_str())))
        .map(|(t, transform)| transform * egui::Rect::from_min_size(t.pos, t.galley.size()))
        .collect();
    titles.sort_by(|a, b| a.left().total_cmp(&b.left()));
    titles
}

/// The screen point of document point `x`, `y` in the active view.
fn at(app: &VectorcraftApp, x: f64, y: f64) -> Pos2 {
    // A document not shown yet takes the canvas area the shown ones were laid out in.
    let view = app.canvas_view().or_else(|| {
        let rect = app.views.iter().map(|v| v.rect).find(|r| r.width() > 0.0 && r.height() > 0.0)?;
        Some(app.view()?.canvas(app.ui_scaling(), rect))
    });
    view.unwrap().to_screen(Point::new(x, y))
}

/// Build a primary-pointer event without keyboard modifiers.
fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// Hold the pointer at `pos` from `time` past the tab rest delay. The move reaches `pos` a frame earlier: art carried
/// off the canvas starts its drag after the tab strip drew, so the strip's wait begins the frame after.
fn rest(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, pos: Pos2) {
    frame(app, ctx, time - 0.04, vec![Event::PointerMoved(pos)]);
    frame(app, ctx, time, vec![]);
    frame(app, ctx, time + 0.6, vec![]);
}
