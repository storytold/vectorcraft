//! The Swatch Strip docked or floating at its least width: one chip wide.

use egui::accesskit::Role;

use super::*;
use crate::panels::swatch_strip::ID;

/// The title of the strip, which names its tab and its body.
const TITLE: &str = "Swatch Strip";

/// The Swatch Strip in a column of its own beside the main column of the end dock, as wide as a new column.
fn docked() -> Harness {
    let mut h = Harness::new();
    h.app.run("window.panel.dock", json!({"panel": ID, "anchor": "properties", "placement": {"Column": {"after": false}}})).unwrap();
    h.frames(3);
    h
}

/// Where the strip's column was last drawn.
fn strip_column(h: &Harness) -> Rect {
    column_rect(&h.app, ID).expect("the strip's column is drawn")
}

/// Drags the inner edge of the strip's column far past its least width.
fn narrow(h: &mut Harness) {
    let column = strip_column(h);
    let edge = pos2(column.left() + 1.0, column.center().y);
    h.drag(edge, edge + vec2(column.width(), 0.0));
}

/// The strip's least width under the theme of the last frame.
fn least(h: &Harness) -> f32 {
    h.app.dock_rt.specs.strip_least[0]
}

/// The nodes of `role` centered in `area` in the last frame, each with its label, from the top down.
fn nodes_in(h: &Harness, role: Role, area: Rect) -> Vec<(String, Rect)> {
    let rect = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
    let mut found: Vec<_> = h
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| Some((node.label().unwrap_or_default().to_owned(), rect(node.bounds()?))))
        .filter(|(_, at)| at.is_positive() && area.contains(at.center()))
        .collect();
    found.sort_by(|(_, a), (_, b)| a.top().total_cmp(&b.top()));
    found
}

/// Asserts that the chips shown in `panel` start with None, and that each lies below the one before it, inside `panel`
/// from side to side.
fn assert_one_column(h: &Harness, panel: Rect) {
    let shown = nodes_in(h, Role::ColorWell, panel);
    assert_eq!(shown.first().map(|(name, _)| name.as_str()), Some("None"), "the None chip comes first");
    let chips: Vec<Rect> = shown.into_iter().map(|(_, at)| at).collect();
    assert!(chips.len() > 2, "the strip shows its chips: {chips:?}");
    let first = chips[0];
    assert!((first.width() - first.height()).abs() < 1.0, "the chip shows its whole width: {first:?}");
    let (before, after) = (first.left() - panel.left(), panel.right() - first.right());
    assert!(after >= before - 0.5, "the padding and the scroll bar have room beside the chip: {before} before it, {after} after it");
    for pair in chips.windows(2) {
        assert!(pair[1].top() >= pair[0].bottom(), "each chip lies below the one before it: {pair:?}");
    }
    for chip in chips {
        assert!(chip.left() >= panel.left() && chip.right() <= panel.right(), "the chip {chip:?} is inside {panel:?}");
    }
}

/// A column with nothing but the strip drags down to one chip wide, and the width comes back with the saved settings.
#[test]
fn a_column_of_the_strip_alone_drags_down_to_one_chip() {
    let mut h = docked();
    let before = strip_column(&h).width();
    assert!(before >= PANEL_MIN_WIDTH, "a strip docked in a new column opens as wide as other panels: {before}");
    narrow(&mut h);
    let column = strip_column(&h);
    assert!((column.width() - least(&h)).abs() < 1.0, "the column stops at one chip: {column:?}");
    assert_one_column(&h, column);
    let chip = nodes_in(&h, Role::ColorWell, column)[0].1;
    assert!(column.width() < 3.0 * chip.width(), "there is no room for a second chip and padding: {column:?} around {chip:?}");

    let saved = serde_json::to_vec(&h.app.ui).unwrap();
    let loaded = UiState::read_preferences(&saved).expect("the settings load").ui;
    let mut again = Harness::new();
    again.set_layout(layout_of(&loaded).clone());
    again.frames(3);
    assert!((strip_column(&again).width() - column.width()).abs() < 1.0, "the saved width comes back: {:?}", strip_column(&again));
}

/// A strip that shares its column with another panel, in a group under it or as a tab beside it, keeps the other panel's
/// minimum width.
#[test]
fn a_strip_beside_another_panel_keeps_the_wider_minimum() {
    for place in ["below", "onto"] {
        let mut h = docked();
        h.app.run("window.panel.dock", json!({"panel": "info", place: ID})).unwrap();
        h.frames(3);
        narrow(&mut h);
        let column = strip_column(&h);
        assert!((column.width() - PANEL_MIN_WIDTH).abs() < 1.0, "Info docked {place} the strip keeps its own width: {column:?}");
    }
}

