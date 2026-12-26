use crate::VectorcraftApp;

/// The app's state is at most 96 KB. A debug build gives every window a test makes its own room on a
/// test thread's 2 MB stack, so a large part of the state is kept behind a pointer: what the canvas
/// keeps between frames, the renderer of the Flattener Preview panel, and in the session the
/// interaction a command set aside and the filter run that calls commands.
#[test]
fn the_app_state_stays_small_enough_for_the_stack() {
    let size = std::mem::size_of::<VectorcraftApp>();
    assert!(size <= 96 << 10, "the app's state is {size} bytes: box the large field that was added");
}

/// A color swatch fills its well to the corners: every opaque rectangle the well paints has square corners, so a
/// small sample shows its whole color.
#[test]
fn a_color_swatch_paints_a_square_well() {
    use craft::theme::Srgba;
    use craft::ui::choice::Swatch;
    use craft::ui::contract::Show as _;
    let mut well = egui::Rect::NOTHING;
    let mut out = crate::testing::ui_context().run_ui(Default::default(), |ui| {
        well = Swatch::new("Color", Srgba::rgb(0.2, 0.6, 0.4)).show(ui).response.rect;
    });
    out.textures_delta.clear();
    let fills: Vec<(egui::Rect, egui::CornerRadius)> = out
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) if rect.fill.a() == 255 && well.expand(1.0).contains_rect(rect.rect) => Some((rect.rect, rect.corner_radius)),
            _ => None,
        })
        .collect();
    assert!(!fills.is_empty(), "the well paints its color in {well:?}");
    let rounded: Vec<_> = fills.iter().filter(|(_, corners)| *corners != egui::CornerRadius::ZERO).collect();
    assert!(rounded.is_empty(), "the well's corners are square: {rounded:?}");
}

/// Floating panel groups and tool palettes take the palette frame, square with a small shadow, not the rounded frame
/// of a floating window.
#[test]
fn floating_groups_take_the_palette_frame() {
    use craft::ui::docking::FloatingGroupLook;
    use craft::ui::runtime::env::Env;
    let mut look = None;
    crate::testing::ui_context().run_ui(Default::default(), |ui| look = Some(Env::of(ui).get::<FloatingGroupLook>())).textures_delta.clear();
    assert_eq!(look, Some(FloatingGroupLook::Palette));
}
