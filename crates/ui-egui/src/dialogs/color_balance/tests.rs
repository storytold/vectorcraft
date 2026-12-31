use craft::ui::dialog::dialog_id;
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::dialogs::color_context::OwnerProfiles;
use crate::dialogs::host;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};

include!("../../tests/support/dialogs/color_balance/tests.rs");

#[test]
fn color_balance_headings_follow_the_interface_language() {
    use crate::i18n::{self, Lang, LangExt as _};
    use crate::tests::panel_harness::Panel;

    let previous = i18n::current();
    for (locale, channels_heading, options_heading) in [
        ("en", "Channels", "Adjust Options"),
        ("sv", "Kanaler", "Justeringsalternativ"),
        ("fr", "Canaux", "Options de réglage"),
        ("zh-hans", "通道", "调整选项"),
    ] {
        i18n::set_current(Lang::from_code(locale).expect("bundled locale"));
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open(&mut *panel.app());
        panel.frame();
        assert!(!panel.painted(channels_heading).is_empty(), "the dialog shows {channels_heading}");
        assert!(!panel.painted(options_heading).is_empty(), "the dialog shows {options_heading}");
        let custom = rows(&OwnerProfiles::default()).into_iter().find(|row| row.key == "channels").expect("the custom channel group");
        assert_eq!(custom.label.as_str(), channels_heading, "the custom row has the same name as its heading");
    }
    i18n::set_current(previous);
}

/// The channel labels share one column: in each mode the sliders start at one x and end at one x, whatever the
/// length of their own labels.
#[test]
fn channel_sliders_share_both_edges_in_each_mode() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 900.0));
    open(&mut *panel.app());
    panel.frame();
    for (mode, channels) in [("rgb", &["Red", "Green", "Blue"][..]), ("cmyk", &["Cyan", "Magenta", "Yellow", "Black"][..])] {
        let ctx = panel.ctx().clone();
        set(&panel.app(), &ctx, "mode", json!(mode));
        panel.frame();
        panel.frame();
        let first = panel.rect_role(channels[0], Role::SLIDER);
        for name in channels {
            let slider = panel.rect_role(name, Role::SLIDER);
            assert!(
                (slider.left() - first.left()).abs() < 0.5,
                "{mode}: {name} starts at x {}, {} at x {}",
                slider.left(),
                channels[0],
                first.left()
            );
            assert!(
                (slider.right() - first.right()).abs() < 0.5,
                "{mode}: {name} ends at x {}, {} at x {}",
                slider.right(),
                channels[0],
                first.right()
            );
        }
    }
}

#[test]
fn global_mode_shifts_the_tints_of_global_colours() {
    let (mut app, ctx) = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 1, "y": 0, "k": 0}, "spot": true})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 50})).unwrap();
    open(&mut app);
    set(&app, &ctx, "mode", json!("global"));
    set(&app, &ctx, "tint", json!(-20));
    host::pump(&mut app, &ctx);
    let tint = app.dialogs().unwrap().with(|host| host.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| params(d.fields())["tint"].clone()));
    assert_eq!(tint, Some(json!(-20.0)));
    confirm(&mut app, &ctx);
    let n = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let vectorcraft_color::Paint::Solid { swatch, tint, .. } = n.appearance.fill_paint() else { panic!() };
    assert_eq!(swatch.as_deref(), Some("Ink"), "the colour stays linked");
    assert!((tint - 0.3).abs() < 1e-6, "{tint}");
}