/// A floating strip narrows to one chip as a docked one does.
#[test]
fn a_floating_strip_narrows_to_one_chip() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": ID, "x": 300, "y": 200, "width": 260, "height": 400})).unwrap();
    h.frames(3);
    let rect = float_rect(&h, ID);
    let grip = pos2(rect.right() - 1.0, rect.center().y);
    h.drag(grip, grip - vec2(rect.width(), 0.0));
    let width = body_width(&h, TITLE);
    assert!((width - least(&h)).abs() < 1.0, "the window stops at one chip: {width}");
    let window = Rect::from_min_size(rect.min, vec2(width, rect.height()));
    assert_one_column(&h, window);
}

/// A floating strip with another panel in its window keeps that panel's minimum width, also as the window's first panel.
#[test]
fn a_floating_strip_with_another_panel_keeps_the_wider_minimum() {
    for (panel, title, minimum) in [("info", "Info", PANEL_MIN_WIDTH), ("appearance", "Appearance", APPEARANCE_MIN_WIDTH)] {
        for place in ["below", "onto"] {
            let mut h = Harness::new();
            h.app.run("window.panel.float", json!({"panel": ID, "x": 300, "y": 200, "width": 400, "height": 400})).unwrap();
            h.app.run("window.panel.float", json!({"panel": panel, place: ID})).unwrap();
            h.frames(3);
            let rect = float_rect(&h, ID);
            let grip = pos2(rect.right() - 1.0, rect.center().y);
            h.drag(grip, grip - vec2(rect.width(), 0.0));
            let width = body_width(&h, title);
            assert!((width - minimum).abs() < 1.0, "{title} {place} the strip stops at its own minimum: {width}");
        }
    }
}

/// The flyout the strip shares with Info in a column of icons opens at the minimum width of the panel it shows, also when
/// its saved width is less.
#[test]
fn a_flyout_shared_with_the_strip_opens_at_the_shown_panels_minimum() {
    for (front, title) in [(ID, TITLE), ("info", "Info")] {
        let mut h = Harness::new();
        let mut layout = h.layout();
        for panel in [ID, "info"] {
            let _ = layout.apply(Action::close(panel.into()));
        }
        let minimum = if front == ID { least(&h) } else { PANEL_MIN_WIDTH };
        let columns = end_dock_mut(&mut layout).expect("the end dock");
        let column = columns.iter_mut().find(|column| column.iconic).expect("the icon column");
        let mut group = Group::new(vec![ID.to_owned(), "info".to_owned()], usize::from(front != ID));
        group.flyout_width = Some(1.0);
        column.groups.push(group);
        h.set_layout(layout);
        h.frames(3);
        h.app.ui.open_panel = Some(front.to_owned());
        h.frames(8);
        let width = body_width(&h, title);
        assert!((width - minimum).abs() < 2.0, "the flyout showing {title} opens {minimum} wide: {width}");
    }
}

/// In a floating window collapsed to icons, the strip's flyout opens at the strip's own minimum width: Info, in another
/// group of the window, is not in that flyout.
#[test]
fn a_flyout_of_a_floating_window_ignores_the_window_s_other_groups() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": ID, "x": 300, "y": 200, "width": 400, "height": 400})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "info", "below": ID})).unwrap();
    let mut layout = h.layout();
    let has_strip = |group: &Group<String>| group.panels.iter().any(|panel| panel == ID);
    let window = layout.floating.iter_mut().find(|window| window.column.groups.iter().any(has_strip)).expect("the strip floats");
    assert_eq!(window.column.groups.len(), 2, "Info has a group of its own under the strip");
    window.column.iconic = true;
    window.column.groups.iter_mut().find(|group| has_strip(group)).expect("the strip's group").flyout_width = Some(1.0);
    h.set_layout(layout);
    h.frames(3);
    h.app.ui.open_panel = Some(ID.to_owned());
    h.frames(8);
    let width = body_width(&h, TITLE);
    assert!((width - least(&h)).abs() < 2.0, "the flyout opens one chip wide: {width}");
}

/// Gives all the room of the split above the strip to what lies above it. True once that split is found.
fn give_room_to_the_canvas(node: &mut Node<String>) -> bool {
    match node {
        Node::Split { axis: Axis::Y, size, second, .. } if matches!(&**second, Node::Tabs { panels, .. } if panels.iter().any(|p| p == ID)) => {
            *size = SplitSize::Ratio(1.0);
            true
        }
        Node::Split { first, second, .. } => give_room_to_the_canvas(first) || give_room_to_the_canvas(second),
        _ => false,
    }
}

