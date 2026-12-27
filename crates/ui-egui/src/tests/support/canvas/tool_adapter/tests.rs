fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
    out.textures_delta.clear();
}

/// Is the pointer the canvas last asked for a brush tip: a black ring on a white halo with its center marked?
fn shows_tip(ctx: &egui::Context) -> bool {
    use craft::behavior::{Cursor, PaintedCursor, RingTone};
    matches!(
        craft::ui::runtime::cursor::current(ctx),
        Some(Cursor::Painted(
            PaintedCursor::Circle { centre: true, tone: RingTone::BlackOnWhite, .. }
                | PaintedCursor::Outline { centre: true, tone: RingTone::BlackOnWhite, .. }
        ))
    )
}
