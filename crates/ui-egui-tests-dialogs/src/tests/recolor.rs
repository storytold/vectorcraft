//! Recolor Artwork (M3.78) and Edit or Apply Color Group (M3.79), driven through the dialog host.

use craft::color_ui::ui::ColorPickerDialog;
use craft::ui::dialog::{DialogId, StackDialog};
use egui::{Event, Modifiers, PointerButton, Pos2, Rect};
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::dialogs::recolor::fixture::Recolor;

include!("../../../ui-egui/src/tests/support/tests/recolor.rs");

/// When the library's first swatch of a row's new color is a process color, the row shows no Tint,
/// even with a spot color of that color after it: `recolor.apply` gives the art the first one.
#[test]
fn a_process_swatch_before_a_spot_one_of_its_color_shows_no_tint() {
    let mut app = app();
    let lib = library_of(
        &mut app,
        &[
            json!({"name": "Mix Process", "color": {"c": 0, "m": 1, "y": 0, "k": 0}}),
            json!({"name": "Mix Ink", "color": {"c": 0, "m": 1, "y": 0, "k": 0}, "spot": true}),
        ],
    );
    art(&mut app, &["cmyk 0 100 0 0"]);
    let mut r = assign(app, json!({"library": lib}));
    put(&mut r, "__sel", json!([0]));
    assert!(!has(&r, "Tint"), "no Tint for a process swatch");
    assert!(has(&r, "C"), "the CMYK sliders");
}

/// A spot color whose components are finer than a row's color key still shows Tint: the row's
/// rounded color snaps back to it, as `recolor.apply` snaps it.
#[test]
fn a_spot_color_finer_than_the_rows_key_shows_tint() {
    let mut app = app();
    let lib = library_of(&mut app, &[json!({"name": "Mix Fine", "color": {"c": 0, "m": 0.12345, "y": 0, "k": 0}, "spot": true})]);
    art(&mut app, &["cmyk 0 12 0 0"]);
    let mut r = assign(app, json!({"library": lib}));
    put(&mut r, "__sel", json!([0]));
    assert!(has(&r, "Tint"), "the spot row shows Tint");
}

/// With Limit to Library and a Global Adjust, a row shows Tint only when the library's swatch
/// nearest its adjusted new color is a spot color: `recolor.apply` adjusts the color before it
/// snaps it to the library.
#[test]
fn a_global_adjust_picks_the_library_swatch_that_decides_the_tint() {
    let mut app = app();
    let lib = library_of(
        &mut app,
        &[
            json!({"name": "Red Ink", "color": {"c": 0, "m": 1, "y": 1, "k": 0}, "spot": true}),
            json!({"name": "Dark Red", "color": {"c": 0, "m": 1, "y": 1, "k": 0.5}}),
        ],
    );
    art(&mut app, &["cmyk 0 100 100 0"]);
    let mut r = assign(app, json!({"library": lib}));
    put(&mut r, "__sel", json!([0]));
    assert!(has(&r, "Tint"), "without an adjust the row takes Red Ink: Tint");
    put(&mut r, "globalAdjust", json!({"brightness": -50.0}));
    assert!(!has(&r, "Tint"), "the darker red snaps to the process swatch: no Tint");
}

/// A double-click on a row's new color opens no picker behind another drawing, where the row could not take its answer:
/// the status bar says why, and the picker does not open later when the dialog's drawing comes back.
#[test]
fn a_double_click_behind_another_drawing_opens_no_picker() {
    let mut app = app();
    art(&mut app, &["#ff0000"]);
    let mut r = assign(app, json!({}));
    r.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    r.settled().double_click("New 1").settled();
    assert!(picker(&r).is_none(), "no picker opens");
    assert_eq!(r.app().ui.status, "Return to the document where Recolor Artwork opened.");
    r.app().run("document.activate", json!({"index": 0})).unwrap();
    r.settled();
    assert!(picker(&r).is_none(), "nor once the drawing is back in front");
    r.double_click("New 1").settled();
    assert!(picker(&r).is_some(), "a double-click there opens it");
}

/// A library with more swatches than one row of the picker holds wraps them into rows inside the
/// picker, and its last swatch can be picked.
#[test]
fn a_long_library_wraps_inside_the_picker_and_its_last_swatch_picks() {
    const COUNT: usize = 120;
    let mut app = app();
    art(&mut app, &["#ff0000", "#0000ff"]);
    let swatches: Vec<Value> =
        (0..COUNT).map(|i| json!({"name": format!("Lib {i}"), "color": format!("#{:02x}{:02x}80", 2 * i, 255 - 2 * i)})).collect();
    let lib = library_of(&mut app, &swatches);
    let mut r = assign(app, json!({"library": lib}));
    let at = rect(&r, "New 1").center();
    right_click(&mut r, at);
    tap(&mut r, "Pick from Swatches");
    let (first, last) = (rect(&r, "Lib 0"), rect(&r, &format!("Lib {}", COUNT - 1)));
    let dialog = r.dialog_rect("Color Picker").expect("one Color Picker dialog is open");
    let models = rect(&r, "Color Models");
    assert!(dialog.expand(0.5).contains_rect(models), "the Color Models button {models:?} lies inside the picker {dialog:?}");
    assert!(dialog.expand(0.5).contains_rect(last), "the last swatch {last:?} lies inside the picker {dialog:?}");
    assert!(last.top() > first.bottom(), "the swatches wrap into more than one row");
    tap(&mut r, &format!("Lib {}", COUNT - 1));
    let picked = r.host(|host, _| host.get::<ColorPickerDialog>().and_then(|p| p.picked_swatch())).flatten();
    assert_eq!(picked.map(|s| s.index), Some(COUNT - 1), "a click on the last swatch picks it");
}

/// `ui.recolorUndo` and `ui.recolorRedo` preview the step they go to at once, without a frame
/// between, as the buttons do.
#[test]
fn the_recolor_undo_and_redo_commands_preview_the_step() {
    let mut app = app();
    art(&mut app, &["#ff0000", "#e01010", "#0000ff", "#1010e0"]);
    let mut r = open(app, json!({}));
    r.settled();
    let start = fills(&r.app());
    put(&mut r, "globalAdjust", json!({"saturation": -100}));
    let adjusted = fills(&r.app());
    assert_ne!(adjusted, start, "the adjustment previews");
    r.app().run("ui.recolorUndo", json!({})).unwrap();
    assert_eq!(fills(&r.app()), start, "Undo Changes previews the step before");
    r.app().run("ui.recolorRedo", json!({})).unwrap();
    assert_eq!(fills(&r.app()), adjusted, "Redo Changes previews the step after");
    r.cancel();
}