/// Docks the strip along the bottom of the window at its least height, and returns the rect of its body.
fn docked_at_the_bottom(h: &mut Harness) -> Rect {
    h.app.run("window.panel.dock", json!({"panel": ID, "anchor": CANVAS, "placement": {"Edge": "Bottom"}})).unwrap();
    let mut layout = h.layout();
    assert!(layout.root.as_mut().is_some_and(give_room_to_the_canvas), "the strip lies in a split under the canvas");
    h.set_layout(layout);
    h.frames(3);
    // The tab panel is the whole group; its body starts under the tab.
    let group = nodes_in(h, Role::TabPanel, Rect::EVERYTHING).into_iter().find(|(name, _)| name == TITLE).expect("the strip's group is drawn").1;
    let tab = h.named(ID, Role::Tab).expect("the strip's tab is drawn");
    Rect::from_min_max(pos2(group.left(), tab.bottom()), group.max)
}

/// Along the bottom of the window the strip keeps the height of one whole chip with its padding.
#[test]
fn a_strip_along_the_bottom_keeps_the_height_of_one_chip() {
    let mut h = Harness::new();
    let body = docked_at_the_bottom(&mut h);
    let (_, chip) = nodes_in(&h, Role::ColorWell, body).into_iter().find(|(name, _)| name == "None").expect("the None chip is drawn");
    let (above, below) = (chip.top() - body.top(), body.bottom() - chip.bottom());
    // A chip's bounds end where the panel cuts it off, so a cut chip is not square.
    assert!((chip.width() - chip.height()).abs() < 1.0, "the chip shows its whole height: {chip:?}");
    assert!(above > 0.0 && below > 0.0, "the chip has padding over and under it: {above} over it, {below} under it");
    assert!(body.height() < 3.0 * chip.height(), "the strip is one row high: {body:?} around {chip:?}");
}

/// The fills the last frame painted over the middle of `chip`, in paint order: the color of each rect, and the most opaque
/// color of each mesh, such as a gradient. Clear fills are left out.
fn fills_over(h: &Harness, chip: Rect) -> Vec<egui::Color32> {
    let middle = chip.shrink(chip.height().min(chip.width()) / 4.0);
    crate::tests_labels::painted_shapes(&h.shapes)
        .into_iter()
        .filter_map(|(shape, transform, clip)| {
            let color = match shape {
                egui::Shape::Rect(rect) => rect.fill,
                egui::Shape::Mesh(mesh) => mesh.vertices.iter().map(|vertex| vertex.color).max_by_key(|color| color.a())?,
                _ => return None,
            };
            let seen = clip.intersect(transform * shape.visual_bounding_rect()).intersect(middle);
            (color.a() > 0 && seen.is_positive()).then_some(color)
        })
        .collect()
}

/// Every chip in view shows its swatch's own color with nothing painted over it, also at the edge past which more chips
/// are hidden: in the one row along the bottom of the window, and in a column one chip wide.
#[test]
fn chips_beside_hidden_ones_show_their_own_color() {
    // More chips of one color than a row or a column of the window holds, ahead of the document's other swatches.
    let tones: Vec<String> = (0..60).map(|i| format!("Tone {i}")).collect();
    let teal = egui::Color32::from_rgb(0x2a, 0x9d, 0x8f);
    for bottom in [true, false] {
        let mut h = Harness::new();
        for name in &tones {
            h.app.run("swatch.new", json!({"name": name, "color": "#2a9d8f"})).unwrap();
        }
        h.app.run("swatch.move", json!({"names": &tones, "to": 0})).unwrap();
        let strip = if bottom {
            docked_at_the_bottom(&mut h)
        } else {
            h.app.run("window.panel.dock", json!({"panel": ID, "anchor": "properties", "placement": {"Column": {"after": false}}})).unwrap();
            h.frames(3);
            narrow(&mut h);
            strip_column(&h)
        };
        // No chip is under the pointer.
        h.frame(vec![Event::PointerGone]);
        h.frames(3);
        // A chip's bounds end where the panel cuts it off. One with less than half its height left shows little but its outline.
        let cut_short = |chip: &Rect| chip.height() < chip.width() / 2.0;
        let shown: Vec<_> = nodes_in(&h, Role::ColorWell, strip).into_iter().filter(|(name, chip)| name != "None" && !cut_short(chip)).collect();
        assert!(shown.len() > 2 && shown.len() < tones.len(), "bottom {bottom}: some chips show and some are hidden: {}", shown.len());
        for (name, chip) in shown {
            assert_eq!(fills_over(&h, chip).last(), Some(&teal), "bottom {bottom}: {name} at {chip:?} shows its own color");
        }
    }
}

