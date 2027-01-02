//! Headless frames of the Stroke panel's width profile library: the ≡ menu's Add to Profiles…,
//! Delete Profile and Reset Profiles, and the Profile select listing saved profiles and disabled
//! while the strokes draw with a brush.

use serde_json::json;
use vectorcraft_doc::WidthProfile;

use crate::tests::panel_harness::Panel;
// PLAN: assumed path of object-panels-w8's `Panel` harness (op.A15).
use super::tests_appearance::run;
use super::*;

include!("../../../ui-egui/src/tests/support/panels/tests_strokedepth.rs");

#[test]
fn dropdown_lists_saved_profiles_and_applies_them() {
    let mut panel = panel();
    set_profile(&mut panel.app(), custom());
    run(&mut panel.app(), "stroke.widthProfile.add", json!({"name": "Mine"}));
    run(&mut panel.app(), "stroke.set", json!({"profile": "uniform"}));
    panel.frame();
    panel.click("Profile");
    for p in WidthProfile::PRESETS {
        assert!(panel.shows(p.label), "{} is listed", p.label);
    }
    panel.click("Mine");
    assert_eq!(profile_points(&panel.app()), Some(custom().points));
}

/// The End arrowhead select lists the notched arrow under its name, right after Arrow, and
/// picking it gives the stroke that end head.
#[test]
fn arrowhead_select_lists_the_notched_arrow_after_arrow() {
    let mut panel = panel();
    panel.frame();
    panel.click("End arrowhead");
    let (arrow, notched, open) = (panel.rect("Arrow"), panel.rect("Notched Arrow"), panel.rect("Arrow (open)"));
    assert!(arrow.center().y < notched.center().y && notched.center().y < open.center().y, "{arrow:?} {notched:?} {open:?}");
    panel.click("Notched Arrow");
    assert_eq!(current_stroke(&panel.app()).and_then(|s| s.end_arrow), Some(vectorcraft_doc::Arrowhead::NotchedArrow));
}
