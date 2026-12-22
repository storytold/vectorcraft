//! The Color panel in the icon column's flyout: its size while colors are picked and after a resize.

use super::*;

impl Harness {
    /// The rect of the node labeled `label` in the last frame.
    pub(super) fn labeled(&self, label: &str) -> Option<Rect> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.label() == Some(label))
            .find_map(|(_, node)| node.bounds())
            .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
    }

    /// Opens the Color panel from its icon.
    fn open_color(&mut self) {
        let icon = self.icon("color").expect("the Color icon is drawn");
        self.click(icon.center());
        self.frames(3);
        assert_eq!(self.app.ui.open_panel.as_deref(), Some("color"), "the icon opens the Color panel");
    }

    fn spectrum(&self) -> Rect {
        self.labeled("Color Ramp").expect("the spectrum is drawn")
    }

    /// The rect of the layer the Color panel shows in.
    fn color_flyout(&self) -> Rect {
        let layer = self.ctx.layer_id_at(self.spectrum().center()).expect("the spectrum's layer");
        self.ctx.memory(|memory| memory.area_rect(layer.id)).expect("the flyout has a rect")
    }

    /// The rects of the Recent Colors chips, in their order.
    fn recent_chips(&self) -> Vec<Rect> {
        let list = self.nodes.iter().find(|(_, node)| node.role() == egui::accesskit::Role::ListBox && node.label() == Some("Recent Colors"));
        let (_, list) = list.expect("the Recent Colors list is drawn");
        let bounds = |chip| self.nodes.iter().find(|(id, _)| id == chip).and_then(|(_, node)| node.bounds());
        let chips = list.children().iter().filter_map(bounds);
        chips.map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))).collect()
    }

    /// The saved width and height of the flyout of the Color panel's group.
    fn color_flyout_saved(&self) -> (Option<f32>, Option<f32>) {
        let layout = self.layout();
        let group = layout.place(&"color".to_owned()).and_then(|place| layout.group(&place)).expect("the Color panel's group");
        (group.flyout_width, group.flyout_height)
    }
}

/// The Color panel's flyout keeps the size it opened with while clicks on the spectrum fill the Recent Colors, and
/// every color picked has its chip in the flyout, the newest first.
#[test]
fn the_color_flyout_keeps_its_size_while_colors_are_picked() {
    let mut h = Harness::new();
    h.open_color();
    let opened = h.color_flyout();
    let full = Session::RECENT_MAX;
    let mut chip_size = None;
    for pick in 0..full {
        let spectrum = h.spectrum();
        // Ten hues a row on three rows, far enough apart that no two picks give the same color, and clear of the gray
        // end of the spectrum.
        let (x, y) = (0.04 + 0.09 * (pick % 10) as f32, 0.25 + 0.25 * (pick / 10) as f32);
        h.click(pos2(spectrum.left() + spectrum.width() * x, spectrum.top() + spectrum.height() * y));
        h.frames(2);
        assert_eq!(h.app.session.recent_colors.len(), pick + 1, "the click picks a color");
        assert_eq!(h.color_flyout(), opened, "the flyout after {} colors", pick + 1);
        let chips = h.recent_chips();
        assert_eq!(chips.len(), pick + 1, "a chip for each color while picking");
        let whole_size = *chip_size.get_or_insert(chips[0].size());
        assert!(
            chips.iter().all(|chip| opened.contains_rect(*chip) && (chip.size() - whole_size).length() < 0.5),
            "every chip stays fully visible after {} colors: {chips:?}",
            pick + 1
        );
    }
    let chips = h.recent_chips();
    assert_eq!(chips.len(), full, "a chip for each color");
    assert!(chips.iter().all(|chip| opened.contains_rect(*chip)), "every chip shows in {opened:?}: {chips:?}");
    assert!(chips[0].right() <= chips[1].left() && chips[0].top() == chips[1].top(), "the chips lie in a row: {chips:?}");
    let oldest = *h.app.session.recent_colors.last().expect("a color");
    h.click(chips[full - 1].center());
    h.frames(1);
    assert_eq!(h.app.session.recent_colors.first(), Some(&oldest), "a click on the last chip picks its color");
}

/// A drag of the flyout's side edge sets its width alone. A drag of its bottom edge sets its height, up to where the
/// spectrum stops growing, and a height saved taller than that shows at the same limit. A later side drag keeps the
/// saved height.
#[test]
fn a_resize_of_the_color_flyout_stops_where_its_spectrum_does() {
    let mut h = Harness::new();
    h.open_color();
    let (opened, spectrum) = (h.color_flyout(), h.spectrum());
    h.drag(opened.left_center() + vec2(1.0, 0.0), opened.left_center() + vec2(-199.0, 0.0));
    let (width, height) = h.color_flyout_saved();
    assert!(width.is_some_and(|width| width > opened.width()) && height.is_none(), "the side edge saves {width:?} and {height:?}");
    let wide = h.color_flyout();
    assert!(wide.width() > opened.width() && wide.height() <= opened.height() + 0.5, "{opened:?} then {wide:?}");

    let foot = wide.center_bottom() - vec2(0.0, 1.0);
    h.drag(foot, foot + vec2(0.0, 600.0));
    let (tall, grown) = (h.color_flyout(), h.spectrum());
    assert!(grown.height() > spectrum.height(), "the spectrum grows with the flyout: {spectrum:?} then {grown:?}");
    let by = tall.height() - wide.height();
    assert!((by - (grown.height() - spectrum.height())).abs() < 1.0, "the flyout grows by {by}, as its spectrum does: {tall:?}");

    let saved_height = h.color_flyout_saved().1.expect("the bottom edge saves a height");
    h.drag(tall.left_center() + vec2(1.0, 0.0), tall.left_center() + vec2(-79.0, 0.0));
    let (width, height) = h.color_flyout_saved();
    assert!(width.is_some_and(|width| width > tall.width()), "the later side drag saves a wider flyout: {width:?}");
    assert_eq!(height, Some(saved_height), "the side edge preserves the height saved by the bottom edge");

    let mut layout = h.layout();
    let columns = end_dock_mut(&mut layout).expect("the end dock");
    let group = columns.iter_mut().flat_map(|column| &mut column.groups).find(|group| group.panels.iter().any(|panel| panel == "color"));
    group.expect("the Color panel's group").flyout_height = Some(900.0);
    h.set_layout(layout);
    h.frames(3);
    assert!((h.color_flyout().height() - tall.height()).abs() < 1.0, "a height of 900 saved before: {:?} for {tall:?}", h.color_flyout());
}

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