/// At its least width the strip's group keeps its panel menu, which closes the panel, and a drag of its header moves the
/// strip out of the dock.
#[test]
fn a_slim_strips_header_still_opens_its_menu_and_moves_it() {
    let menu_button = |h: &Harness| {
        let column = strip_column(h);
        let menu =
            nodes_in(h, Role::Button, column).into_iter().find(|(name, _)| name == "Panel Menu").expect("the slim header has its menu button").1;
        assert!((column.width() - least(h)).abs() < 1.0, "the header is as narrow as the strip gets: {column:?}");
        assert!(column.contains_rect(menu), "the menu button {menu:?} is whole inside {column:?}");
        menu
    };
    let mut h = docked();
    narrow(&mut h);
    let menu = menu_button(&h);
    h.click(menu.center());
    h.frames(3);
    let close = h.named("Close", Role::MenuItem).expect("the panel menu has Close");
    h.click(close.center());
    h.frames(3);
    assert!(h.layout().place(&ID.to_owned()).is_none(), "Close in the menu closes the strip");

    let mut h = docked();
    narrow(&mut h);
    let (column, menu) = (strip_column(&h), menu_button(&h));
    let header = pos2((column.left() + menu.left()) / 2.0, menu.center().y);
    h.drag(header, h.canvas().center());
    h.frames(3);
    assert!(floating_window(&h.layout(), ID).is_some(), "a drag from the header takes the strip out of the dock");
}

/// A slim strip with more chips than it has room for scrolls with the wheel to its last one.
#[test]
fn a_slim_strip_scrolls_to_its_last_chip() {
    let mut h = Harness::new();
    for i in 0..80 {
        h.app.run("swatch.new", json!({"name": format!("Tone {i}"), "color": format!("#{:02x}4080", 3 * i)})).unwrap();
    }
    h.app.run("window.panel.dock", json!({"panel": ID, "anchor": "properties", "placement": {"Column": {"after": false}}})).unwrap();
    h.frames(3);
    narrow(&mut h);
    let column = strip_column(&h);
    let in_view = |h: &Harness| nodes_in(h, Role::ColorWell, column).iter().any(|(name, chip)| name == "Tone 79" && column.contains_rect(*chip));
    assert!(!in_view(&h), "the last chip starts below the column's end");
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -600.0),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..12 {
        h.frame(vec![Event::PointerMoved(column.center()), wheel.clone()]);
    }
    h.frames(10);
    assert!(in_view(&h), "the wheel brings the last chip into view");
}

/// Closes the only document.
fn close_document(h: &mut Harness) {
    h.app.session.execute("file.close", &json!({"index": 0})).unwrap();
    h.app.sync_views();
    h.frames(3);
    assert!(h.app.session.active().is_none(), "no document is open");
}

/// Where the last frame drew the strip's message for no open document.
fn message(h: &Harness) -> Option<(Rect, Rect)> {
    painted_text(h, |text| text.contains("see its swatches"))
}

/// With no document open a slim strip shows an icon named as the message is; a column as wide as other panels shows the
/// message itself.
#[test]
fn a_slim_strip_without_a_document_shows_an_icon_for_its_message() {
    let mut h = docked();
    close_document(&mut h);
    assert!(message(&h).is_some(), "a wide strip shows the message");
    narrow(&mut h);
    let column = strip_column(&h);
    assert!(message(&h).is_none(), "a slim strip has no room for the message");
    let icon = h.named("No document", Role::Image).expect("the icon is named as the message is");
    assert!(column.contains_rect(icon), "the icon {icon:?} is whole inside {column:?}");
}

/// Along the bottom of the window a strip one chip high is too short for the message, however wide it is, and shows the
/// icon.
#[test]
fn a_low_strip_without_a_document_shows_an_icon_for_its_message() {
    let mut h = Harness::new();
    let body = docked_at_the_bottom(&mut h);
    assert!(body.width() > PANEL_MIN_WIDTH, "the strip is wide enough for the message: {body:?}");
    close_document(&mut h);
    assert!(message(&h).is_none(), "a strip one chip high has no room for the message");
    let icons = nodes_in(&h, Role::Image, body);
    assert!(icons.iter().any(|(name, _)| name == "No document"), "the icon is named as the message is: {icons:?}");
}
