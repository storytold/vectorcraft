//! The Color Wheel panel's Show Opacity row drawn headless through the `Fixture`: the setting and
//! `ui.colorWheel`, the slider on a fill, a gradient stop and a freeform point, the keys, screen
//! readers, the percent field and the gray row.

use craft::ui::runtime::access::Role;
use craft::ui::testing::Target;
use craft::ui::testing::focus::AccessActionKind;
use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_engine::Session;

use super::tests_color_wheel::Panel;
use crate::VectorcraftApp;

include!("../tests/support/panels/tests_color_wheel_opacity.rs");

/// The selected freeform point takes the opacity.
#[test]
fn the_selected_freeform_point_takes_the_opacity() {
    let mut app = app();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    let mut p = Panel::new(app);
    act(&mut p, AccessActionKind::SetValue(60.0));
    let Paint::Gradient(g) = crate::panels::current_paints(&p.app()).0 else { panic!("still a gradient") };
    let f = super::gradient::shown_points(&g);
    assert!((f.points[0].opacity - 0.6).abs() < 1e-6, "{:?}", f.points.iter().map(|p| p.opacity).collect::<Vec<_>>());
}
