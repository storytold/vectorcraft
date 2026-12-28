//! The Color panel in the icon column's flyout: its size while colors are picked and after a resize.

use super::*;

include!("../../tests/support/panel_docking/tests/color_flyout.rs");

/// The Color panel floats tall enough for its tallest rows, the CMYK sliders, and a full list of Recent Colors.
#[test]
fn a_floating_color_panel_shows_a_full_list_of_recent_colors() {
    let mut h = Harness::new();
    let full = Session::RECENT_MAX;
    h.app.session.recent_colors = (0..full).map(|at| vectorcraft_color::Color::rgb(at as f32 / full as f32, 0.3, 0.6)).collect();
    h.app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "color"})).unwrap();
    h.frames(4);
    let window = floating_window(&h.layout(), "color").expect("the Color panel floats").rect;
    let (chips, spectrum) = (h.recent_chips(), h.spectrum());
    assert_eq!(chips.len(), full, "a chip for each color");
    // A chip the panel scrolls out of sight keeps a node with less of its rectangle.
    let whole = |chip: &Rect| (chip.size() - chips[0].size()).length() < 0.5 && window.contains_rect(*chip);
    assert!(chips.iter().all(|chip| whole(chip) && chip.top() > spectrum.bottom()), "every chip shows in {window:?}: {chips:?}");
}
