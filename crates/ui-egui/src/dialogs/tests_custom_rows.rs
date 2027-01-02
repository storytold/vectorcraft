//! Dialogs whose custom rows lay out several controls side by side or one under another take the width of their rows,
//! read from the access tree of the window.

use egui::accesskit::Role;
use serde_json::json;

use super::tests::{SCREEN, app, frame, settle};
use crate::VectorcraftApp;

include!("../tests/support/dialogs/tests_custom_rows.rs");

/// Free Distort is as wide as its other rows need, and its box takes most of the pad's height.
#[test]
fn free_distort_fits_its_box() {
    let mut a = app();
    a.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 80})).unwrap();
    a.run("select.all", json!({})).unwrap();
    super::effect::open(&mut a, &json!({"effect": super::free_distort::FREE_DISTORT})).unwrap();
    let width = dialog_width(&mut a, "Free Distort");
    assert!(width < SCREEN.x / 2.0, "Free Distort is {width} pt wide in a {} pt window", SCREEN.x);

    let out = frame(&mut a, vec![]);
    let update = out.platform_output.accesskit_update.expect("an accessibility tree");
    let center = |name: &str| {
        let handle = update.nodes.iter().find(|(_, node)| node.label() == Some(name)).and_then(|(_, node)| node.bounds());
        let b = handle.unwrap_or_else(|| panic!("the {name} handle is shown"));
        ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)
    };
    let (top_left, bottom_right) = (center("Top left corner"), center("Bottom right corner"));
    let (wide, tall) = (bottom_right.0 - top_left.0, bottom_right.1 - top_left.1);
    let least = craft::ui::runtime::env::Env::of_root(a.ui_ctx.as_ref().expect("a window app")).tokens.size.plot.height;
    assert!(tall > f64::from(least), "the box is {tall} pt tall");
    assert!((wide / tall - 1.25).abs() < 0.02, "the box is {wide} by {tall} pt, in the proportions of the object");
}
