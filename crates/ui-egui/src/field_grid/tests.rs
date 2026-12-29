//! Where the shared grids put fields and buttons at the width a panel opens at and at its least width, and that the panels
//! use them.

use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Role, Sizing};
use craft::ui::text::NumberField;
use egui::Rect;
use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::panel_docking::{PANEL_MIN_WIDTH, floating_size};
use crate::tests::panel_harness::{Panel, ROOM};

/// About the width of a panel's body when it opens.
const OPENING: f32 = 240.0;

/// An app whose document holds one selected rectangle.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 36})).unwrap();
    app
}

/// The panel that `draw` shows over `app`, in a room of `width`.
fn at(app: VectorcraftApp, width: f32, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Panel {
    let mut panel = Panel::new(app, draw);
    panel.room(egui::vec2(width, ROOM.y)).frame();
    panel.frame();
    panel
}

/// Whether `a` stands before `b` on one line.
fn beside(a: Rect, b: Rect) -> bool {
    a.right() <= b.left() && a.y_range().intersects(b.y_range())
}

/// Whether `a` stands over `b` and both start at one edge.
fn over(a: Rect, b: Rect) -> bool {
    a.bottom() <= b.top() && (a.left() - b.left()).abs() < 1.0
}

fn numbers(_: &mut VectorcraftApp, ui: &mut egui::Ui) {
    halves(ui, "numbers", |ui| {
        for name in ["One", "Two", "Three"] {
            NumberField::new(name, Bind::given(Some(1.0))).sizing(Sizing::FillWidth).show(ui);
        }
    });
}

#[test]
fn halves_put_two_fields_on_a_line_and_stack_them_where_they_do_not_fit() {
    let field = |panel: &Panel, name| panel.rect_role(name, Role::SPIN_BUTTON);
    let wide = at(app(), OPENING, numbers);
    let (one, two, three) = (field(&wide, "One"), field(&wide, "Two"), field(&wide, "Three"));
    assert!(beside(one, two) && over(one, three), "two columns: {one:?} {two:?} {three:?}");
    assert!((one.width() - two.width()).abs() < 1.0, "the columns share the width: {one:?} {two:?}");
    let narrow = at(app(), one.width() * 1.2, numbers);
    let (one, two, three) = (field(&narrow, "One"), field(&narrow, "Two"), field(&narrow, "Three"));
    assert!(over(one, two) && over(two, three), "one column: {one:?} {two:?} {three:?}");
}

fn buttons(_: &mut VectorcraftApp, ui: &mut egui::Ui) {
    controls_line(ui, "buttons", |ui| {
        for name in ["First Command", "Second Command", "Third Command"] {
            Button::new(name).show(ui);
        }
    });
}

#[test]
fn a_controls_line_moves_the_button_with_no_room_to_the_next_line() {
    let names = ["First Command", "Second Command", "Third Command"];
    let wide = at(app(), 2.0 * ROOM.x, buttons);
    let [first, second, third] = names.map(|name| wide.rect(name));
    assert!(beside(first, second) && beside(second, third), "one line: {first:?} {second:?} {third:?}");
    let width = second.right() + 1.0;
    let narrow = at(app(), width, buttons);
    let [first, second, third] = names.map(|name| narrow.rect(name));
    assert!(beside(first, second) && over(first, third), "two lines: {first:?} {second:?} {third:?}");
    narrow.assert_whole(&names, width);
}

#[test]
fn a_magic_wand_tolerance_stands_on_the_line_of_its_check_box() {
    let mut app = app();
    app.run("magicWand.set", json!({"strokeColor": true, "strokeWeight": true, "opacity": true})).unwrap();
    let mut panel = at(app, OPENING, crate::panels::magic_wand::show);
    let labels = [tl!("Fill Color"), tl!("Stroke Color"), tl!("Stroke Weight"), tl!("Opacity")];
    let line = |panel: &Panel, label: &str| {
        (panel.rect_role(label, Role::CHECK_BOX), panel.rect_role(&format!("{} {label}", tl!("Tolerance:")), Role::SPIN_BUTTON))
    };
    for label in labels {
        let (check, tolerance) = line(&panel, label);
        assert!(beside(check, tolerance), "{label}: {check:?} {tolerance:?}");
    }
    // Too narrow for both: the tolerance stands under its own check box, over the next one.
    let narrow = 0.7 * OPENING;
    panel.room(egui::vec2(narrow, ROOM.y)).frame();
    panel.frame();
    let mut above = f32::NEG_INFINITY;
    for label in labels {
        let (check, tolerance) = line(&panel, label);
        assert!(above <= check.top() && check.bottom() <= tolerance.top(), "{label}: {check:?} {tolerance:?}");
        assert!(tolerance.right() <= narrow, "{label} stays in the panel: {tolerance:?}");
        above = tolerance.bottom();
    }
}

#[test]
fn the_parametric_shapes_width_and_height_share_a_line() {
    let mut app = app();
    app.run("addon.pathtools.shape.create", json!({"kind": "gear", "center": [150, 150]})).unwrap();
    let field = |panel: &Panel, name| panel.rect_role(name, Role::SPIN_BUTTON);
    let panel = at(app, OPENING, crate::addons::pathtools::shape::show);
    let (width, height) = (field(&panel, tl!("W")), field(&panel, tl!("H")));
    assert!(beside(width, height), "{width:?} {height:?}");
    let (count, rotation) = (field(&panel, tl!("Count")), field(&panel, tl!("Rotation")));
    assert!(beside(count, rotation) && over(width, count), "{count:?} {rotation:?}");
}

#[test]
fn the_unit_converter_lists_its_units_in_two_columns() {
    let mut panel = at(app(), OPENING, crate::addons::units::show);
    let field = |panel: &Panel, name| panel.rect_role(name, Role::SPIN_BUTTON);
    let (points, picas, inches) = (field(&panel, tl!("Points")), field(&panel, tl!("Picas")), field(&panel, tl!("Inches")));
    assert!(beside(points, picas) && over(points, inches), "{points:?} {picas:?} {inches:?}");
    // The body of a panel at its least width.
    let narrow = PANEL_MIN_WIDTH - 20.0;
    panel.room(egui::vec2(narrow, ROOM.y)).frame();
    panel.frame();
    let (points, picas) = (field(&panel, tl!("Points")), field(&panel, tl!("Picas")));
    assert!(over(points, picas), "one column: {points:?} {picas:?}");
    let copy = panel.rect(&format!("{} {}", tl!("Copy"), tl!("Points")));
    assert!(beside(points, copy) && copy.right() <= narrow, "the copy button stays in the panel: {copy:?}");
}

#[test]
fn the_attributes_url_controls_line_up_and_the_note_fills_the_panel() {
    let panel = at(app(), OPENING, crate::panels::attributes::show);
    let map = panel.rect_role("Image Map", Role::COMBO_BOX);
    let browser = panel.rect(tl!("Browser"));
    assert!(beside(map, browser), "{map:?} {browser:?}");
    let url = panel.rect_role("URL", Role::COMBO_BOX);
    assert!(over(map, url), "the two fields start at one edge: {map:?} {url:?}");
    let note = panel.rect_role("Note", Role::MULTILINE_TEXT_INPUT);
    assert!(OPENING - note.width() < 20.0, "the note fills the panel: {note:?}");
}

#[test]
fn the_flattener_previews_selects_start_and_end_at_the_same_edges() {
    let panel = at(app(), OPENING, crate::panels::flattener_preview::show);
    let overprints = panel.rect_role(tl!("Overprints"), Role::COMBO_BOX);
    let preset = panel.rect_role(tl!("Preset:"), Role::COMBO_BOX);
    assert!(over(overprints, preset) && (overprints.right() - preset.right()).abs() < 1.0, "{overprints:?} {preset:?}");
}

#[test]
fn the_script_consoles_buttons_share_a_line() {
    let panel = at(app(), OPENING, crate::panels::script_console::show);
    let [clear, selected, all] = [tl!("Clear"), tl!("Copy Selected"), tl!("Copy All")].map(|name| panel.rect(name));
    assert!(beside(clear, selected) && beside(selected, all), "{clear:?} {selected:?} {all:?}");
}

#[test]
fn the_tabs_panels_fields_start_at_one_edge() {
    let mut app = app();
    app.run("text.create", json!({"x": 20, "y": 60, "text": "Sample"})).unwrap();
    let panel = at(app, OPENING, crate::panels::tabs::show);
    let leader = panel.rect_role(tl!("Leader:"), Role::TEXT_INPUT);
    let align_on = panel.rect_role(tl!("Align On:"), Role::TEXT_INPUT);
    assert!(over(leader, align_on), "{leader:?} {align_on:?}");
}

/// The room `panel` has for its content when a command floats it: its window less the padding at both sides.
fn opening_room(panel: &str) -> f32 {
    floating_size(panel).x - 20.0
}

/// An app whose document holds one selected line of type.
fn type_app() -> VectorcraftApp {
    let mut app = app();
    let id = app.run("text.create", json!({"x": 20, "y": 60, "text": "Sample"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app
}

#[test]
fn the_character_and_transform_panels_open_with_two_fields_to_a_line() {
    let character = at(type_app(), opening_room("character"), crate::panels::character::show);
    let (kerning, tracking) = (character.rect("Kerning"), character.rect("Tracking"));
    assert!(beside(kerning, tracking), "{kerning:?} {tracking:?}");
    let transform = at(app(), opening_room("transform"), crate::panels::transform::show);
    let [x, y, width, height] = ["X position", "Y position", "Width", "Height"].map(|name| transform.rect_role(name, Role::SPIN_BUTTON));
    assert!(beside(x, width) && beside(y, height) && over(x, y), "{x:?} {y:?} {width:?} {height:?}");
}

#[test]
fn the_glyphs_and_color_effects_panels_open_with_their_buttons_on_one_line() {
    let glyphs = at(type_app(), opening_room("glyphs"), crate::panels::glyphs::show);
    let [zoom, smaller, larger] = ["Zoom", "Scale down glyphs", "Scale up glyphs"].map(|name| glyphs.rect(name));
    assert!(beside(zoom, smaller) && beside(smaller, larger), "{zoom:?} {smaller:?} {larger:?}");
    let effects = at(app(), opening_room("colorEffects"), crate::addons::color::show);
    let [effect, filter, reset] = [tl!("Add as Effect"), tl!("Apply as Filter"), tl!("Reset")].map(|name| effects.rect(name));
    assert!(beside(effect, filter) && beside(filter, reset), "{effect:?} {filter:?} {reset:?}");
}

#[test]
fn the_variables_buttons_fill_each_line_of_the_footer() {
    let names = [tl!("Make Text Dynamic"), tl!("Lock Variables"), tl!("Capture Data Set"), tl!("Update Data Set")];
    let panel = at(app(), opening_room("variables"), crate::panels::variables::show);
    let [first, lock, capture, update] = names.map(|name| panel.rect(name));
    assert!(over(first, lock), "a second line: {first:?} {lock:?}");
    assert!(beside(lock, capture) && beside(capture, update), "the rest follow on it: {lock:?} {capture:?} {update:?}");
    let wide = at(app(), 2.0 * opening_room("variables"), crate::panels::variables::show);
    let [first, lock, capture, update] = names.map(|name| wide.rect(name));
    assert!(beside(first, lock) && beside(lock, capture) && beside(capture, update), "one line: {first:?} {lock:?} {capture:?} {update:?}");
}

/// The app's window with `panel` floating in it at the least width, its left edge at [`FLOAT_LEFT`].
fn floating_narrow(panel: &str) -> Panel {
    let mut window = Panel::new(app(), |app, ui| app.ui(ui));
    window.room(egui::vec2(900.0, 1000.0)).frame();
    let place = json!({"panel": panel, "x": FLOAT_LEFT, "y": 90, "width": PANEL_MIN_WIDTH, "height": 400});
    window.app().run("window.panel.float", place).unwrap();
    window.frame();
    window.frame();
    window
}

/// Where [`floating_narrow`] puts the window.
const FLOAT_LEFT: f32 = 60.0;

#[test]
fn the_symbols_footer_stays_on_one_line_in_the_narrowest_window() {
    let window = floating_narrow("symbols");
    let (place, delete) = (window.rect(tl!("Place Symbol Instance")), window.rect(tl!("Delete Symbol")));
    assert!(beside(place, delete), "{place:?} {delete:?}");
}

/// The dock leaves the padding of a panel with a frame of its own to that frame.
#[test]
fn a_framed_panels_footer_ends_one_padding_from_the_windows_edge() {
    let end = FLOAT_LEFT + PANEL_MIN_WIDTH;
    for (panel, last) in [
        ("colorGuide", tl!("Save color group to Swatch panel")),
        ("graphicStyles", tl!("Delete Graphic Style (Alt-click: without asking)")),
        ("symbols", tl!("Delete Symbol")),
        (crate::panels::links::ID, tl!("Edit Original")),
    ] {
        let button = floating_narrow(panel).rect(last);
        let room = end - button.right();
        // The panel padding is about 10 points.
        assert!((5.0..15.0).contains(&room), "{panel}: {room} between {button:?} and the edge");
    }
}
