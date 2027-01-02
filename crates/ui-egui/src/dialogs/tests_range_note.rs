//! A number typed past the limit of a dialog's field becomes the limit, and the dialog names the range until the field
//! gets another value.

use craft::ui::contract::Role;
use craft::ui::runtime::env::{Env, UnitKind};
use craft::ui::text::TextWords;
use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_tools::builder::LP_BUCKET_WIDTH_RANGE;

use super::tests::{app, fields, is_open, objects, set};
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// The dialogs over a document with a selected rectangle, and the dialog that `open` opens.
fn dialog(open: fn(&mut VectorcraftApp)) -> Panel {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 112, "height": 62})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 1000.0));
    open(&mut panel.app());
    panel.frame();
    panel.frame();
    panel
}

fn open_bucket(app: &mut VectorcraftApp) {
    crate::toolbar::open_options(app, "livePaintBucket").unwrap();
}

/// Types `text` over the number of `field` and leaves the field.
fn enter(panel: &mut Panel, field: &str, text: &str) {
    panel.click_role(field, Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text(text);
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    panel.frame();
}

fn paints(panel: &Panel, text: &str) -> bool {
    panel.texts().iter().any(|(run, _)| run == text)
}

/// The message of a field that takes whole numbers from `low` to `high`.
fn whole(panel: &Panel, low: &str, high: &str) -> String {
    Env::of_root(panel.ctx()).words::<TextWords>().range_integer.fill(&[("low", low), ("high", high)])
}

/// The message of a field that takes values of `unit` from `low` to `high`.
fn of_unit(panel: &Panel, unit: UnitKind, low: f64, high: f64) -> String {
    let env = Env::of_root(panel.ctx());
    let end = |n| env.units().text(unit, n, 0..=3);
    env.words::<TextWords>().range_value.fill(&[("low", &end(low)), ("high", &end(high))])
}

#[test]
fn split_into_grid_names_the_range_of_a_count_until_another_count_lands() {
    let mut panel = dialog(super::path_ops::open_split);
    let message = whole(&panel, "1", "500");
    assert!(!paints(&panel, &message), "the dialog opens without the message");

    enter(&mut panel, "Rows:", "900");
    assert_eq!(fields(&panel.app())["rows"].as_f64(), Some(500.0));
    assert!(paints(&panel, &message), "{message} in {:?}", panel.texts());

    enter(&mut panel, "Rows:", "4");
    assert_eq!(fields(&panel.app())["rows"].as_f64(), Some(4.0));
    assert!(!paints(&panel, &message), "a count in the range takes the message away");

    enter(&mut panel, "Columns:", "0");
    assert_eq!(fields(&panel.app())["columns"].as_f64(), Some(1.0));
    assert!(paints(&panel, &message));
    set(&mut panel.app(), "columns", json!(3));
    panel.frame();
    panel.frame();
    assert!(!paints(&panel, &message), "a count set from outside takes the message away");
}

/// A gutter has no upper limit, so its message names the lower one only.
#[test]
fn split_into_grid_names_only_the_lower_limit_of_a_gutter() {
    let mut panel = dialog(super::path_ops::open_split);
    enter(&mut panel, "Rows: Gutter:", "-5");
    assert_eq!(fields(&panel.app())["rowGutter"].as_f64(), Some(0.0));
    let low = Env::of_root(panel.ctx()).units().text(UnitKind::Points, 0.0, 0..=3);
    let message = format!("A value of at least {low} is required. Closest value inserted.");
    assert!(paints(&panel, &message), "{message} in {:?}", panel.texts());

    let rows = whole(&panel, "1", "500");
    panel.take_said();
    enter(&mut panel, "Rows:", "900");
    assert!(paints(&panel, &rows), "the message of the last edit replaces the one of a field drawn after it");
    assert!(!paints(&panel, &message));
    assert_eq!(panel.take_said().iter().filter(|said| **said == rows).count(), 1, "the message is announced once");
}

#[test]
fn transform_each_names_the_range_of_a_scale() {
    let mut panel = dialog(|app| {
        crate::menus::invoke(app, "object.transformEach", json!({}));
    });
    let message = of_unit(&panel, UnitKind::Percent, -100_000.0, 100_000.0);
    assert!(!paints(&panel, &message));
    enter(&mut panel, "Scale Horizontal:", "200000");
    assert_eq!(fields(&panel.app())["scaleH"].as_f64(), Some(100_000.0));
    assert!(paints(&panel, &message), "{message} in {:?}", panel.texts());
}

/// The Enter that sets a number to its limit leaves each dialog open with the message, and the next one confirms.
#[test]
fn enter_past_a_limit_keeps_the_dialog_open_once() {
    type Open = fn(&mut VectorcraftApp);
    let dialogs = [
        (open_bucket as Open, "Width", "99"),
        (super::path_ops::open_split, "Rows:", "0"),
        (
            |app| {
                crate::menus::invoke(app, "object.transformEach", json!({}));
            },
            "Scale Horizontal:",
            "200000",
        ),
    ];
    for (open, field, past) in dialogs {
        let mut panel = dialog(open);
        panel.click_role(field, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(past);
        for stays_open in [true, false] {
            panel.key(Key::Enter, Modifiers::NONE);
            panel.frame();
            panel.frame();
            assert_eq!(is_open(&panel.app()), stays_open, "{field}");
        }
    }
}

/// The click on Copy that sets a number to its limit leaves Transform Each open with the message and copies nothing. The
/// next click copies.
#[test]
fn copy_past_a_limit_keeps_transform_each_open_once() {
    let mut panel = dialog(|app| {
        crate::menus::invoke(app, "object.transformEach", json!({}));
    });
    let message = of_unit(&panel, UnitKind::Percent, -100_000.0, 100_000.0);
    panel.click_role("Scale Horizontal:", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("200000");
    for stays_open in [true, false] {
        // The press leaves the field, and the release picks Copy.
        panel.press("Copy");
        panel.frame();
        panel.release();
        panel.frame();
        panel.frame();
        assert_eq!(is_open(&panel.app()), stays_open);
        assert_eq!(paints(&panel, &message), stays_open);
        assert_eq!(objects(&panel.app()), if stays_open { 1 } else { 2 });
    }
}

/// The message belongs to the edit: a dialog opened again on the same limit does not show it.
#[test]
fn live_paint_bucket_options_name_the_range_of_width_and_open_again_without_it() {
    let mut panel = dialog(open_bucket);
    let (low, high) = LP_BUCKET_WIDTH_RANGE;
    let env = Env::of_root(panel.ctx());
    let (units, words) = (env.units(), env.words::<TextWords>());
    let end = |n| words.range_end.fill(&[("n", &units.number(n, 0..=1)), ("unit", &units.symbol(UnitKind::Pixels))]);
    let message = whole(&panel, &end(low), &end(high));

    enter(&mut panel, "Width", "99");
    assert_eq!(fields(&panel.app())["width"].as_f64(), Some(high));
    assert!(paints(&panel, &message), "{message} in {:?}", panel.texts());

    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(!is_open(&panel.app()));
    open_bucket(&mut panel.app());
    panel.frame();
    panel.frame();
    assert_eq!(fields(&panel.app())["width"].as_f64(), Some(high), "the options keep the limit");
    assert!(!paints(&panel, &message));
}
