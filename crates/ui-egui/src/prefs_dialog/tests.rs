use super::*;
use crate::Services;
use craft::ui::dialog::PromptChoice;
use craft::ui::patterns::preferences::{PageSpec, PreferencesModel};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::prefscmds::PREF_SPECS;

include!("../tests/support/prefs_dialog/tests.rs");

/// One headless pass of the open window.
fn frame(a: &mut VectorcraftApp, ctx: &egui::Context) {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(a, ui));
    out.textures_delta.clear();
}

/// Reset Preferences asked and answered with `choice`, with the passes the question's host needs.
fn reset_preferences(a: &mut VectorcraftApp, choice: PromptChoice) {
    // The question's host answers on the window's context.
    let ctx = a.ui_ctx.clone().expect("a window context");
    frame(a, &ctx);
    ask_reset(a);
    frame(a, &ctx);
    answer_reset(a, choice);
    frame(a, &ctx);
}

/// Runs `f` over the pages the open window builds from its draft.
fn with_pages<R>(a: &mut VectorcraftApp, f: impl FnOnce(&[PageSpec<'_>]) -> R) -> R {
    let mut w = a.prefs.take().expect("Preferences is open");
    let r = f(&model::Live { app: &mut *a, w: &mut w }.pages());
    a.prefs = Some(w);
    r
}

/// The visible row of `key`: whether it is enabled and its help.
fn row_state(a: &mut VectorcraftApp, key: &str) -> Option<(bool, Option<String>)> {
    let tail = format!(".{key}");
    with_pages(a, |pages| {
        pages
            .iter()
            .flat_map(|p| &p.groups)
            .flat_map(|g| &g.rows)
            .find(|r| r.visible && (r.key == key || r.key.ends_with(&tail)))
            .map(|r| (r.enabled, r.help.map(str::to_string)))
    })
}

/// Two values equal, numbers by value so `4` and `4.0` agree.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

fn field(a: &VectorcraftApp, key: &str) -> Value {
    fields(a).and_then(|f| f.get(key).cloned()).unwrap_or(Value::Null)
}

#[test]
fn transparency_grid_preferences_preview_uses_the_draft_colors() {
    let mut a = app();
    let initial = a.session.prefs.to_json();
    open(&mut a, Some("Guides & Grid"));
    assert!(row_state(&mut a, "transparencyGridPreview").is_some());
    set_field(&mut a, "transparencyGridSize", json!("large")).unwrap();
    set_field(&mut a, "transparencyGridColor1", json!("#123456")).unwrap();
    set_field(&mut a, "transparencyGridColor2", json!("#abcdef")).unwrap();

    let ctx = a.ui_ctx.clone().expect("a window context");
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0))), ..Default::default() };
    let mut out = crate::testing::part_frame_uploads(&mut a, &ctx, raw, |a, ui| {
        let mut w = a.prefs.take().expect("Preferences is open");
        model::Live { app: a, w: &mut w }.custom_row(ui, "transparencyGridPreview");
        a.prefs = Some(w);
    });
    let first = egui::Color32::from_rgb(0x12, 0x34, 0x56);
    let second = egui::Color32::from_rgb(0xab, 0xcd, 0xef);
    let painted = out.textures_delta.set.values().flatten().any(|delta| {
        let egui::ImageData::Color(img) = &delta.image;
        img.size == [2, 2] && img.pixels == [first, second, second, first]
    });
    out.textures_delta.clear();
    assert!(painted, "the preview paints both draft colors while the override is off");
    cancel(&mut a);
    assert_eq!(a.session.prefs.to_json(), initial);

    open(&mut a, Some("Guides & Grid"));
    set_field(&mut a, "transparencyGridOverride", json!(true)).unwrap();
    set_field(&mut a, "transparencyGridSize", json!("small")).unwrap();
    set_field(&mut a, "transparencyGridColor1", json!("#1e1e1e")).unwrap();
    set_field(&mut a, "transparencyGridColor2", json!("#1e1e1e")).unwrap();
    confirm(&mut a).unwrap();
    let prefs = a.session.prefs.to_json();
    assert_eq!(prefs["transparencyGridOverride"], json!(true));
    assert_eq!(prefs["transparencyGridSize"], json!("small"));
    assert_eq!(prefs["transparencyGridColor1"], json!("#1e1e1e"));
    assert_eq!(prefs["transparencyGridColor2"], json!("#1e1e1e"));
}

/// Reset Preferences with the grid already at its default leaves an open document the grid it was saved with. A new
/// size typed in the window replaces it.
#[test]
fn a_reset_that_keeps_the_grid_size_keeps_a_documents_own_grid() {
    let mut a = app();
    let default = a.session.prefs.grid();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    a.run("prefs.set", json!({"values": {"gridlineEvery": 18, "gridSubdivisions": 3}})).unwrap();
    let native = vectorcraft_format::save(&a.session.active().unwrap().doc, false);
    a.run("prefs.set", json!({"values": {"gridlineEvery": default.spacing, "gridSubdivisions": default.subdivisions}})).unwrap();
    a.run("document.open", json!({"name": "own.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&native)})).unwrap();
    let grid = |a: &VectorcraftApp| {
        let grid = &a.session.active().unwrap().doc.grid;
        (grid.spacing, grid.subdivisions)
    };
    open(&mut a, Some("Guides & Grid"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    confirm(&mut a).unwrap();
    assert_eq!(grid(&a), (18.0, 3));
    open(&mut a, Some("Guides & Grid"));
    set_field(&mut a, "gridlineEvery", json!(50)).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(grid(&a), (50.0, default.subdivisions));
}

#[test]
fn applying_a_reset_allows_a_later_explicit_document_units_edit() {
    use craft::ui::patterns::preferences::PreferencesDraft as _;
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    a.run("document.setUnits", json!({"units": "Inches"})).unwrap();
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    let mut window = a.prefs.take().unwrap();
    model::Live { app: &mut a, w: &mut window }.apply().unwrap();
    a.prefs = Some(window);
    assert_eq!(a.session.active().unwrap().doc.units, vectorcraft_doc::Unit::Inches);
    set_field(&mut a, "unitsGeneral", json!("points")).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.active().unwrap().doc.units, vectorcraft_doc::Unit::Points);
}

#[test]
fn an_external_reset_keeps_rows_edited_in_preferences() {
    let mut a = app();
    open(&mut a, Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
    let smart = !a.ui.view.smart_guides;
    set_field(&mut a, "__smartGuides", json!(smart)).unwrap();
    a.run("prefs.reset", json!({})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, 9.0);
    assert_eq!(a.ui.view.smart_guides, smart);
}

/// A command that turns a preference on or off changes its row in an open Preferences window. A row edited in the window
/// keeps the edit, and OK saves it.
#[test]
fn a_toggle_command_changes_its_row_in_the_open_window() {
    for (id, key) in [
        ("ui.gradient.contourType", "showContourGradient"),
        ("ui.align.outsideEdgeButtons", "alignOutsideEdges"),
        ("ui.align.pushTogetherButtons", "alignPushTogether"),
        ("type.eastAsianOptions", "showEastAsianOptions"),
        ("type.indicOptions", "showIndicOptions"),
        ("view.preciseCursors", "usePreciseCursors"),
        ("view.boundingBoxStaysSquare", "boundingBoxStaysSquare"),
        ("file.saveToFileAutomatically", "saveToFileAutomatically"),
    ] {
        let mut a = app();
        open(&mut a, None);
        assert_eq!(field(&a, key), json!(false), "{id}: off by default");
        for on in [true, false] {
            assert_eq!(a.run(id, json!({})), Ok(json!(on)), "{id}");
            assert_eq!(field(&a, key), json!(on), "{id}: the open window shows the new value");
            assert_eq!(a.ui.engine_prefs[key], json!(on), "{id}: saved with the UI state");
        }
        set_field(&mut a, key, json!(true)).unwrap();
        for on in [true, false] {
            assert_eq!(a.run(id, json!({})), Ok(json!(on)), "{id}");
            assert_eq!(field(&a, key), json!(true), "{id}: the edited row keeps its value");
        }
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(true), "{id}: OK saves the edit");
    }
}

/// A switch outside the window that sets a preference: the open window shows the value and does not write it back, and a
/// row changed in the window keeps its change.
#[test]
fn an_open_window_shows_a_switch_set_outside_it() {
    let mut a = app();
    open(&mut a, Some("General"));
    save_switch(&mut a, "interpolateControlPoints", true).unwrap();
    assert!(a.take_prefs_changed(), "the host is asked to save it");
    assert_eq!(a.ui.engine_prefs["interpolateControlPoints"], json!(true), "with the preferences it saves");
    assert_eq!(field(&a, "interpolateControlPoints"), json!(true), "the row shows it");
    assert!(!a.prefs.as_ref().unwrap().edited("interpolateControlPoints"), "OK has nothing to write");

    set_field(&mut a, "interpolateControlPoints", json!(false)).unwrap();
    save_switch(&mut a, "interpolateControlPoints", true).unwrap();
    assert_eq!(field(&a, "interpolateControlPoints"), json!(false), "the row changed in the window stays");
    confirm(&mut a).unwrap();
    assert!(!a.session.prefs.interpolate_control_points);
}

/// A Point Options command asks the host to save its preference, and the open window shows the new value without writing
/// it back.
#[test]
fn an_open_window_shows_a_point_option_turned_on_outside_it() {
    let mut a = app();
    open(&mut a, Some("Selection & Anchor Display"));
    a.take_prefs_changed();
    a.run("pointOptions.doubleClickAddsAnchors", json!({})).unwrap();
    assert!(a.take_prefs_changed(), "the host is asked to save it");
    assert_eq!(field(&a, "doubleClickAddsAnchorPoints"), json!(true), "the row shows it");
    assert!(!a.prefs.as_ref().unwrap().edited("doubleClickAddsAnchorPoints"), "OK has nothing to write");
}

#[test]
fn an_external_editor_reset_requests_a_settings_save() {
    let mut a = app();
    a.ui.original_editor = serde_json::from_value(json!({"path": "editor"})).unwrap();
    a.prefs_changed = false;
    a.session.execute("prefs.reset", &json!({"category": "File Handling"})).unwrap();
    a.prefs_changed = false;
    apply_prefs_resets(&mut a);
    assert!(a.prefs_changed);
}

#[test]
fn apply_refreshes_untouched_rows_from_current_preferences() {
    use craft::ui::patterns::preferences::PreferencesDraft as _;
    let mut a = app();
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    open(&mut a, Some("General"));
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 9})).unwrap();
    set_field(&mut a, "constrainAngle", json!(30)).unwrap();
    let mut w = a.prefs.take().unwrap();
    model::Live { app: &mut a, w: &mut w }.apply().unwrap();
    assert_eq!(w.draft.get::<Value>("keyboardIncrement"), Some(json!(9.0)));
    assert_eq!(w.opened.get::<Value>("keyboardIncrement"), Some(json!(9.0)));
    assert_eq!(w.source.get::<Value>("keyboardIncrement"), Some(json!(9.0)));
    assert!(!w.edited("keyboardIncrement"));
}

/// One row per kind is saved by OK: the model's value conversion reaches `prefs.set` for each.
#[test]
fn ok_saves_every_row_kind() {
    // The hyphenation exceptions are the whole process's: other tests lay out type through them.
    if !crate::testing::in_own_process("prefs_dialog::tests::ok_saves_every_row_kind") {
        return;
    }
    let rows = [
        ("marqueeSelection", json!("directional")),
        ("typedLists", json!(false)),
        ("recentFontsCount", json!(8)),
        ("constrainAngle", json!(30.0)),
        ("keyboardIncrement", json!(4)),
        ("hyphenationExceptions", json!("typography, hap-pen")),
        ("guideColor", json!("#ff0000")),
    ];
    let mut a = app();
    open(&mut a, None);
    for (key, value) in &rows {
        set_field(&mut a, key, value.clone()).unwrap();
    }
    confirm(&mut a).unwrap();
    assert!(!is_open(&a));
    let saved = a.session.prefs.to_json();
    for (key, value) in &rows {
        let kept = &saved[*key];
        let ok = kept.as_str().zip(value.as_str()).map_or_else(|| same(kept, value), |(x, y)| x.eq_ignore_ascii_case(y));
        assert!(ok, "{key}: saved {kept} for {value}");
    }
    assert_eq!(a.ui.engine_prefs, saved, "saved with the UI state");
    assert_eq!(vectorcraft_text::hyphenation_exceptions(), "typography, hap-pen");
    assert!(vectorcraft_text::hyphen::hyphen_points("typography").is_empty());
    assert_eq!(vectorcraft_text::hyphen::hyphen_points("happen"), vec![3]);
}

/// User Interface › Canvas Color (#663): White and the three greys are the pasteboard; Match User
/// Interface Brightness leaves the theme's own.
#[test]
fn canvas_color_choices_paint_the_pasteboard() {
    for (key, want) in [
        ("white", Some(egui::Color32::WHITE)),
        ("lightGray", Some(egui::Color32::from_gray(0xc8))),
        ("mediumGray", Some(egui::Color32::from_gray(0x96))),
        ("darkGray", Some(egui::Color32::from_gray(0x5a))),
        ("matchUi", None),
    ] {
        let mut a = app();
        open(&mut a, None);
        set_field(&mut a, "canvasColor", json!(key)).unwrap();
        confirm(&mut a).unwrap();
        assert_eq!(canvas_color(&a.session.prefs.canvas_color), want, "{key}");
    }
    assert!(app().run("prefs.set", json!({"key": "canvasColor", "value": "pink"})).is_err());
}

#[test]
fn artboard_shadows_are_on_for_old_preferences_and_the_dialog_persists_off() {
    let mut a = app();
    a.session.prefs = serde_json::from_value(json!({"canvasColor": "darkGray"})).unwrap();
    open(&mut a, Some("User Interface"));
    assert_eq!(field(&a, "showArtboardShadows"), json!(true));
    set_field(&mut a, "showArtboardShadows", json!(false)).unwrap();
    confirm(&mut a).unwrap();
    let saved = serde_json::to_value(&a.session.prefs).unwrap();
    let mut reopened = app();
    reopened.session.prefs = serde_json::from_value(saved).unwrap();
    open(&mut reopened, Some("User Interface"));
    assert_eq!(field(&reopened, "showArtboardShadows"), json!(false));
    assert_eq!(field(&reopened, "canvasColor"), json!("darkGray"));
}

/// #4837: the saved Color Scheme, Accent and Canvas Color are the ones the first frame shows, not
/// the defaults the first UI pass installs.
#[test]
fn saved_scheme_accent_and_canvas_color_show_from_the_first_frame() {
    let mut app = app();
    for (key, value) in [("uiColorScheme", "modern"), ("uiAccent", "pink"), ("canvasColor", "white")] {
        app.run("prefs.set", json!({"key": key, "value": value})).unwrap();
    }
    let ctx = crate::testing::ui_context();
    for _ in 0..2 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.tick(ui.ctx()));
        out.textures_delta.clear();
        let shown = crate::theme::root_theme(&app.session.prefs);
        assert_ne!(shown.0, crate::theme::root_theme(&Prefs::default()).0, "the saved scheme");
        // Modern seeds the theme with the saved accent; its default accent, Coral, is in its theme files.
        let coral = Prefs { ui_color_scheme: "modern".into(), ui_brightness: app.session.prefs.ui_brightness.clone(), ..Prefs::default() };
        let modern = crate::theme::root_theme(&coral);
        assert!(shown.0 == modern.0 && shown.2.is_some() && shown.2 != modern.2, "the saved accent");
        assert_eq!(canvas_color(&app.session.prefs.canvas_color), Some(egui::Color32::WHITE));
    }
}

#[test]
fn interface_contrast_updates_focus_tokens_and_round_trips_through_preferences() {
    use craft::theme::{ColorToken, Contrast, contrast_ratio, non_text_contrast_min};
    use craft::ui::runtime::env::Env;

    let mut a = app();
    a.ui.engine_prefs = json!({"uiBrightness": "mediumDark", "uiColorScheme": "modern", "uiAccent": "blue", "canvasColor": "darkGray"});
    restore(&mut a);
    let ctx = a.ui_ctx.clone().expect("a window context");
    let chrome = |a: &mut VectorcraftApp| {
        let mut seen = None;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 768.0))),
            focused: true,
            ..Default::default()
        };
        crate::testing::part_frame(a, &ctx, raw, |a, ui| {
            a.tick(ui.ctx());
            a.ui(ui);
            let env = Env::of(ui);
            let tokens = env.tokens.tokens();
            let ratio = contrast_ratio(tokens.color(ColorToken::LineFocus), tokens.color(ColorToken::SurfacePanel));
            seen = Some((env.tokens.key(), ratio));
        });
        seen.expect("the app frame's tokens")
    };
    let standard = chrome(&mut a);
    let appearance = crate::theme::root_theme(&a.session.prefs);

    open(&mut a, Some("User Interface"));
    assert_eq!(field(&a, "uiContrast"), json!("standard"));
    assert!(row_state(&mut a, "uiContrast").expect("visible Contrast control").0);
    set_field(&mut a, "uiContrast", json!("high")).unwrap();
    assert_eq!(field(&a, "uiContrast"), json!("high"));
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.ui_contrast, "high");
    let (high_key, focus_ratio) = chrome(&mut a);
    assert_ne!(high_key, standard.0);
    assert!(focus_ratio >= non_text_contrast_min(Contrast::High), "focus on the panel: {focus_ratio}:1");
    assert_eq!(crate::theme::root_theme(&a.session.prefs), appearance);
    assert_eq!(a.session.prefs.canvas_color, "darkGray");

    snapshot(&mut a);
    let mut reopened = app();
    reopened.ui.engine_prefs = a.ui.engine_prefs.clone();
    restore(&mut reopened);
    open(&mut reopened, Some("User Interface"));
    assert_eq!(field(&reopened, "uiContrast"), json!("high"));
    assert_eq!(crate::theme::root_theme(&reopened.session.prefs), appearance);

    open(&mut a, Some("User Interface"));
    set_field(&mut a, "uiContrast", json!("standard")).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.ui_contrast, "standard");
    assert_eq!(chrome(&mut a), standard);
}

#[test]
fn high_interface_contrast_keeps_the_paper_and_artboard_export() {
    let _proof = crate::testing::DefaultProofView::new();
    let mut a = app();
    a.run("file.new", json!({"width": 80, "height": 40})).unwrap();
    a.run("document.setup", json!({"gridColors": ["#cc6633", "#ffffff"], "simulatePaper": true})).unwrap();
    for (x, color) in [(8, "#f04050"), (48, "#3060e0")] {
        let node = a.run("shape.rectangle", json!({"x": x, "y": 8, "width": 24, "height": 24})).unwrap();
        a.run("paint.setFill", json!({"ids": [node["id"]], "color": color})).unwrap();
    }
    let export = |a: &mut VectorcraftApp| {
        let png = a.run("document.export", json!({"format": "png", "useArtboards": true})).unwrap();
        let bytes = vectorcraft_format::base64_decode(png["dataBase64"].as_str().unwrap()).unwrap();
        image::load_from_memory(&bytes).unwrap().to_rgba8()
    };
    let paper = a.session.active().unwrap().doc.setup.paper();
    let before = export(&mut a);
    assert_eq!(before.dimensions(), (80, 40));
    assert_ne!(before.get_pixel(20, 20), before.get_pixel(60, 20));
    assert_ne!(before.get_pixel(20, 20), before.get_pixel(2, 2));
    assert_ne!(before.get_pixel(60, 20), before.get_pixel(2, 2));

    open(&mut a, Some("User Interface"));
    set_field(&mut a, "uiContrast", json!("high")).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.ui_contrast, "high");
    assert!(a.session.active().unwrap().doc.setup.simulate_paper);
    assert_eq!(a.session.active().unwrap().doc.setup.paper(), paper);
    assert_eq!(export(&mut a), before);
}

/// The built row of `key` on any page.
fn built_row<R>(a: &mut VectorcraftApp, key: &str, f: impl FnOnce(&craft::ui::patterns::preferences::RowSpec<'_>) -> R) -> R {
    with_pages(a, |pages| {
        let row = pages.iter().flat_map(|p| &p.groups).flat_map(|g| &g.rows).find(|r| r.key == key);
        f(row.unwrap_or_else(|| panic!("no row `{key}`")))
    })
}

/// Sets the row `key` to `value` as its control does.
fn set_in_window(a: &mut VectorcraftApp, key: &str, value: craft::ui::patterns::preferences::PrefValue) {
    let mut w = a.prefs.take().expect("Preferences is open");
    model::Live { app: &mut *a, w: &mut w }.set(key, value);
    a.prefs = Some(w);
}

/// Each number row shows the decimals its setting needs, with its own step and unit. A value saved with more decimals
/// than its field shows is kept exactly when the field takes and loses the keyboard focus and Apply runs. A value out
/// of range from `ui.dialog.set`, `prefs.set` or `prefs.import` changes nothing, with another edit pending too.
#[test]
fn number_rows_show_their_own_decimals_and_keep_untouched_values() {
    use craft::ui::patterns::preferences::RowKind;
    use craft::ui::runtime::env::UnitKind;
    use vectorcraft_engine::cmd::prefscmds::PrefKind;
    let listed: Vec<&str> = controls::numbers().collect();
    for s in PREF_SPECS.iter().filter(|s| matches!(s.kind, PrefKind::Num { .. }) && s.key != "uiScaling") {
        assert!(listed.contains(&s.key), "`{}` has its decimals", s.key);
    }
    let mut a = app();
    a.run("prefs.set", json!({"values": {"selectionTolerance": 3.13579, "snapToPointTolerance": 2.74681, "keyHoldDelay": 0.333}})).unwrap();
    let saved = a.session.prefs.to_json();
    open(&mut a, Some("General"));
    let delay = built_row(&mut a, "keyHoldDelay", |r| match &r.kind {
        RowKind::Float { decimals, unit, .. } => (*decimals, *unit, r.step),
        _ => panic!("Hold Shortcut Delay is a number field"),
    });
    assert_eq!(delay, (2, Some(UnitKind::Seconds), Some(0.05)));
    let interval = built_row(&mut a, "autosaveInterval", |r| match &r.kind {
        RowKind::Int { unit, .. } => *unit,
        _ => panic!("Save Every is an integer field"),
    });
    assert_eq!(interval, Some(UnitKind::Minutes));
    set_field(&mut a, "__category", json!("Selection & Anchor Display")).unwrap();

    let mut p = crate::tests::panel_harness::Panel::new(a, show);
    // The digits each field shows, whatever decimal mark the locale writes.
    let digits = |p: &crate::tests::panel_harness::Panel, name: &str| -> String {
        p.value(name).unwrap_or_default().trim_end_matches(" px").chars().filter(char::is_ascii_digit).collect()
    };
    assert_eq!(digits(&p, "Tolerance"), "31");
    assert_eq!(digits(&p, "Snap to Point"), "27");
    p.click("Tolerance");
    p.key(egui::Key::Tab, egui::Modifiers::NONE);
    p.key(egui::Key::Tab, egui::Modifiers::NONE);
    p.frame();
    let mut a = p.app();
    apply(&mut a).unwrap();
    assert_eq!(a.session.prefs.to_json(), saved, "focus alone changes no value");

    set_field(&mut a, "keyHoldDelay", json!(0.25)).unwrap();
    set_field(&mut a, "selectionTolerance", json!(42.0)).unwrap();
    assert!(confirm(&mut a).is_err());
    assert!(is_open(&a));
    assert_eq!(a.session.prefs.to_json(), saved, "a refused value leaves the other edit unapplied");
    assert!(a.run("prefs.set", json!({"values": {"keyHoldDelay": 0.25, "selectionTolerance": 42.0}})).is_err());
    let file = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"keyHoldDelay": 0.25, "selectionTolerance": 42.0}});
    assert!(a.run("prefs.import", json!({"data": file.to_string()})).is_err());
    assert_eq!(a.session.prefs.to_json(), saved);
}

/// Render Threads, Automatic Render Threads and the field under it, as the window builds them.
fn threads_rows(a: &mut VectorcraftApp) -> (bool, bool, i64) {
    use craft::ui::patterns::preferences::RowKind;
    let auto = built_row(a, controls::AUTO_THREADS_KEY, |r| match r.kind {
        RowKind::Bool(on) => on,
        _ => panic!("Automatic Render Threads is a check box"),
    });
    let (enabled, value) = built_row(a, "renderThreads", |r| match r.kind {
        RowKind::Int { value, ref range, .. } => {
            let max = if auto { controls::MAX_THREADS.max(value) } else { controls::MAX_THREADS };
            assert_eq!(range, &(0..=max));
            (r.enabled, value)
        }
        _ => panic!("Render Threads is an integer field"),
    });
    (auto, enabled, value)
}

/// Performance › Automatic Render Threads is on for -1 and dims the field, which shows the count it gives; off, the
/// field edits 0 to 64. Saved -1, 0 and 64 open and apply untouched as they were; turning the box off gives the field
/// that count and on again -1; a value out of range is refused on every path.
#[test]
fn automatic_render_threads_is_a_box_over_the_threads_field() {
    use craft::ui::patterns::preferences::PrefValue;
    assert_eq!(spec("renderThreads").map(|s| s.label), Some("Render Threads"));
    for saved in [-1, 0, 64, 96] {
        let mut a = app();
        // Set in the session only: `prefs.set` would change the renderers' count for the whole process.
        a.session.prefs.render_threads = saved;
        let before = a.session.prefs.to_json();
        open(&mut a, Some("Performance"));
        let shown = if saved < 0 { i64::from(vectorcraft_render::automatic_default_threads()) } else { i64::from(saved) };
        assert_eq!(threads_rows(&mut a), (saved < 0, saved >= 0, shown), "{saved}");
        apply(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json(), before, "{saved}: Apply without an edit keeps it");
        assert!(!a.prefs_changed, "{saved}: nothing to save");
        cancel(&mut a);
    }
    let mut a = app();
    let before = a.session.prefs.to_json();
    open(&mut a, Some("Performance"));
    let in_use = i64::from(vectorcraft_render::automatic_default_threads());
    let cached = controls::MAX_THREADS + 1;
    a.prefs.as_mut().unwrap().automatic_threads = cached;
    assert_eq!(threads_rows(&mut a), (true, false, cached));
    let manual = in_use.min(controls::MAX_THREADS);
    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(false));
    assert!(same(&field(&a, "renderThreads"), &json!(manual)));
    assert_eq!(threads_rows(&mut a), (false, true, manual));
    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(true));
    assert!(same(&field(&a, "renderThreads"), &json!(-1)));
    // A count the dimmed field commits in the pass that turned the box on leaves the box on.
    set_in_window(&mut a, "renderThreads", PrefValue::Int(8));
    assert!(same(&field(&a, "renderThreads"), &json!(-1)));
    apply(&mut a).unwrap();
    assert_eq!(a.session.prefs.to_json(), before, "Apply after toggling Automatic off and back on keeps the preferences");
    assert!(!a.prefs_changed, "nothing to save after toggling Automatic off and back on");
    // `ui.dialog.set` sets a count, written as a whole number or not.
    set_field(&mut a, "renderThreads", json!(8.0)).unwrap();
    assert_eq!(threads_rows(&mut a), (false, true, 8));
    reset_section(&mut a, "Performance");
    assert_eq!(threads_rows(&mut a), (true, false, in_use), "Reset Section turns Automatic back on");

    set_field(&mut a, "renderThreads", json!(65)).unwrap();
    assert!(confirm(&mut a).is_err());
    assert_eq!(a.session.prefs.render_threads, -1);
    assert!(a.run("prefs.set", json!({"key": "renderThreads", "value": -2})).is_err());
    let file = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"renderThreads": 65}});
    assert!(a.run("prefs.import", json!({"data": file.to_string()})).is_err());
    assert_eq!(a.session.prefs.render_threads, -1);
}

/// Turning Automatic Render Threads off and on again leaves a count a command set while the window is open.
#[test]
fn automatic_render_threads_round_trip_preserves_a_command_change() {
    use craft::ui::patterns::preferences::PrefValue;
    let mut a = app();
    open(&mut a, Some("Performance"));
    // The automatic count as an explicit value: the process-wide count other tests read stays the same.
    let threads = vectorcraft_render::default_threads().min(64);
    a.run("prefs.set", json!({"key": "renderThreads", "value": threads})).unwrap();
    assert_eq!(a.session.prefs.render_threads, i32::from(threads));
    assert!(same(&field(&a, "renderThreads"), &json!(-1)));

    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(false));
    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(true));
    let applied = apply(&mut a);
    vectorcraft_render::set_default_threads(None);

    applied.unwrap();
    assert_eq!(a.session.prefs.render_threads, i32::from(threads));
}

/// Turning Automatic Render Threads off and on again leaves a count a command set after it was turned off.
#[test]
fn automatic_render_threads_round_trip_keeps_a_command_change_made_after_turning_it_off() {
    use craft::ui::patterns::preferences::PrefValue;
    let mut a = app();
    // `command.batch` runs with a document open.
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    open(&mut a, Some("Performance"));
    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(false));

    // One batch: the window reads the reset after the count is set, so it reads 8.
    let batch = a.run(
        "command.batch",
        json!({"commands": [
            {"command": "prefs.reset", "params": {"category": "Performance"}},
            {"command": "prefs.set", "params": {"key": "renderThreads", "value": 8}},
        ]}),
    );
    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(true));
    let edited = a.prefs.as_ref().map(|w| w.edited("renderThreads"));
    let applied = apply(&mut a);
    vectorcraft_render::set_default_threads(None);

    batch.unwrap();
    applied.unwrap();
    assert_eq!(a.session.prefs.render_threads, 8);
    assert_eq!(edited, Some(false));
}

/// Turning Automatic Render Threads off and on again after Reset Section still writes the reset on Apply.
#[test]
fn automatic_render_threads_round_trip_preserves_a_section_reset() {
    use craft::ui::patterns::preferences::PrefValue;
    let mut a = app();
    open(&mut a, Some("Performance"));
    let threads = vectorcraft_render::default_threads().min(64);
    a.run("prefs.set", json!({"key": "renderThreads", "value": threads})).unwrap();
    reset_section(&mut a, "Performance");

    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(false));
    set_in_window(&mut a, controls::AUTO_THREADS_KEY, PrefValue::Bool(true));
    let applied = apply(&mut a);
    vectorcraft_render::set_default_threads(None);

    applied.unwrap();
    assert_eq!(a.session.prefs.render_threads, -1);
}

/// The short choices listed for segments show as segments while their labels fit beside each other, a wide character
/// counting twice; the others stay drop-downs.
#[test]
fn short_choices_show_as_segments_where_their_labels_fit() {
    use craft::ui::patterns::preferences::RowKind;
    let mut a = app();
    open(&mut a, None);
    for key in controls::segmented_keys() {
        assert_eq!(built_row(&mut a, key, |r| (matches!(r.kind, RowKind::Choice { .. }), r.pills)), (true, Some(true)), "{key}");
    }
    for key in ["pasteTextFormatting", "uiBrightness", "updateLinks"] {
        assert_eq!(built_row(&mut a, key, |r| r.pills), None, "{key}");
    }
    assert!(controls::segmented("uiColorScheme", ["Modern", "Classic"]));
    assert!(!controls::segmented("uiColorScheme", ["Modernes Farbschema", "Klassisch"]), "too wide");
    assert!(controls::segmented("fontPreviewSize", ["小", "中", "大"]));
    assert!(!controls::segmented("fontPreviewSize", ["小さいサイズ", "中くらい", "大きい"]), "a wide character counts twice");
    assert!(!controls::segmented("uiBrightness", ["Dark", "Light"]), "not listed");
}

/// Accent Color shows each accent's swatch in the color panels at the window's Brightness draw.
#[test]
fn accent_color_shows_each_accents_swatch() {
    use craft::ui::patterns::preferences::RowKind;
    let mut a = app();
    open(&mut a, Some("User Interface"));
    for (brightness, dark) in [("light", false), ("dark", true)] {
        set_field(&mut a, "uiBrightness", json!(brightness)).unwrap();
        let colors = built_row(&mut a, "uiAccent", |r| match &r.kind {
            RowKind::Choice { colors, options, .. } => {
                let ids: Vec<&str> = options.iter().filter_map(|o| o.value().copied()).collect();
                assert_eq!(colors.iter().map(|c| c.0).collect::<Vec<_>>(), ids, "a swatch per option");
                colors.iter().map(|(id, color)| (id.to_string(), *color)).collect::<Vec<_>>()
            }
            _ => panic!("Accent Color is a choice"),
        });
        let want: Vec<_> = controls::accent_colors(dark).into_iter().map(|(id, color)| (id.to_string(), color)).collect();
        assert_eq!(colors, want, "{brightness}");
    }
    assert_ne!(controls::accent_colors(true), controls::accent_colors(false));
}

/// Labels are in title case, and a label that names a modifier key names Command or Option on a Mac and Ctrl or Alt
/// elsewhere.
/// Hyphenation › Exceptions says how to list the words.
#[test]
fn labels_are_title_case_and_name_the_platforms_modifier_key() {
    const SMALL: [&str; 14] = ["a", "an", "and", "as", "at", "by", "for", "in", "of", "on", "or", "the", "to", "with"];
    let keys = [
        "ctrlClickSelectsBehind",
        "keepDrawingToolDuringSelectionHold",
        "ctrlWheelScrollsSideways",
        "cmdDragScalesHandles",
        "cmdRulerDragArtboardGuides",
    ];
    let mut labels: Vec<&str> = PREF_SPECS.iter().map(|s| s.label).chain(UI_FIELDS.iter().map(|f| f.2)).collect();
    labels.push(controls::AUTO_THREADS_LABEL);
    for mac in [true, false] {
        for key in keys {
            let label = controls::modifier_label(key, mac).expect("a label");
            assert_eq!((label.contains("Command"), label.contains("Ctrl"), label.contains("Cmd")), (mac, !mac, false), "{label}");
            labels.push(label);
        }
        let label = controls::modifier_label("altDragKeepsCopy", mac).expect("a label");
        assert_eq!((label.contains("Option"), label.contains("Alt")), (mac, !mac), "{label}");
        labels.push(label);
    }
    let bad: Vec<&str> = labels
        .iter()
        .copied()
        .filter(|label| {
            // "Plug-ins" is spelled as the Plug-ins & Scratch Disks page names it.
            label.replace("Plug-ins", "Plugins").split([' ', '-']).enumerate().any(|(i, word)| {
                let word = word.trim_start_matches(|c: char| !c.is_alphanumeric());
                word.starts_with(char::is_lowercase) && (i == 0 || !SMALL.contains(&word))
            })
        })
        .collect();
    assert!(bad.is_empty(), "not in title case: {bad:?}");

    let mut a = app();
    open(&mut a, None);
    let mac = crate::keymap::platform().is_mac();
    for key in keys.into_iter().chain(["altDragKeepsCopy"]) {
        assert_eq!(built_row(&mut a, key, |r| r.label.to_string()), controls::modifier_label(key, mac).unwrap_or_default(), "{key}");
    }
    let help = built_row(&mut a, "hyphenationExceptions", |r| r.help.map(str::to_string)).unwrap_or_default();
    assert!(help.starts_with("Separate the words with commas."), "{help}");
}

#[test]
fn dialog_ok_applies_prefs_and_ui_fields() {
    let mut a = app();
    open(&mut a, Some("general"));
    assert_eq!(page(&a), Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(4)).unwrap();
    set_field(&mut a, "uiBrightness", json!("light")).unwrap();
    set_field(&mut a, "__smartGuides", json!(false)).unwrap();
    confirm(&mut a).unwrap();
    assert!(!is_open(&a));
    assert_eq!(a.session.prefs.keyboard_increment, 4.0);
    assert_eq!(a.session.prefs.ui_brightness, "light");
    assert!(!a.ui.view.smart_guides);
    assert_eq!(a.ui.engine_prefs["keyboardIncrement"], json!(4.0));
}

#[test]
fn dialog_ok_with_invalid_value_keeps_dialog_and_prefs() {
    let mut a = app();
    open(&mut a, None);
    set_field(&mut a, "anchorSize", json!(42)).unwrap();
    assert!(confirm(&mut a).is_err());
    assert!(is_open(&a));
    assert_eq!(a.session.prefs, Prefs::default());
}

/// Guides & Grid › Lock Guides by Default: applied by OK, saved with the UI state and read back as
/// locked guides. A file without the key leaves guides unlocked.
#[test]
fn lock_guides_by_default_shows_applies_and_restores() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    open(&mut a, Some("Guides & Grid"));
    assert_eq!(field(&a, "lockGuidesByDefault"), json!(false));
    set_field(&mut a, "lockGuidesByDefault", json!(true)).unwrap();
    confirm(&mut a).unwrap();
    assert!(a.session.guides_locked());
    assert_eq!(crate::menus::dynamic_label(&a, "view.guides.lock", ""), "Unlock Guides");
    assert_eq!(a.ui.engine_prefs["lockGuidesByDefault"], json!(true));

    let saved = serde_json::to_vec(&a.ui).unwrap();
    let mut b = app();
    assert!(!b.session.guides_locked());
    b.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
    restore(&mut b);
    assert!(b.session.guides_locked());

    let mut older = app();
    older.ui.engine_prefs = json!({"gridlineEvery": 50});
    restore(&mut older);
    assert!(!older.session.guides_locked());
}

/// OK with the option unchanged keeps the lock from the View menu. OK after turning the option
/// off unlocks guides.
#[test]
fn preferences_ok_changes_the_guide_lock_only_with_the_option() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    a.run("view.guides.lock", json!({"locked": true})).unwrap();
    open(&mut a, Some("Guides & Grid"));
    confirm(&mut a).unwrap();
    assert!(a.session.guides_locked(), "the option did not change");
    a.run("view.guides.lock", json!({"locked": false})).unwrap();
    a.run("prefs.set", json!({"key": "lockGuidesByDefault", "value": true})).unwrap();
    assert!(a.session.guides_locked());
    open(&mut a, Some("Guides & Grid"));
    set_field(&mut a, "lockGuidesByDefault", Prefs::default().to_json()["lockGuidesByDefault"].clone()).unwrap();
    confirm(&mut a).unwrap();
    assert!(!a.session.guides_locked(), "the option went off");
}

/// Reset Preferences then OK resets the preferences, General included, and leaves the open
/// document's units, with no undo step in the document.
#[test]
fn reset_preferences_then_ok_leaves_the_documents_units() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    a.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 5})).unwrap();
    let undo = a.session.active().unwrap().history.undo.len();
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    assert!(is_open(&a), "Reset leaves Preferences open");
    assert!(same(&field(&a, "keyboardIncrement"), &Prefs::default().to_json()["keyboardIncrement"]), "the draft holds the defaults");
    assert_eq!(field(&a, "unitsGeneral"), json!("points"));
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, Prefs::default().keyboard_increment);
    assert_eq!(a.session.prefs.units_general, Prefs::default().units_general);
    let st = a.session.active().unwrap();
    assert_eq!(st.doc.units, vectorcraft_doc::Unit::Millimeters);
    assert_eq!(st.history.undo.len(), undo, "no undo step");
}

/// After Reset Preferences, choosing a General unit still sets the document's units on OK, Points
/// included once another unit was chosen in between. With no document open, Reset Preferences
/// resets General to its default.
#[test]
fn reset_preferences_keeps_an_edit_of_general_units() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    a.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    set_field(&mut a, "unitsGeneral", json!("inches")).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.active().unwrap().doc.units, vectorcraft_doc::Unit::Inches);
    assert_eq!(a.session.prefs.units_general, "inches");

    a.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    for u in ["inches", "points"] {
        set_field(&mut a, "unitsGeneral", json!(u)).unwrap();
    }
    confirm(&mut a).unwrap();
    assert_eq!(a.session.active().unwrap().doc.units, vectorcraft_doc::Unit::Points);

    let mut b = app();
    b.run("prefs.set", json!({"key": "unitsGeneral", "value": "Millimeters"})).unwrap();
    open(&mut b, Some("General"));
    reset_preferences(&mut b, PromptChoice::Proceed);
    confirm(&mut b).unwrap();
    assert_eq!(b.session.prefs.units_general, Prefs::default().units_general);

    // A document in the default unit, with another unit saved: the row opens showing the default, and the reset
    // still resets the saved unit.
    let mut c = app();
    c.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    c.run("prefs.set", json!({"values": {"unitsGeneral": "inches"}, "documentUnits": false})).unwrap();
    assert_eq!(c.session.active().unwrap().doc.units.key(), Prefs::default().units_general);
    open(&mut c, Some("General"));
    reset_preferences(&mut c, PromptChoice::Proceed);
    confirm(&mut c).unwrap();
    assert_eq!(c.session.prefs.units_general, Prefs::default().units_general, "the saved unit is reset");
    assert_eq!(c.session.active().unwrap().doc.units.key(), Prefs::default().units_general, "the document's units stay");
}

/// A General unit chosen in Preferences still sets the document's units, with one undo step, when another page is
/// reset before Apply or OK.
#[test]
fn a_reset_of_another_page_keeps_a_general_units_edit() {
    use craft::ui::patterns::preferences::PreferencesDraft as _;
    for apply in [true, false] {
        let mut a = app();
        a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        a.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        let undo = a.session.active().unwrap().history.undo.len();
        open(&mut a, Some("Units"));
        set_field(&mut a, "unitsGeneral", json!("inches")).unwrap();
        let mut w = a.prefs.take().expect("Preferences is open");
        let mut m = model::Live { app: &mut a, w: &mut w };
        m.reset_page("Type");
        if apply {
            m.apply().unwrap();
        }
        a.prefs = Some(w);
        if !apply {
            confirm(&mut a).unwrap();
        }
        let st = a.session.active().unwrap();
        assert_eq!(st.doc.units, vectorcraft_doc::Unit::Inches, "apply: {apply}");
        assert_eq!(st.history.undo.len(), undo + 1, "one undo step, apply: {apply}");
        assert_eq!(a.session.prefs.units_general, "inches");
    }
}

/// Reset Preferences returns every UI-only row (Smart Guides, Snap to Grid, Enable Contextual Task Bar) to its
/// default in the draft, the value a new app shows. OK applies them; Cancel keeps the values in use.
#[test]
fn reset_preferences_resets_the_ui_only_rows() {
    let default = ui_rows(&app());
    let changed = (!default.0, !default.1, !default.2);
    let reset_changed = |a: &mut VectorcraftApp| {
        set_ui_rows(a, changed);
        open(a, Some("General"));
        reset_preferences(a, PromptChoice::Proceed);
    };
    let mut a = app();
    reset_changed(&mut a);
    assert_eq!(
        (field(&a, "__smartGuides"), field(&a, "__snapToGrid"), field(&a, "__taskBar")),
        (json!(default.0), json!(default.1), json!(default.2))
    );
    assert_eq!(ui_rows(&a), changed, "nothing applied before OK");
    confirm(&mut a).unwrap();
    assert_eq!(ui_rows(&a), default, "OK applies the defaults");

    let mut b = app();
    reset_changed(&mut b);
    cancel(&mut b);
    assert!(!is_open(&b));
    assert_eq!(ui_rows(&b), changed, "Cancel keeps the values in use");
}

/// A page's own reset also resets the UI-only row of that page, and only that one.
#[test]
fn a_page_reset_resets_the_ui_only_row_of_the_page() {
    let mut a = app();
    let default = ui_rows(&a);
    set_ui_rows(&mut a, (!default.0, !default.1, !default.2));
    // The saved Edit Original choice has no setter outside its module; the UI state's saved form sets it.
    let chosen = json!({"path": "editor"});
    let editor = |a: &VectorcraftApp| serde_json::to_value(&a.ui.original_editor).unwrap_or_default();
    a.ui.original_editor = serde_json::from_value(chosen.clone()).unwrap();
    let reset_page = |a: &mut VectorcraftApp, page: &str| {
        open(a, Some(page));
        let mut w = a.prefs.take().expect("Preferences is open");
        model::Live { app: &mut *a, w: &mut w }.reset_page(page);
        a.prefs = Some(w);
    };
    reset_page(&mut a, "General");
    assert_eq!(field(&a, "__taskBar"), json!(!default.2), "General no longer shows Enable Contextual Task Bar");
    confirm(&mut a).unwrap();
    assert_eq!(editor(&a), chosen, "General keeps the Edit Original choice");
    reset_page(&mut a, "User Interface");
    assert_eq!(field(&a, "__taskBar"), json!(default.2), "User Interface › Panels and Tools: Enable Contextual Task Bar");
    assert_eq!((field(&a, "__smartGuides"), field(&a, "__snapToGrid")), (json!(!default.0), json!(!default.1)), "the other pages' rows");
    confirm(&mut a).unwrap();
    reset_page(&mut a, "File Handling");
    confirm(&mut a).unwrap();
    assert_eq!(editor(&a)["path"], Value::Null, "File Handling resets the Edit Original choice");
}

/// A `prefs.reset` run while Preferences is open shows the reset values in the draft, for the categories it reset,
/// so OK keeps the reset; rows of other categories keep the draft's values.
#[test]
fn prefs_reset_while_preferences_is_open_shows_the_reset_values() {
    let fresh = app();
    let default = ui_rows(&fresh);
    let mut a = app();
    set_ui_rows(&mut a, (!default.0, !default.1, !default.2));
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    open(&mut a, Some("General"));
    a.run("prefs.reset", json!({"category": "General"})).unwrap();
    assert_eq!(field(&a, "__taskBar"), json!(default.2), "the window shows the reset row");
    assert_eq!(field(&a, "__smartGuides"), json!(!default.0), "a row of another category keeps its value");
    confirm(&mut a).unwrap();
    assert_eq!(ui_rows(&a), (!default.0, !default.1, default.2), "OK keeps the reset");
    assert_eq!(a.session.prefs.keyboard_increment, fresh.session.prefs.keyboard_increment, "OK keeps the reset preference");

    // Every category, the preference groups included.
    let group = fresh.session.prefs.to_json()["pixelSnap"].clone();
    let mut changed = group.clone();
    let flag = changed.as_object_mut().and_then(|o| o.values_mut().find(|v| v.is_boolean())).expect("a pixelSnap option is a boolean");
    *flag = json!(!flag.as_bool().unwrap_or_default());
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    a.run("prefs.set", json!({"key": "pixelSnap", "value": changed})).unwrap();
    open(&mut a, Some("General"));
    assert_eq!(field(&a, "pixelSnap"), changed);
    a.run("prefs.reset", json!({})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(ui_rows(&a), default, "every category");
    assert_eq!(a.session.prefs.keyboard_increment, fresh.session.prefs.keyboard_increment);
    assert_eq!(a.session.prefs.to_json()["pixelSnap"], group, "OK keeps the reset group");

    // Run straight on the session, with OK before the next frame.
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 7})).unwrap();
    open(&mut a, Some("General"));
    a.session.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, fresh.session.prefs.keyboard_increment, "OK keeps a reset outside run");
}

/// Reset Preferences and `prefs.reset` give Enable Contextual Task Bar the value the current workspace was saved
/// with, which for a workspace saved with the bar off differs from the default.
#[test]
fn reset_preferences_gives_the_task_bar_the_workspaces_value() {
    let off = crate::workspaces::builtins().into_iter().find(|w| !w.record.task_bar).expect("a workspace saved with the bar off");
    let in_workspace = |a: &mut VectorcraftApp| {
        crate::workspaces::switch(a, off.name).unwrap();
        assert!(!a.ui.task_bar, "{} starts with the bar off", off.name);
        a.ui.task_bar = true;
    };
    let mut a = app();
    in_workspace(&mut a);
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    assert_eq!(field(&a, "__taskBar"), json!(false), "the draft shows the workspace's value");
    confirm(&mut a).unwrap();
    assert!(!a.ui.task_bar, "OK applies the workspace's value");

    let mut b = app();
    in_workspace(&mut b);
    b.run("prefs.reset", json!({"category": "General"})).unwrap();
    assert!(!b.ui.task_bar, "prefs.reset gives the workspace's value");
    let mut c = app();
    assert!(c.ui.task_bar, "the default workspace starts with the bar on");
    c.ui.task_bar = false;
    c.run("prefs.reset", json!({})).unwrap();
    assert!(c.ui.task_bar, "the default workspace's value");
}

/// On a touch screen, OK after Reset Preferences turns Enable Touch Workspace back on: the reset task bar goes to
/// the workspace left, and Touch keeps its own. With Touch entered automatically while Preferences was open,
/// clearing Enable Touch Workspace gives the row to the workspace returned to.
#[test]
fn ok_sets_the_task_bar_in_the_workspace_outside_touch() {
    use crate::workspaces::{TOUCH, is_current, switch, sync_touch_workspace};
    let mut a = app();
    a.touch_screen = true;
    a.run("prefs.set", json!({"key": "touchWorkspace", "value": false})).unwrap();
    switch(&mut a, "Essentials Classic").unwrap();
    a.ui.task_bar = true;
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    assert_eq!(field(&a, "touchWorkspace"), json!(true), "the reset turns it on");
    confirm(&mut a).unwrap();
    assert!(is_current(&a.ui, TOUCH));
    assert!(a.ui.task_bar, "Touch keeps its own task bar");
    assert!(!left_task_bar(&a, "Essentials Classic"), "the workspace left takes the reset value");

    let mut b = app();
    b.run("prefs.set", json!({"key": "touchWorkspace", "value": true})).unwrap();
    switch(&mut b, "Essentials Classic").unwrap();
    open(&mut b, Some("General"));
    b.touch_screen = true;
    sync_touch_workspace(&mut b, true);
    assert!(is_current(&b.ui, TOUCH));
    set_field(&mut b, "touchWorkspace", json!(false)).unwrap();
    confirm(&mut b).unwrap();
    assert!(is_current(&b.ui, "Essentials Classic"));
    assert!(!b.ui.task_bar, "the workspace returned to takes the row");
    assert!(left_task_bar(&b, TOUCH), "Touch keeps its own task bar");
}

/// After an Apply that enters Touch, the task bar row shows Touch's task bar: a later Apply that leaves the row
/// unedited keeps it, and an edit or a reset of the row reaches it. Leaving Touch with the row unedited gives the
/// workspace returned to the value it left with.
#[test]
fn apply_after_entering_touch_keeps_touchs_task_bar() {
    use crate::workspaces::{TOUCH, is_current, switch};
    use craft::ui::patterns::preferences::PreferencesDraft as _;
    let apply = |a: &mut VectorcraftApp| {
        let mut w = a.prefs.take().expect("Preferences is open");
        let r = model::Live { app: &mut *a, w: &mut w }.apply();
        a.prefs = Some(w);
        r.unwrap();
    };
    let mut a = app();
    a.touch_screen = true;
    a.run("prefs.set", json!({"key": "touchWorkspace", "value": false})).unwrap();
    switch(&mut a, "Essentials Classic").unwrap();
    a.ui.task_bar = true;
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    assert_eq!(field(&a, "__taskBar"), json!(false), "the reset row differs from Touch's task bar");
    apply(&mut a);
    assert!(is_current(&a.ui, TOUCH));
    assert!(a.ui.task_bar, "Touch keeps its own task bar");
    set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
    apply(&mut a);
    assert!(is_current(&a.ui, TOUCH));
    assert!(a.ui.task_bar, "an Apply without a task bar edit keeps Touch's task bar");
    assert_eq!(field(&a, "__taskBar"), json!(true), "the row shows Touch's task bar");
    set_field(&mut a, "__taskBar", json!(false)).unwrap();
    apply(&mut a);
    assert!(!a.ui.task_bar, "an edit to the row reaches Touch");

    // Reset Preferences in Touch gives Touch its saved value, the value the row showed before the edit.
    reset_preferences(&mut a, PromptChoice::Proceed);
    apply(&mut a);
    assert!(is_current(&a.ui, TOUCH));
    assert!(a.ui.task_bar, "the reset reaches Touch");

    // Leaving Touch with the row unedited: the workspace returned to keeps the value it left with.
    set_field(&mut a, "touchWorkspace", json!(false)).unwrap();
    apply(&mut a);
    assert!(is_current(&a.ui, "Essentials Classic"));
    assert!(!a.ui.task_bar, "the workspace returned to keeps its reset value");
}

/// A Touch return marker left over from an earlier automatic switch (Window › Workspace does not clear it) does not
/// change where OK puts the task bar: OK enters Touch from the workspace it leaves, so that workspace takes the row
/// and Touch keeps its own.
#[test]
fn ok_sets_the_task_bar_in_the_workspace_left_with_a_stale_touch_marker() {
    use crate::workspaces::{TOUCH, is_current, switch};
    let mut a = app();
    a.touch_screen = true;
    a.run("prefs.set", json!({"key": "touchWorkspace", "value": false})).unwrap();
    a.ui.touch_workspace_restore = Some("Typography".into());
    switch(&mut a, "Essentials Classic").unwrap();
    a.ui.task_bar = true;
    open(&mut a, Some("General"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    confirm(&mut a).unwrap();
    assert!(is_current(&a.ui, TOUCH));
    assert!(a.ui.task_bar, "Touch keeps its own task bar");
    assert!(!left_task_bar(&a, "Essentials Classic"), "the workspace left takes the reset value");
}

/// A `prefs.reset` run straight on the session, outside `VectorcraftApp::run`, resets the UI-only rows in the next
/// frame, and before the next command switches workspaces.
#[test]
fn prefs_reset_outside_run_resets_the_ui_only_rows_in_the_next_frame() {
    let mut a = app();
    let default = ui_rows(&a);
    set_ui_rows(&mut a, (!default.0, !default.1, !default.2));
    a.session.execute("prefs.reset", &json!({})).unwrap();
    let ctx = a.ui_ctx.clone().expect("a window context");
    crate::testing::app_frame(&mut a, &ctx, egui::RawInput::default());
    assert_eq!(ui_rows(&a), default);

    // Before the next command switches workspaces: the workspace left keeps the reset value.
    let mut b = app();
    crate::workspaces::switch(&mut b, "Essentials Classic").unwrap();
    b.ui.task_bar = true;
    b.session.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    b.run("window.workspace", json!({"name": crate::workspaces::ESSENTIALS})).unwrap();
    assert!(b.ui.task_bar, "Essentials keeps its own task bar");
    assert!(!left_task_bar(&b, "Essentials Classic"), "the workspace left keeps the reset value");
}

/// OK writes only the rows changed in Preferences: a preference, a UI-only row or the document's units changed by a
/// command while the window is open keeps its new value, and a row changed in the window is still written.
#[test]
fn ok_keeps_settings_changed_by_commands_while_preferences_is_open() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let before = ui_rows(&a);
    open(&mut a, Some("General"));
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 9})).unwrap();
    a.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    for id in ["view.smartGuides", "view.snapToGrid", "window.taskBar"] {
        a.run(id, json!({})).unwrap();
    }
    set_field(&mut a, "constrainAngle", json!(30.0)).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, 9.0, "the command's preference");
    assert_eq!(a.session.active().unwrap().doc.units, vectorcraft_doc::Unit::Millimeters, "the command's units");
    assert_eq!(ui_rows(&a), (!before.0, !before.1, !before.2), "the commands' UI-only rows");
    assert_eq!(a.session.prefs.constrain_angle, 30.0, "the row changed in the window");
    assert_eq!(a.ui.engine_prefs["keyboardIncrement"], json!(9.0), "saved with the UI state");

    // A row changed both ways takes the window's value; Cancel writes nothing.
    open(&mut a, Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(3)).unwrap();
    set_field(&mut a, "constrainAngle", json!(15.0)).unwrap();
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 5})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, 3.0, "the window's value");
    open(&mut a, Some("General"));
    set_field(&mut a, "constrainAngle", json!(45.0)).unwrap();
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 6})).unwrap();
    cancel(&mut a);
    assert_eq!((a.session.prefs.keyboard_increment, a.session.prefs.constrain_angle), (6.0, 15.0), "Cancel writes nothing");

    // A reset in the window is written even where the row already showed the default: a command changed the
    // preference after the window opened.
    let default = Prefs::default().keyboard_increment;
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": default})).unwrap();
    open(&mut a, Some("General"));
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 8})).unwrap();
    reset_preferences(&mut a, PromptChoice::Proceed);
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, default, "the reset is written");
}

/// A reset in Preferences that leaves a row showing the value it opened with, after a command changed the setting,
/// still enables Apply, and Apply writes it.
#[test]
fn apply_writes_a_reset_of_a_row_a_command_changed() {
    use craft::ui::patterns::preferences::PreferencesDraft as _;
    let live = |a: &mut VectorcraftApp, apply: bool| {
        let mut w = a.prefs.take().expect("Preferences is open");
        let mut m = model::Live { app: &mut *a, w: &mut w };
        let differs = m.differs();
        if apply {
            m.apply().unwrap();
        }
        a.prefs = Some(w);
        differs
    };
    let mut a = app();
    let on = a.ui.view.smart_guides;
    open(&mut a, Some("General"));
    assert!(!live(&mut a, false), "nothing to apply at open");
    a.run("view.smartGuides", json!({})).unwrap();
    reset_preferences(&mut a, PromptChoice::Proceed);
    assert_eq!(field(&a, "__smartGuides"), json!(on), "the row shows the value it opened with");
    assert!(live(&mut a, true), "Apply is enabled");
    assert_eq!(a.ui.view.smart_guides, on, "Apply writes the reset");
    assert!(!live(&mut a, false), "nothing left to apply");
}

/// OK with nothing changed in Preferences writes nothing: no preference, no undo step in the document and no save
/// of the settings.
#[test]
fn ok_with_nothing_changed_writes_nothing() {
    let mut a = app();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let undo = a.session.active().unwrap().history.undo.len();
    let prefs = a.session.prefs.clone();
    a.take_prefs_changed();
    open(&mut a, Some("Units"));
    confirm(&mut a).unwrap();
    assert!(!is_open(&a));
    assert_eq!(a.session.prefs, prefs);
    assert_eq!(a.session.active().unwrap().history.undo.len(), undo, "no undo step");
    assert!(!a.take_prefs_changed(), "the settings are not saved again");
}

/// Enable Contextual Task Bar left alone in Preferences stays with each workspace: a workspace switch while the
/// window is open keeps the bar of the workspace switched to, and the workspace left keeps its own.
#[test]
fn ok_after_a_workspace_switch_keeps_each_workspaces_task_bar() {
    let off = crate::workspaces::builtins().into_iter().find(|w| !w.record.task_bar).expect("a workspace saved with the bar off");
    let mut a = app();
    crate::workspaces::switch(&mut a, crate::workspaces::ESSENTIALS).unwrap();
    assert!(a.ui.task_bar, "Essentials starts with the bar on");
    open(&mut a, Some("General"));
    a.run("window.workspace", json!({"name": off.name})).unwrap();
    set_field(&mut a, "keyboardIncrement", json!(3)).unwrap();
    confirm(&mut a).unwrap();
    assert!(!a.ui.task_bar, "{} keeps its bar off", off.name);
    assert!(left_task_bar(&a, crate::workspaces::ESSENTIALS), "Essentials keeps its bar on");
}

/// Neither docs/control-protocol.md nor Preferences lists `__titlebarFromEnv` or `__desktopKeepsFrame` as fields.
/// With the variable set and a desktop that draws the frame, `ui.dialog.set` of either is refused.
#[test]
fn the_documented_title_bar_state_is_not_a_preferences_field() {
    let mut a = app();
    a.titlebar_from_env = true;
    a.desktop_keeps_frame = true;
    open(&mut a, Some("User Interface"));
    let listed = fields(&a).expect("Preferences is open");
    assert!(listed.contains_key("systemTitleBar"), "the setting is listed");
    for field in ["__titlebarFromEnv", "__desktopKeepsFrame"] {
        assert!(
            !include_str!("../../../../docs/control-protocol.md").contains(&format!("`{field}`")),
            "docs/control-protocol.md names {field}, which Preferences does not list"
        );
        assert!(!listed.contains_key(field), "{field} is listed");
        let r = crate::testing::control_reply(&mut a, "ui.dialog.set", json!({"field": field, "value": false}));
        assert_eq!(r["ok"], false, "Preferences takes {field}: {r}");
        assert_eq!(r["error"], format!("unknown preference `{field}`"), "{r}");
    }
}

/// Show App Icon Instead of Artwork in File Explorer is a row of File Handling on Windows only. Elsewhere prefs.set
/// stores it and OK in Preferences keeps it, and Reset Section of the page turns it off everywhere.
#[test]
fn the_file_explorer_icon_setting_shows_on_windows_only() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "explorerAppIcon", "value": true})).unwrap();
    open(&mut a, Some("File Handling"));
    assert_eq!(row_state(&mut a, "explorerAppIcon").is_some(), cfg!(windows));
    assert!(row_state(&mut a, "useCompression").is_some(), "the page's other rows show everywhere");
    confirm(&mut a).unwrap();
    assert!(a.session.prefs.explorer_app_icon, "OK keeps it");

    open(&mut a, Some("File Handling"));
    let mut w = a.prefs.take().expect("Preferences is open");
    model::Live { app: &mut a, w: &mut w }.reset_page("File Handling");
    a.prefs = Some(w);
    confirm(&mut a).unwrap();
    assert!(!a.session.prefs.explorer_app_icon, "Reset Section turns it off");
}

/// Preferences does not show the scratch disk and legacy vector clipboard settings, which nothing reads, nor the
/// Scratch Disks section. Their values stay stored: prefs.set and prefs.get, OK, Reset Section of their pages and the
/// saved UI state keep all four, prefs.export with prefs.import keeps the legacy clipboard ones, and prefs.import
/// reads the scratch disk choices.
#[test]
fn unread_scratch_disk_and_legacy_clipboard_settings_are_stored_but_not_shown() {
    const UNREAD: [&str; 4] = ["scratchPrimary", "scratchSecondary", "copyAicb", "aicbMode"];
    let mut a = app();
    let values = json!({"scratchPrimary": "None", "scratchSecondary": "Startup", "copyAicb": true, "aicbMode": "preservePaths"});
    a.run("prefs.set", json!({"values": values})).unwrap();
    for key in UNREAD {
        assert_eq!(a.run("prefs.get", json!({"key": key})).unwrap(), values[key], "prefs.get {key}");
    }

    open(&mut a, None);
    for key in UNREAD {
        assert!(row_state(&mut a, key).is_none(), "{key} is not shown");
    }
    for key in ["pluginsFolder", "copyAsSvg", "pasteTextFormatting"] {
        assert!(row_state(&mut a, key).is_some(), "{key} is still shown");
    }
    let titles = with_pages(&mut a, |pages| {
        pages
            .iter()
            .flat_map(|p| &p.groups)
            .filter(|g| g.rows.iter().any(|r| r.visible))
            .filter_map(|g| g.title.map(str::to_string))
            .collect::<Vec<_>>()
    });
    assert!(!titles.iter().any(|t| t == "Scratch Disks"), "no Scratch Disks section: {titles:?}");
    let stored = a.session.prefs.clone();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs, stored, "OK keeps them");
    for (page, shown, default) in
        [("Plug-ins & Scratch Disks", "pluginInstructionBudget", json!("normal")), ("Clipboard Handling", "copyAsSvg", json!(true))]
    {
        a.run("prefs.set", json!({"values": {"pluginInstructionBudget": "large", "copyAsSvg": false}})).unwrap();
        open(&mut a, Some(page));
        let mut w = a.prefs.take().expect("Preferences is open");
        model::Live { app: &mut a, w: &mut w }.reset_page(page);
        a.prefs = Some(w);
        confirm(&mut a).unwrap();
        for key in UNREAD {
            assert_eq!(a.run("prefs.get", json!({"key": key})).unwrap(), values[key], "Reset Section of {page} keeps {key}");
        }
        assert_eq!(a.run("prefs.get", json!({"key": shown})).unwrap(), default, "Reset Section of {page} resets {shown}");
    }

    snapshot(&mut a);
    let saved = serde_json::to_vec(&a.ui).unwrap();
    let mut b = app();
    b.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
    restore(&mut b);
    for key in UNREAD {
        assert_eq!(b.run("prefs.get", json!({"key": key})).unwrap(), values[key], "the saved UI state keeps {key}");
    }

    let data = a.run("prefs.export", json!({})).unwrap()["data"].as_str().expect("the file's text").to_string();
    let mut c = app();
    c.run("prefs.import", json!({"data": data})).unwrap();
    assert!(c.session.prefs.copy_aicb, "the exported file keeps copyAicb");
    assert_eq!(c.session.prefs.aicb_mode, "preservePaths", "the exported file keeps aicbMode");
    let file = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"scratchPrimary": "None", "scratchSecondary": "Startup"}});
    c.run("prefs.import", json!({"data": file.to_string()})).unwrap();
    assert_eq!(
        (c.session.prefs.scratch_primary.as_str(), c.session.prefs.scratch_secondary.as_str()),
        ("None", "Startup"),
        "import reads the choices"
    );
}

/// Rows that depend on another setting are dimmed while it does not hold; a row the platform does
/// not show is skipped.
#[test]
fn dimmed_rows_follow_the_settings_they_depend_on() {
    // Title bars: the environment variable chooses the frame; System Title Bar takes precedence over the app's.
    for (from_env, system) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut a = app();
        a.titlebar_from_env = from_env;
        open(&mut a, Some("User Interface"));
        set_field(&mut a, "systemTitleBar", json!(system)).unwrap();
        if let Some((enabled, help)) = row_state(&mut a, "appTitleBar") {
            let label = format!("variable {from_env}, system {system}");
            assert_eq!(enabled, !from_env && !system, "app title bar: {label}");
            // The note, not the setting's sentence, which names the variable too.
            let note = help.is_some_and(|h| h.contains("VECTORCRAFT_TITLEBAR environment variable"));
            assert_eq!(note, from_env, "app title bar note: {label}");
        }
        if let Some((enabled, _)) = row_state(&mut a, "systemTitleBar") {
            assert_eq!(enabled, !from_env, "system title bar: variable {from_env}");
        }
    }
    // A switch row, the setting it depends on, and the values that enable it.
    let switches = [
        ("holdShortcuts", "keyHoldDelay", json!(true), json!(false)),
        ("fontPreview", "fontSamplesOnWhite", json!(true), json!(false)),
        ("showEastAsianOptions", "warichuPreview", json!(true), json!(false)),
        ("showToolTips", "showToolCards", json!(true), json!(false)),
        ("saveToFileAutomatically", "saveToFileInterval", json!(true), json!(false)),
    ];
    for (master, dependent, on, off) in switches {
        for (value, enabled) in [(on, true), (off, false)] {
            let mut a = app();
            open(&mut a, None);
            set_field(&mut a, master, value).unwrap();
            let (shown, _) = row_state(&mut a, dependent).unwrap_or_else(|| panic!("no row {dependent}"));
            assert_eq!(shown, enabled, "{dependent} with {master}");
        }
    }
    // Numbers Without Units Are Points matters only while a unit is Picas.
    for unit in ["unitsGeneral", "unitsStroke", "unitsType", "unitsAsianType"] {
        for (value, enabled) in [("picas", true), ("points", false)] {
            let mut a = app();
            open(&mut a, Some("Units"));
            set_field(&mut a, unit, json!(value)).unwrap();
            let (shown, _) = row_state(&mut a, "numbersWithoutUnitsArePoints").expect("the row is built");
            assert_eq!(shown, enabled, "{unit} {value}");
        }
    }
}

#[test]
fn regular_width_tab_titles_row_requires_the_condensed_face() {
    let has_face = vectorcraft_text::craft_fonts::has_tab_title_face();
    let key = "regularWidthTabTitles";
    for value in [false, true] {
        let mut a = app();
        a.run("prefs.set", json!({"key": key, "value": value})).unwrap();
        open(&mut a, Some("User Interface"));
        assert_eq!(field(&a, key), json!(value), "the draft starts with the saved preference");
        assert_eq!(row_state(&mut a, key).map(|(enabled, _)| enabled), has_face.then_some(true), "saved value: {value}");
    }
}

/// A window without inversion support lets users turn Invert Colors Under Selected Text off.
#[test]
fn the_inverted_text_selection_row_needs_a_window_that_can_invert() {
    let mut a = app();
    let key = "invertTextSelection";
    open(&mut a, Some("Type"));
    let enabled = |a: &mut VectorcraftApp| row_state(a, key).map(|(enabled, _)| enabled);
    assert_eq!(enabled(&mut a), Some(false));
    for value in [json!(true), json!("true")] {
        let reply = crate::testing::control_reply(&mut a, "ui.dialog.set", json!({"field": key, "value": value, "action": "confirm"}));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["error"], "This window cannot invert the colors under selected text.");
        assert_eq!(field(&a, key), json!(false));
        assert!(!a.session.prefs.invert_text_selection);
    }
    cancel(&mut a);

    a.run("prefs.set", json!({"key": key, "value": true})).unwrap();
    open(&mut a, Some("Type"));
    confirm(&mut a).unwrap();
    assert!(a.session.prefs.invert_text_selection);

    open(&mut a, Some("Type"));
    assert_eq!(field(&a, key), json!(true));
    assert_eq!(enabled(&mut a), Some(true));
    let help = row_state(&mut a, key).and_then(|(_, help)| help).unwrap_or_default();
    assert!(help.starts_with("This window cannot invert the colors under selected text.\n"), "{help}");
    set_field(&mut a, key, json!("false")).unwrap();
    assert_eq!(enabled(&mut a), Some(false));
    confirm(&mut a).unwrap();
    assert!(!a.session.prefs.invert_text_selection);

    open(&mut a, Some("Type"));
    a.services.invert_triangles = Some(std::sync::Arc::new(|_, _| egui::Shape::Noop));
    assert_eq!(enabled(&mut a), Some(true));
    set_field(&mut a, key, json!(true)).unwrap();
    assert_eq!(field(&a, key), json!(true));

    let services = Services { invert_triangles: Some(std::sync::Arc::new(|_, _| egui::Shape::Noop)), ..Services::default() };
    let mut a = VectorcraftApp::new(Session::new(), services);
    let reply = a.session.execute("prefs.set", &json!({"key": key, "value": true})).unwrap();
    assert!(reply["warnings"].is_null(), "{reply}");
}

#[test]
fn workspace_picas_enable_the_bare_points_preference() {
    let mut a = app();
    open(&mut a, Some("Units"));
    let key = "numbersWithoutUnitsArePoints";
    assert_eq!(row_state(&mut a, key).map(|(enabled, _)| enabled), Some(false));
    for measure in ["stroke", "type"] {
        crate::workspaces::set_units(&mut a, &json!({measure: "picas"})).unwrap();
        assert_eq!(row_state(&mut a, key).map(|(enabled, _)| enabled), Some(true));
        assert!(crate::workspaces::set_units(&mut a, &json!({measure: "ha"})).is_err());
        assert_eq!(row_state(&mut a, key).map(|(enabled, _)| enabled), Some(true));
        crate::workspaces::set_units(&mut a, &json!({measure: null})).unwrap();
        assert_eq!(row_state(&mut a, key).map(|(enabled, _)| enabled), Some(false));
    }
}

/// A Selection Options command shows its new value in the open window. A row edited in the window keeps the edit, and OK
/// saves both.
#[test]
fn a_selection_options_command_updates_its_row_in_the_open_window() {
    let mut a = app();
    open(&mut a, Some("Selection & Anchor Display"));
    set_field(&mut a, "selectInsideUnfilledShapes", json!(true)).unwrap();
    a.run("selectionOptions.boxEnclosed", json!({})).unwrap();
    a.run("selectionOptions.objectByPathOnly", json!({})).unwrap();
    assert_eq!(field(&a, "marqueeSelection"), json!("enclosed"));
    assert_eq!(field(&a, "objectSelectionByPathOnly"), json!(true));
    // The rule in use already: the row shows it all the same.
    a.run("prefs.set", json!({"key": "marqueeSelection", "value": "directional"})).unwrap();
    a.run("selectionOptions.boxDirectional", json!({})).unwrap();
    assert_eq!(field(&a, "marqueeSelection"), json!("directional"));
    // The command turns the saved value on and off again; the row's own edit stays on.
    for on in [true, false] {
        assert_eq!(a.run("selectionOptions.insideUnfilledShapes", json!({})).unwrap(), json!(on));
        assert_eq!(field(&a, "selectInsideUnfilledShapes"), json!(true), "the edit stays while the saved value is {on}");
    }
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.marquee_selection, "directional");
    assert!(a.session.prefs.object_selection_by_path_only && a.session.prefs.select_inside_unfilled_shapes);
}

/// A New Type Options command shows its new value in the open window. A row edited in the window keeps the edit, and OK
/// saves both.
#[test]
fn a_new_type_options_command_updates_its_row_in_the_open_window() {
    let mut a = app();
    open(&mut a, Some("Type"));
    assert_eq!(field(&a, "typedLists"), json!(true));
    a.run("newTypeOptions.typedLists", json!({})).unwrap();
    assert_eq!(field(&a, "typedLists"), json!(false));
    set_field(&mut a, "autoSizeAreaType", json!(true)).unwrap();
    for on in [true, false] {
        assert_eq!(a.run("newTypeOptions.autoSizeAreaType", json!({})).unwrap(), json!(on));
        assert_eq!(field(&a, "autoSizeAreaType"), json!(true), "the edit stays while the saved value is {on}");
    }
    confirm(&mut a).unwrap();
    assert!(a.session.prefs.auto_size_area_type && !a.session.prefs.typed_lists, "OK saves the edit and keeps the command's value");
}

/// Reset Preferences asks first, over Preferences. Cancel shows Preferences again as it was: its
/// edits and page kept, and nothing applied.
#[test]
fn reset_preferences_asks_first_and_cancel_returns_to_preferences() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 5})).unwrap();
    open(&mut a, Some("Units"));
    set_field(&mut a, "keyboardIncrement", json!(7)).unwrap();
    reset_preferences(&mut a, PromptChoice::Cancel);
    assert!(is_open(&a), "Preferences is open again");
    assert!(same(&field(&a, "keyboardIncrement"), &json!(7)), "the edit is kept");
    assert_eq!(page(&a), Some("Units"));
    assert_eq!(a.session.prefs.keyboard_increment, 5.0, "nothing applied");
}

/// Proceeding fills the draft with the defaults; nothing is applied until OK, and Cancel in
/// Preferences keeps the stored preferences.
#[test]
fn confirming_reset_fills_preferences_and_applies_nothing_until_ok() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 5})).unwrap();
    open(&mut a, Some("Units"));
    set_field(&mut a, "keyboardIncrement", json!(7)).unwrap();
    reset_preferences(&mut a, PromptChoice::Proceed);
    assert!(is_open(&a));
    assert!(same(&field(&a, "keyboardIncrement"), &Prefs::default().to_json()["keyboardIncrement"]), "the draft holds the defaults");
    assert_eq!(a.session.prefs.keyboard_increment, 5.0, "nothing applied yet");
    cancel(&mut a);
    assert!(!is_open(&a));
    assert_eq!(a.session.prefs.keyboard_increment, 5.0, "Cancel keeps the preferences");

    open(&mut a, Some("Units"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.keyboard_increment, Prefs::default().keyboard_increment);
}

/// A restored Hold Shortcut Delay outside its range opens as the delay in use, and OK keeps it.
#[test]
fn a_restored_hold_shortcut_delay_outside_its_range_opens_as_the_delay_in_use() {
    for (saved, used) in [(5.0, 1.0), (0.05, 0.2)] {
        let mut a = app();
        a.session.prefs.key_hold_delay = saved;
        open(&mut a, Some("General"));
        assert!(same(&field(&a, "keyHoldDelay"), &json!(used)), "{saved}");
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.key_hold_delay, used, "{saved}");
    }
}

/// Every page the model builds has a visible row on this platform.
#[test]
fn every_category_renders_fields() {
    let mut a = app();
    open(&mut a, None);
    let empty = with_pages(&mut a, |pages| pages.iter().filter(|p| !p.has_content()).map(|p| p.id.to_string()).collect::<Vec<_>>());
    assert!(empty.is_empty(), "pages without a visible row: {empty:?}");
    for c in PREF_CATEGORIES {
        assert!(PREF_SPECS.iter().any(|s| s.category == *c));
    }
}

/// Another page opens at the top: after General is scrolled down, a click on Selection & Anchor Display shows that page
/// unscrolled, and so does General when `ui.dialog.set` sets the page back to it. A search for "guides & grid"
/// typed while General is scrolled down shows that page unscrolled, and clearing the search after that page was
/// scrolled shows General unscrolled. Each check compares a reference row's position with where that row sits before
/// anything is scrolled.
#[test]
fn another_page_opens_scrolled_to_the_top() {
    let mut a = app();
    open(&mut a, Some("General"));
    let mut panel = crate::tests::panel_harness::Panel::showing(a, show);
    panel.room(egui::vec2(900.0, 600.0));
    panel.frame();
    panel.frame();
    let scroll_down = |panel: &mut crate::tests::panel_harness::Panel, first: &str| {
        let row = panel.rect(first);
        let over = egui::pos2(row.left() + 4.0, row.center().y);
        for _ in 0..40 {
            panel.scroll_at(over, -400.0);
            if !panel.in_view(first) {
                break;
            }
        }
        assert!(!panel.in_view(first), "the wheel scrolls the page away from {first}");
    };

    // Typing alone, without the Enter that `Panel::type_into` adds.
    let search = |panel: &mut crate::tests::panel_harness::Panel, text: &str| {
        panel.click("Search settings");
        panel.type_text(text);
        panel.frame();
    };

    // Where each page's reference row sits before anything is scrolled.
    let at_top = |panel: &crate::tests::panel_harness::Panel, row: &str, unscrolled: f32| (panel.rect(row).top() - unscrolled).abs() < 0.5;
    assert!(panel.in_view("Keyboard Increment"), "General opens unscrolled");
    let increment_top = panel.rect("Keyboard Increment").top();
    panel.click("Selection & Anchor Display");
    let tolerance_top = panel.rect("Tolerance").top();
    search(&mut panel, "guides & grid");
    assert!(panel.in_view("Snap to Grid"), "the search opens Guides & Grid");
    let snap_top = panel.rect("Snap to Grid").top();
    set_field(&mut panel.app(), "__search", json!("")).unwrap();
    panel.frame();
    panel.click("General");
    assert!(at_top(&panel, "Keyboard Increment", increment_top), "General shown again before any scroll");

    let increment = field(&panel.app(), "keyboardIncrement");
    scroll_down(&mut panel, "Keyboard Increment");
    assert_eq!(field(&panel.app(), "keyboardIncrement"), increment, "the wheel scrolled the page, not a field");
    panel.click("Selection & Anchor Display");
    assert_eq!(page(&panel.app()), Some("Selection & Anchor Display"));
    assert!(panel.in_view("Tolerance"), "the picked page opens unscrolled");
    assert!(at_top(&panel, "Tolerance", tolerance_top), "the picked page opens with no scroll");

    // `ui.dialog.set` of the page, as a script or agent changes it.
    scroll_down(&mut panel, "Tolerance");
    let r = crate::testing::control_reply(&mut panel.app(), "ui.dialog.set", json!({"field": "__category", "value": "General"}));
    assert_eq!(r["ok"], true, "{r}");
    panel.frame();
    assert_eq!(page(&panel.app()), Some("General"));
    assert!(panel.in_view("Keyboard Increment"), "General shown again opens unscrolled");
    assert!(at_top(&panel, "Keyboard Increment", increment_top), "General shown again opens with no scroll");

    // A search that matches the title of Guides & Grid shows that page unscrolled.
    scroll_down(&mut panel, "Keyboard Increment");
    search(&mut panel, "guides & grid");
    assert_eq!(field(&panel.app(), "__search"), json!("guides & grid"));
    assert!(panel.in_view("Snap to Grid"), "the search shows Guides & Grid");
    assert!(at_top(&panel, "Snap to Grid", snap_top), "the search shows Guides & Grid with no scroll");

    // Clearing the search after that page was scrolled shows General unscrolled.
    scroll_down(&mut panel, "Snap to Grid");
    set_field(&mut panel.app(), "__search", json!("")).unwrap();
    panel.frame();
    assert_eq!(page(&panel.app()), Some("General"), "the search keeps the selected page");
    assert!(at_top(&panel, "Keyboard Increment", increment_top), "General shown after the search opens with no scroll");
}

/// Preferences open on the page of preference `key`, with Keyboard Increment set to `increment`.
fn opened_for(key: &str, increment: Value) -> crate::tests::panel_harness::Panel {
    let sp = spec(key).expect("a preference");
    let mut a = app();
    a.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    open(&mut a, Some(sp.category));
    set_field(&mut a, "keyboardIncrement", increment).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::showing(a, show);
    panel.room(egui::vec2(900.0, 700.0));
    panel.frame();
    panel
}

/// Preferences open with a changed Keyboard Increment, searching for the name of preference `key`.
fn searching_for(key: &str, increment: Value) -> crate::tests::panel_harness::Panel {
    let mut panel = opened_for(key, increment);
    search_for_the_name(&mut panel, key);
    panel
}

/// Types the name of preference `key` in the search field.
fn search_for_the_name(panel: &mut crate::tests::panel_harness::Panel, key: &str) {
    let sp = spec(key).expect("a preference");
    set_field(&mut panel.app(), "__search", json!(sp.label)).unwrap();
    panel.frame();
}

/// Preferences open with Keyboard Increment set to `increment`, searching for the name of the preference for new
/// Repeaters.
fn searching_for_the_repeater_option(increment: Value) -> crate::tests::panel_harness::Panel {
    const KEY: &str = "repeaterResizeChangesCount";
    let mut panel = opened_for(KEY, increment);
    assert!(!panel.shows("Open Repeater"), "no row without a search");
    search_for_the_name(&mut panel, KEY);
    panel
}

/// A search lists the preference whose control is in the Repeater panel. Its button applies the changes made in the
/// window, closes it and opens the panel.
#[test]
fn a_search_leads_to_the_repeater_panels_option() {
    let mut panel = searching_for_the_repeater_option(json!(7.0));
    panel.click("Open Repeater");
    let a = panel.app();
    assert!(!is_open(&a), "Preferences closes");
    assert_eq!(a.session.prefs.to_json()["keyboardIncrement"], json!(7.0), "the change is applied");
    assert!(crate::panel_docking::showing(&a.ui, "repeater"), "{}", a.ui.status);
}

/// A search lists a preference whose control is on a panel or in a dialog. Its button applies the changes made in the
/// window, closes it and opens the panel or dialog. Without a search the window has no such row.
#[test]
fn a_search_leads_to_a_control_outside_the_window() {
    for (key, button) in [
        ("wireframesTraceStrokesAsLines", "Open 3D and Materials"),
        ("swatchGroupFolders", "Open Swatches"),
        ("exportForScreensExtended", "Open Export for Screens"),
    ] {
        let mut panel = searching_for(key, json!(7.0));
        assert!(panel.shows(button), "{key}");
        set_field(&mut panel.app(), "__search", json!("")).unwrap();
        panel.frame();
        assert!(!panel.shows(button), "{key}: no row without a search");

        let mut panel = searching_for(key, json!(7.0));
        panel.click(button);
        let a = panel.app();
        assert!(!is_open(&a), "{key}: Preferences closes");
        assert_eq!(a.session.prefs.to_json()["keyboardIncrement"], json!(7.0), "{key}: the change is applied");
        match moved::of(key).expect("a moved preference").target.strip_prefix("panel:") {
            Some(id) => assert!(crate::panel_docking::showing(&a.ui, id), "{key}: {}", a.ui.status),
            None => assert!(a.any_dialog_open(), "{key}: {}", a.ui.status),
        }
    }
}

/// The 3D and Materials panel left on Lighting, which has no Expand as Wireframes, opens on the page that shows the box
/// the search result names.
#[test]
fn a_search_result_opens_the_3d_panel_where_its_box_shows() {
    let mut panel = searching_for("wireframesTraceStrokesAsLines", json!(7.0));
    panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    panel.app().run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {}})).unwrap();
    panel.app().three_d.page = "lighting".into();
    panel.click("Open 3D and Materials");
    let app = std::mem::replace(&mut *panel.app(), app());
    let shown = crate::tests::panel_harness::Panel::new(app, crate::panels::three_d::show);
    assert!(shown.shows("Trace Strokes as Single Lines"));
}

/// The button of a search result has the icon of the panel or dialog it opens.
#[test]
fn a_search_result_shows_the_icon_of_what_it_opens() {
    let icon = |key| moved::icon(moved::of(key).expect("a moved preference"));
    assert_eq!(icon("swatchGroupFolders"), crate::state::rail_panel("swatches").map(|(_, _, icon)| icon));
    assert_eq!(icon("exportForScreensExtended"), Some("dc-export-for-screens"));
}

/// A change that Preferences cannot apply keeps the window open, and the panel does not open.
#[test]
fn a_refused_change_keeps_the_window_open_when_a_result_leads_to_a_panel() {
    let mut panel = searching_for_the_repeater_option(json!(-5.0));
    panel.click("Open Repeater");
    let a = panel.app();
    assert!(is_open(&a));
    assert!(a.prefs.as_ref().is_some_and(|w| w.state.error.is_some()), "the window says why");
    assert!(!crate::panel_docking::showing(&a.ui, "repeater"));
}

/// A change that Preferences cannot apply keeps the window open, and a panel that is not in view stays closed.
#[test]
fn a_refused_change_keeps_the_window_open_when_a_result_leads_elsewhere() {
    let mut panel = searching_for("wireframesTraceStrokesAsLines", json!(-5.0));
    let before = crate::panel_docking::showing(&panel.app().ui, "threeD");
    panel.click("Open 3D and Materials");
    let a = panel.app();
    assert!(is_open(&a));
    assert!(a.prefs.as_ref().is_some_and(|w| w.state.error.is_some()), "the window says why");
    assert_eq!(crate::panel_docking::showing(&a.ui, "threeD"), before);
}

/// Presentation Mode hides every panel, so the button that opens one is dimmed there.
#[test]
fn a_result_that_opens_a_panel_is_dimmed_in_presentation_mode() {
    let row = |screen_mode| {
        let mut a = app();
        a.ui.screen_mode = screen_mode;
        open(&mut a, Some("User Interface"));
        a.prefs.as_mut().expect("open").searching = true;
        row_state(&mut a, "swatchGroupFolders").expect("a row during a search").0
    };
    assert!(row(0));
    assert!(!row(3));
}

/// Export for Screens needs a document, so its button is dimmed without one.
#[test]
fn a_result_whose_dialog_needs_a_document_is_dimmed_without_one() {
    let row = |with_document: bool| {
        let mut a = app();
        if with_document {
            a.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        }
        open(&mut a, Some("File Handling"));
        a.prefs.as_mut().expect("open").searching = true;
        row_state(&mut a, "exportForScreensExtended").expect("a row during a search").0
    };
    assert!(row(true));
    assert!(!row(false));
}

/// A new, empty folder of its own for test `name`.
fn temp_folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-ui-prefs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An app that writes and reads real files.
fn app_with_files() -> VectorcraftApp {
    let mut a = app();
    a.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    a.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    a
}

/// `prefs.export` saves the applied preferences to a file, and `prefs.import` applies them again:
/// the open window shows them, OK keeps them, and the open document's units stay as they are.
#[test]
fn export_and_import_preferences_buttons_round_trip() {
    let dir = temp_folder("prefs-file");
    let path = dir.join("VectorCraft Preferences.json").to_string_lossy().into_owned();
    let mut a = app_with_files();
    a.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    a.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    let values = json!({"keyboardIncrement": 5, "uiAccent": "green", "unitsGeneral": "inches"});
    a.run("prefs.set", json!({"values": values, "documentUnits": false})).unwrap();
    let saved = a.session.prefs.to_json();
    open(&mut a, Some("General"));
    a.run("prefs.export", json!({"path": path})).unwrap();
    let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(file["format"], "vectorcraft-preferences");
    assert_eq!(file["prefs"]["uiAccent"], "green");

    cancel(&mut a);
    a.run("prefs.reset", json!({})).unwrap();
    let undo = a.session.active().unwrap().history.undo.len();
    open(&mut a, Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
    a.run("prefs.import", json!({"path": path})).unwrap();
    assert_eq!(a.session.prefs.to_json(), saved, "the exported preferences are applied");
    assert_eq!(a.ui.engine_prefs, saved, "and saved with the UI state");
    assert!(is_open(&a), "the window stays open");
    assert!(same(&field(&a, "keyboardIncrement"), &json!(5.0)) && field(&a, "unitsGeneral") == json!("inches"), "the window shows them");
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.to_json(), saved);
    let st = a.session.active().unwrap();
    assert_eq!(st.doc.units, vectorcraft_doc::Unit::Millimeters, "the document's units stay");
    assert_eq!(st.history.undo.len(), undo, "no undo step");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file `prefs.import` can't use changes nothing, the draft's edits included, and the refusal
/// says why.
#[test]
fn import_preferences_of_a_bad_file_changes_nothing() {
    let dir = temp_folder("prefs-bad-file");
    let path = dir.join("newer.json");
    std::fs::write(&path, r#"{"format": "vectorcraft-preferences", "version": 2, "prefs": {"uiAccent": "pink"}}"#).unwrap();
    let path = path.to_string_lossy().into_owned();
    let mut a = app_with_files();
    let before = a.session.prefs.to_json();
    open(&mut a, Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
    let err = a.run("prefs.import", json!({"path": path})).unwrap_err();
    assert!(err.contains("newer version of VectorCraft"), "{err}");
    assert_eq!(a.session.prefs.to_json(), before);
    assert!(same(&field(&a, "keyboardIncrement"), &json!(9)), "the window keeps its edits");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `prefs.import` from a script or MCP while Preferences is open: the window shows the imported
/// values.
#[test]
fn prefs_import_refreshes_an_open_preferences_dialog() {
    let mut a = app();
    open(&mut a, Some("General"));
    let data = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"keyboardIncrement": 7}}).to_string();
    a.run("prefs.import", json!({ "data": data })).unwrap();
    assert!(same(&field(&a, "keyboardIncrement"), &json!(7.0)));
    assert_eq!(a.ui.engine_prefs["keyboardIncrement"], json!(7.0));
}

#[test]
fn browser_import_applies_picked_preferences_and_refreshes_the_draft() {
    let mut a = app();
    open(&mut a, Some("General"));
    set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
    let picker = crate::tests::picks::scripted(&mut a);
    a.services.read = None;
    let data = json!({"format": "vectorcraft-preferences", "version": 1, "prefs": {"keyboardIncrement": 7}}).to_string();
    import_preferences(&mut a);
    picker.answer_contents(&[("preferences.json", data.as_bytes())]);
    file_asks::poll(&mut a);
    assert!(same(&field(&a, "keyboardIncrement"), &json!(7.0)));
    assert_eq!(a.ui.engine_prefs["keyboardIncrement"], json!(7.0));
    assert_eq!(a.ui.status, "Preferences imported.");
    assert!(is_open(&a));
}

#[test]
fn browser_import_refuses_bad_contents_without_losing_draft_edits() {
    for bytes in [vec![0xff], vec![b' '; (1 << 20) + 1], b"not JSON".to_vec()] {
        let mut a = app();
        open(&mut a, Some("General"));
        set_field(&mut a, "keyboardIncrement", json!(9)).unwrap();
        let before = a.session.prefs.to_json();
        let picker = crate::tests::picks::scripted(&mut a);
        import_preferences(&mut a);
        picker.answer_contents(&[("preferences.json", &bytes)]);
        file_asks::poll(&mut a);
        assert_eq!(a.session.prefs.to_json(), before);
        assert!(same(&field(&a, "keyboardIncrement"), &json!(9)));
        assert!(!a.ui.status.is_empty(), "the invalid picked file reports an error");
        assert_ne!(a.ui.status, "Preferences imported.");
    }
}

/// A folder that no folder can be created in, or that is not there, is refused on OK with the
/// engine's message, and the draft keeps its value.
#[test]
fn a_recovery_folder_that_cannot_be_written_is_refused() {
    let dir = temp_folder("recovery-refused");
    let file = dir.join("not-a-folder.txt");
    std::fs::write(&file, b"x").unwrap();
    let mut a = app();
    open(&mut a, Some("File Handling"));
    for path in [file.clone(), dir.join("missing")] {
        let path = path.to_string_lossy().into_owned();
        set_field(&mut a, "recoveryFolder", json!(path)).unwrap();
        assert_eq!(confirm(&mut a), Err(format!("{path} is not a folder")));
        assert!(is_open(&a));
        assert_eq!(field(&a, "recoveryFolder"), json!(path), "the draft keeps what was typed");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = dir.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        // An account that may write anyway (root) has nothing to refuse.
        if std::fs::create_dir(locked.join("probe")).is_err() {
            set_field(&mut a, "recoveryFolder", json!(locked.to_string_lossy())).unwrap();
            let err = confirm(&mut a).unwrap_err();
            assert!(err.starts_with("Data Recovery can't keep copies in "), "{err}");
        }
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));
        // A folder that can be written but not listed: the recovery store lists its folders.
        let unlisted = dir.join("unlisted");
        std::fs::create_dir(&unlisted).unwrap();
        std::fs::set_permissions(&unlisted, std::fs::Permissions::from_mode(0o333)).unwrap();
        // An account that may list anyway (root) has nothing to refuse.
        if std::fs::read_dir(&unlisted).is_err() {
            set_field(&mut a, "recoveryFolder", json!(unlisted.to_string_lossy())).unwrap();
            let err = confirm(&mut a).unwrap_err();
            assert!(err.starts_with("Data Recovery can't keep copies in "), "{err}");
        }
        let _ = std::fs::set_permissions(&unlisted, std::fs::Permissions::from_mode(0o755));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A typed folder is refused the way a picked one is; a saved folder is not checked again, and an
/// empty field and the field's spaces are saved as typed.
#[test]
fn ok_refuses_a_typed_folder_that_choose_would_refuse() {
    let dir = temp_folder("typed-folders");
    let file = dir.join("not-a-folder.txt");
    std::fs::write(&file, b"x").unwrap();
    let missing = dir.join("missing").to_string_lossy().into_owned();
    for key in ["recoveryFolder", "pluginsFolder"] {
        let mut a = app();
        open(&mut a, Some("File Handling"));
        let before = a.session.prefs.to_json();
        for path in [file.to_string_lossy().into_owned(), missing.clone()] {
            set_field(&mut a, key, json!(path)).unwrap();
            let tips = !a.session.prefs.show_tool_tips;
            set_field(&mut a, "showToolTips", json!(tips)).unwrap();
            assert_eq!(confirm(&mut a), Err(format!("{path} is not a folder")), "{key}");
            assert!(is_open(&a), "{key}: the window stays open");
            assert_eq!(a.session.prefs.to_json(), before, "{key}: no preference changes");
            assert!(!a.prefs_changed, "{key}: nothing to save");
        }
        // A typed folder that passes is saved, with the spaces around it as typed.
        let typed = format!(" {} ", dir.to_string_lossy());
        set_field(&mut a, key, json!(typed)).unwrap();
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(typed), "{key}");
        // An empty field keeps the default folder.
        open(&mut a, Some("File Handling"));
        set_field(&mut a, key, json!("")).unwrap();
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(""), "{key}");
        // A folder already saved is not checked again, so OK works while it is unavailable.
        std::fs::create_dir(&missing).unwrap();
        a.run("prefs.set", json!({"key": key, "value": missing})).unwrap();
        std::fs::remove_dir(&missing).unwrap();
        open(&mut a, Some("File Handling"));
        let tips = !a.session.prefs.show_tool_tips;
        set_field(&mut a, "showToolTips", json!(tips)).unwrap();
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(missing), "{key}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Under automation roots, OK refuses a typed folder outside them before it looks at the folder.
#[test]
fn ok_refuses_a_typed_folder_outside_the_automation_roots_before_looking_at_it() {
    use vectorcraft_engine::file_access::{self, Access};
    let dir = temp_folder("typed-roots");
    let inside = dir.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    let outside = dir.join("outside-missing").to_string_lossy().into_owned();
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap().unwrap();
    for (key, access) in [("recoveryFolder", Access::Write), ("pluginsFolder", Access::Read)] {
        let mut a = app();
        open(&mut a, Some("File Handling"));
        set_field(&mut a, key, json!(outside)).unwrap();
        let r = file_access::confine(Some(&roots), || confirm(&mut a));
        assert_eq!(r, Err(roots.check(&outside, access).unwrap_err()), "{key}");
        assert!(is_open(&a), "{key}: the window stays open");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Over the categories from General to Devices plus Type, every setting with a row has exactly one non-empty
/// sentence, one without a row has none, and no key is listed twice.
#[test]
fn every_setting_from_general_to_devices_has_one_description() {
    let mut bad = vec![];
    let categories = [
        "General",
        "Type",
        "Selection & Anchor Display",
        "Guides & Grid",
        "Smart Guides",
        "Slices",
        "Hyphenation",
        "Plug-ins & Scratch Disks",
        "User Interface",
        "Performance",
        "File Handling",
        "Clipboard Handling",
        "Appearance of Black",
        "Devices",
    ];
    for s in PREF_SPECS.iter().filter(|s| categories.contains(&s.category)) {
        match (descriptions::DESCRIPTIONS.iter().filter(|(k, _)| *k == s.key).count(), s.control.place()) {
            (1, None) | (0, Some(_)) => {}
            (n, Some(place)) => bad.push(format!("`{}` has {n} sentences for a row it does not have; its control is: {place}", s.key)),
            (n, None) => bad.push(format!("`{}` ({}) has {n} sentences", s.key, s.label)),
        }
        if descriptions::description(s.key).is_some_and(|d| d.trim().is_empty()) {
            bad.push(format!("`{}` has an empty sentence", s.key));
        }
    }
    for (i, (key, _)) in descriptions::DESCRIPTIONS.iter().enumerate() {
        if descriptions::DESCRIPTIONS[..i].iter().any(|(k, _)| k == key) {
            bad.push(format!("`{key}` is listed twice"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Every sentence names a setting the window builds or the engine lists, and shows in its
/// catalog's translation where there is one, in English where there is none.
#[test]
fn every_description_names_a_setting_and_fits_in_every_language() {
    let mut a = app();
    open(&mut a, None);
    let row_keys =
        with_pages(&mut a, |pages| pages.iter().flat_map(|p| &p.groups).flat_map(|g| &g.rows).map(|r| r.key.to_string()).collect::<Vec<_>>());
    let mut bad = vec![];
    for (key, sentence) in descriptions::DESCRIPTIONS {
        let tail = format!(".{key}");
        if !PREF_SPECS.iter().any(|s| s.key == *key) && !row_keys.iter().any(|k| k == key || k.ends_with(&tail)) {
            bad.push(format!("`{key}` is not a setting the window shows"));
        }
        for lang in crate::i18n::Lang::all() {
            let text = crate::i18n::tr(lang, sentence);
            let translated = crate::i18n::has(lang, sentence);
            if lang != crate::i18n::Lang::EN && translated && text == *sentence {
                bad.push(format!("{}: the available translation for {sentence:?} was not used", lang.code()));
            }
            if !translated && text != *sentence {
                bad.push(format!("{}: missing {sentence:?} did not fall back to English", lang.code()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A kept script file grant, as the grants file holds it.
fn grant(script: &std::path::Path, path: &std::path::Path, sha256: &str, write: bool, folder: bool) -> Value {
    json!({"script": script.to_string_lossy(), "sha256": sha256, "code": [], "path": path.to_string_lossy(), "write": write, "folder": folder})
}

/// An app whose session keeps its script data in a new folder for test `name`, with a grants file
/// beside it that holds `grants`. → The app and the grants file.
fn app_with_grants(name: &str, grants: Value) -> (VectorcraftApp, std::path::PathBuf) {
    let base = temp_folder(name);
    let store = base.join(vectorcraft_engine::script::files::GRANTS_FILE);
    std::fs::write(&store, serde_json::to_vec_pretty(&json!({"version": 1, "grants": grants})).unwrap()).unwrap();
    let mut a = app();
    a.session.attach_script_data(base.join("Script Data"));
    (a, store)
}

/// The rows General › Script File Access shows, as (script, path, access, versions).
fn access_rows(a: &VectorcraftApp) -> Vec<(String, String, String, usize)> {
    script_access::shown_rows(a.prefs.as_ref().and_then(|w| w.script_access.as_ref()))
}

/// One frame of General › Script File Access in the window's context with `events` → the texts it drew, each with
/// its place, and the frame's output.
fn access_frame(a: &mut VectorcraftApp, events: Vec<egui::Event>) -> (Vec<(String, egui::Rect)>, egui::FullOutput) {
    let ctx = a.ui_ctx.clone().expect("a window context");
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0))), events, ..Default::default() };
    let out = crate::testing::part_frame(a, &ctx, raw, |a, ui| {
        let Some(mut w) = a.prefs.take() else { return };
        script_access::show(a, &mut w.script_access, ui);
        a.prefs = Some(w);
    });
    (crate::tests_removeanchors::shapes_text(&crate::tests_labels::flat_painted_shapes(&out.shapes)), out)
}

/// The texts of General › Script File Access after the frames it lays itself out in.
fn access_texts(a: &mut VectorcraftApp) -> Vec<(String, egui::Rect)> {
    access_frame(a, vec![]);
    access_frame(a, vec![]).0
}

/// Click the first text `label` the section draws, with the pointer.
fn click_access(a: &mut VectorcraftApp, label: &str) {
    let texts = access_texts(a);
    let at = texts.iter().find(|(t, _)| t == label).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no `{label}` in {texts:?}"));
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    access_frame(a, vec![egui::Event::PointerMoved(at)]);
    access_frame(a, vec![press(true)]);
    access_frame(a, vec![press(false)]);
    access_frame(a, vec![]);
}

/// Revoke on the section's row `i`, as its button does.
fn revoke_row(a: &mut VectorcraftApp, i: usize) {
    let mut w = a.prefs.take().expect("Preferences is open");
    script_access::revoke(a, &mut w.script_access, i);
    a.prefs = Some(w);
}

/// General › Script File Access lists each script and path once, with the widest access any kept
/// version of the pair has, and Revoke removes every kept version of that pair through
/// `script.grants.revoke`, so the next run asks again; the other pairs stay.
#[test]
fn script_file_access_lists_each_script_and_path_once_and_revoke_removes_them() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let (a_js, b_js) = (dir.join("a.jsx"), dir.join("b.jsx"));
    let (out, folder) = (dir.join("out.txt"), dir.join("work"));
    let grants = json!([
        grant(&a_js, &out, "1", false, false),
        grant(&a_js, &out, "2", true, false),
        grant(&a_js, &folder, "1", true, true),
        grant(&b_js, &out, "3", false, false),
    ]);
    let (mut a, store) = app_with_grants("grants-list", grants);
    open(&mut a, Some("General"));
    let (a_s, b_s, out_s, folder_s) = (a_js.to_string_lossy(), b_js.to_string_lossy(), out.to_string_lossy(), folder.to_string_lossy());
    let row = |s: &str, p: &str, access: &str, n: usize| (s.to_string(), p.to_string(), access.to_string(), n);
    assert_eq!(
        access_rows(&a),
        [row(&a_s, &out_s, "write", 2), row(&a_s, &folder_s, "folder", 1), row(&b_s, &out_s, "read", 1)],
        "one row for each script and path, sorted by script and then path"
    );
    assert_eq!(row_state(&mut a, script_access::KEY).map(|r| r.0), Some(true), "General shows the section");
    let texts = access_texts(&mut a);
    let painted = |label: &str| texts.iter().filter(|(t, _)| t == label).count();
    let note = "Revoke removes the access kept for every version of the script. A folder's access covers everything in it.";
    for label in ["Script File Access", "Read and write file", "Read and write folder", "Read file", note] {
        assert_eq!(painted(label), 1, "{label:?} in {texts:?}");
    }
    assert_eq!(painted("Revoke"), 3, "a Revoke for each row: {texts:?}");
    assert_eq!(painted(&a_s), 1, "the script shows once over its rows: {texts:?}");
    assert_eq!(painted(&out_s), 2, "{texts:?}");
    let rect = |label: &str| texts.iter().find(|(t, _)| t == label).map(|(_, r)| *r).unwrap_or_else(|| panic!("no `{label}`"));
    let (path, access, revoke) = (rect(&out_s), rect("Read and write file"), rect("Revoke"));
    assert!(path.max.x < access.min.x && access.max.x < revoke.min.x, "a row's path, access and Revoke do not overlap: {texts:?}");
    // The first Revoke is the first row's: a.jsx and out.txt, kept for two versions.
    click_access(&mut a, "Revoke");
    assert_eq!(a.ui.status, "Script file access revoked");
    assert_eq!(access_rows(&a), [row(&a_s, &folder_s, "folder", 1), row(&b_s, &out_s, "read", 1)]);
    let kept = a.session.execute("script.grants", &json!({})).unwrap();
    assert_eq!(kept["grants"].as_array().unwrap().len(), 2, "{kept}");
    let stored: Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    assert!(stored["grants"].as_array().unwrap().iter().all(|g| !(g["script"] == *a_s && g["path"] == *out_s)), "{stored}");
    let _ = std::fs::remove_dir_all(store.parent().unwrap());
}

/// A long list scrolls and draws only the lines in view: of 200 rows, the first shows and the last
/// does not, and fewer than 200 Revoke buttons are drawn.
#[test]
fn script_file_access_draws_only_the_rows_in_view() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let script = dir.join("a.jsx");
    let paths: Vec<_> = (0..200).map(|n| dir.join(format!("out{n:03}.txt"))).collect();
    let grants: Vec<Value> = paths.iter().map(|p| grant(&script, p, "1", false, false)).collect();
    let (mut a, store) = app_with_grants("grants-many", Value::Array(grants));
    open(&mut a, Some("General"));
    assert_eq!(access_rows(&a).len(), 200);
    let texts = access_texts(&mut a);
    let painted = |label: &str| texts.iter().filter(|(t, _)| t == label).count();
    let (first, last) = (paths[0].to_string_lossy(), paths[199].to_string_lossy());
    assert_eq!(painted(&first), 1, "the first row shows: {texts:?}");
    assert_eq!(painted(&last), 0, "the last row is out of view: {texts:?}");
    let revokes = painted("Revoke");
    assert!(revokes > 0 && revokes < 200, "{revokes} Revoke buttons drawn");
    let _ = std::fs::remove_dir_all(store.parent().unwrap());
}

/// Save Files Opened by the Host Page Back Under Their Name shows where a hosting page can hand
/// files over (the web), and nowhere else.
#[test]
fn the_host_save_in_place_row_shows_only_where_a_page_hands_files_over() {
    let mut desktop = app();
    open(&mut desktop, Some("File Handling"));
    assert_eq!(row_state(&mut desktop, "hostSaveInPlace"), None);
    let services = Services { page_inbox: Some(Default::default()), ..Default::default() };
    let mut hosted = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    open(&mut hosted, Some("File Handling"));
    assert_eq!(row_state(&mut hosted, "hostSaveInPlace").map(|r| r.0), Some(true));
    assert_eq!(field(&hosted, "hostSaveInPlace"), json!(false), "off by default");
}

/// Revoke on a row whose grants were removed elsewhere removes nothing and says so; with no kept
/// grants the section says there are none, and a session without a settings folder (the web among
/// them) shows no section.
#[test]
fn script_file_access_shows_none_and_a_revoke_of_a_removed_row() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let (mut a, store) = app_with_grants("grants-gone", json!([grant(&dir.join("a.jsx"), &dir.join("out.txt"), "1", false, false)]));
    open(&mut a, Some("General"));
    assert_eq!(access_rows(&a).len(), 1);
    a.session.execute("script.grants.revoke", &json!({"all": true})).unwrap();
    revoke_row(&mut a, 0);
    assert_eq!(a.ui.status, "The script file access was already revoked");
    assert!(access_rows(&a).is_empty());
    let texts = access_texts(&mut a);
    for label in ["Script File Access", "No script has kept file access."] {
        assert!(texts.iter().any(|(t, _)| t == label), "{label:?} in {texts:?}");
    }
    let _ = std::fs::remove_dir_all(store.parent().unwrap());
    let mut web = app();
    open(&mut web, Some("General"));
    assert!(web.prefs.as_ref().unwrap().script_access.is_none());
    assert_eq!(row_state(&mut web, script_access::KEY), None, "no section without a settings folder");
    assert!(!fields(&web).unwrap().contains_key(script_access::ROWS));
    assert!(access_texts(&mut web).is_empty());
}

/// A kept grant with an empty script or path, which `script.grants` lists and `script.grants.revoke` does not take,
/// has no row.
#[test]
fn script_file_access_leaves_out_a_grant_with_an_empty_script_or_path() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let (script, path) = (dir.join("a.jsx"), dir.join("out.txt"));
    let grants = json!([
        grant(&script, &path, "1", false, false),
        grant(&script, "".as_ref(), "1", false, false),
        grant("".as_ref(), &path, "1", false, false)
    ]);
    let (mut a, store) = app_with_grants("grants-empty", grants);
    assert_eq!(a.session.execute("script.grants", &json!({})).unwrap()["grants"].as_array().map(Vec::len), Some(3));
    open(&mut a, Some("General"));
    let row = (script.to_string_lossy().into_owned(), path.to_string_lossy().into_owned(), "read".to_string(), 1);
    assert_eq!(access_rows(&a), [row]);
    let _ = std::fs::remove_dir_all(store.parent().unwrap());
}

/// Preferences opened with a read root in force shows a script and a path outside it by their file
/// names alone, as `script.grants` lists them, and `ui.inspect` names them the same way; Revoke
/// still removes that pair's kept grants, both with the root in force and without it.
#[test]
fn script_file_access_revokes_a_pair_outside_the_read_roots() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let (script, path) = (dir.join("a.jsx"), dir.join("out.txt"));
    let root = temp_folder("grants-root-in");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    for confined in [true, false] {
        let (mut a, store) = app_with_grants("grants-outside-roots", json!([grant(&script, &path, "1", false, false)]));
        let ctx = a.ui_ctx.clone().expect("a window context");
        let (shown, inspected) = vectorcraft_engine::file_access::confine(roots.as_ref(), || {
            open(&mut a, Some("General"));
            (access_rows(&a), crate::control::inspect(&a, &ctx))
        });
        assert_eq!(shown, [("a.jsx".to_string(), "out.txt".to_string(), "read".to_string(), 1)]);
        // The person's frame draws the rows as the request that opened the window was shown them.
        let texts = access_texts(&mut a);
        let whole = dir.to_string_lossy();
        assert!(texts.iter().any(|(t, _)| t == "a.jsx") && !texts.iter().any(|(t, _)| t.contains(&*whole)), "{texts:?}");
        let row = &inspected["ui"]["dialog"]["fields"][script_access::ROWS][0];
        assert_eq!(json!({"script": row["script"], "path": row["path"]}), json!({"script": "a.jsx", "path": "out.txt"}), "{inspected}");
        let roots_now = if confined { roots.as_ref() } else { None };
        vectorcraft_engine::file_access::confine(roots_now, || revoke_row(&mut a, 0));
        assert_eq!(a.ui.status, "Script file access revoked", "confined: {confined}");
        assert!(access_rows(&a).is_empty(), "confined: {confined}");
        let stored: Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
        assert!(stored["grants"].as_array().is_some_and(Vec::is_empty), "confined: {confined}: {stored}");
        let _ = std::fs::remove_dir_all(store.parent().unwrap());
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A grants file that is not well formed or is larger than may be read is refused: Revoke shows
/// the error, grants nothing and leaves the file and the rows as they were.
#[test]
fn script_file_access_revoke_refuses_a_malformed_or_oversized_grants_file() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let mut oversized = br#"{"version": 1, "grants": []}"#.to_vec();
    oversized.resize((4 << 20) + 1, b' ');
    for (name, held) in
        [("malformed", br#"{"version": 1, "grants": [{"script": "x"}]}"#.to_vec()), ("broken", b"{ not json".to_vec()), ("oversized", oversized)]
    {
        let (mut a, store) = app_with_grants(&format!("grants-{name}"), json!([grant(&dir.join("a.jsx"), &dir.join("out.txt"), "1", false, false)]));
        open(&mut a, Some("General"));
        let before = access_rows(&a);
        assert_eq!(before.len(), 1, "{name}");
        std::fs::write(&store, &held).unwrap();
        revoke_row(&mut a, 0);
        assert!(a.ui.status.contains("could not be saved"), "{name}: {}", a.ui.status);
        assert_eq!(std::fs::read(&store).unwrap(), held, "{name}: the grants file is left as it was");
        assert_eq!(access_rows(&a), before, "{name}: the rows stay");
        let listed = a.session.execute("script.grants", &json!({}));
        assert!(
            listed.as_ref().is_ok_and(|v| v["grants"].as_array().is_some_and(Vec::is_empty)) || listed.is_err(),
            "{name}: nothing is granted: {listed:?}"
        );
        let _ = std::fs::remove_dir_all(store.parent().unwrap());
    }
}

/// Preferences opened over a grants file `script.grants` cannot read (not JSON, or over 4 MiB) shows
/// why under Script File Access instead of saying that no script has kept file access, and leaves the
/// file as it was; a grant in the file that is not well formed is left out of the rows.
#[test]
fn script_file_access_shows_why_the_grants_file_cannot_be_read() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let kept = grant(&dir.join("a.jsx"), &dir.join("out.txt"), "1", false, false);
    let malformed = serde_json::to_vec(&json!({"version": 1, "grants": [kept, {"script": "x"}]})).unwrap();
    let mut oversized = br#"{"version": 1, "grants": []}"#.to_vec();
    oversized.resize((4 << 20) + 1, b' ');
    for (name, held, rows, unread) in
        [("malformed", malformed, 1, false), ("broken", b"{ not json".to_vec(), 0, true), ("oversized", oversized, 0, true)]
    {
        let (mut a, store) = app_with_grants(&format!("grants-unread-{name}"), json!([]));
        std::fs::write(&store, &held).unwrap();
        open(&mut a, Some("General"));
        assert_eq!(access_rows(&a).len(), rows, "{name}");
        let error = script_access::error(a.prefs.as_ref().and_then(|w| w.script_access.as_ref())).map(str::to_string);
        assert_eq!(error.is_some(), unread, "{name}: {error:?}");
        let texts = access_texts(&mut a);
        if let Some(error) = &error {
            assert!(error.starts_with("the script file permissions could not be read: "), "{name}: {error:?}");
            assert!(texts.iter().any(|(t, _)| t == error), "{name}: {texts:?}");
            assert_eq!(fields(&a).unwrap()[script_access::ERROR], json!(error), "{name}");
        }
        assert!(!texts.iter().any(|(t, _)| t == "No script has kept file access."), "{name}: {texts:?}");
        assert_eq!(std::fs::read(&store).unwrap(), held, "{name}: the grants file is left as it was");
        let _ = std::fs::remove_dir_all(store.parent().unwrap());
    }
}

/// A script or path with control or bidirectional formatting characters shows them as escapes, so
/// it cannot break its row or draw as another name.
#[test]
fn script_file_access_shows_paths_as_plain_text() {
    let dir = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    let (script, path) = (dir.join("a\u{202E}txt.jsx"), dir.join("two\nlines.txt"));
    let (mut a, store) = app_with_grants("grants-plain", json!([grant(&script, &path, "1", false, false)]));
    open(&mut a, Some("General"));
    let (script_s, path_s) = (script_access::shown(&script.to_string_lossy()), script_access::shown(&path.to_string_lossy()));
    assert!(script_s.ends_with("a\\u{202E}txt.jsx") && path_s.ends_with("two\\u{000A}lines.txt"), "{script_s} {path_s}");
    let texts = access_texts(&mut a);
    assert!(texts.iter().any(|(t, _)| *t == script_s) && texts.iter().any(|(t, _)| *t == path_s), "{texts:?}");
    assert!(!texts.iter().any(|(t, _)| t.contains('\u{202E}') || t.contains("two\nlines")), "{texts:?}");
    let _ = std::fs::remove_dir_all(store.parent().unwrap());
}

/// Two paths that differ only after the characters a row shows keep their whole paths in the Revoke
/// buttons' screen-reader descriptions, so each button names the grant it removes.
#[test]
fn script_file_access_revoke_names_the_whole_path() {
    let mut long = std::env::temp_dir().join("vc-ui-prefs-grants-nowhere");
    for _ in 0..11 {
        long.push("d".repeat(100));
    }
    let (script, one, two) = (long.with_file_name("a.jsx"), long.join("1.txt"), long.join("2.txt"));
    let (mut a, store) = app_with_grants("grants-long", json!([grant(&script, &one, "1", false, false), grant(&script, &two, "1", false, false)]));
    open(&mut a, Some("General"));
    access_frame(&mut a, vec![]);
    let (_, out) = access_frame(&mut a, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    let descriptions: Vec<String> =
        nodes.iter().filter(|(_, n)| n.label() == Some("Revoke")).filter_map(|(_, n)| n.description().map(str::to_string)).collect();
    for path in [&one, &two] {
        let whole = path.to_string_lossy();
        assert!(descriptions.iter().any(|d| d.ends_with(&*whole)), "{whole} in {descriptions:?}");
    }
    let _ = std::fs::remove_dir_all(store.parent().unwrap());
}

/// One frame of the Reset All Warning Dialogs row in the window's context with `events` → the texts it drew, each
/// with its place.
fn reset_warnings_frame(a: &mut VectorcraftApp, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
    let ctx = a.ui_ctx.clone().expect("a window context");
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0))), events, ..Default::default() };
    let out = crate::testing::part_frame(a, &ctx, raw, |a, ui| {
        let Some(mut w) = a.prefs.take() else { return };
        let _ = model::Live { app: &mut *a, w: &mut w }.custom_row(ui, "resetWarningDialogs");
        a.prefs = Some(w);
    });
    crate::tests_removeanchors::shapes_text(&crate::tests_labels::flat_painted_shapes(&out.shapes))
}

/// Clicks Reset All Warning Dialogs with the pointer.
fn click_reset_warnings(a: &mut VectorcraftApp) {
    reset_warnings_frame(a, vec![]);
    let texts = reset_warnings_frame(a, vec![]);
    let label = "Reset All Warning Dialogs";
    let at = texts.iter().find(|(t, _)| t == label).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no `{label}` in {texts:?}"));
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    reset_warnings_frame(a, vec![egui::Event::PointerMoved(at)]);
    reset_warnings_frame(a, vec![press(true)]);
    reset_warnings_frame(a, vec![press(false)]);
}

/// General › Preferences File shows Reset All Warning Dialogs after Reset All Preferences…. With a warning off,
/// the button turns it back on in the window and OK saves it. With every warning on, the button is dimmed and
/// a click leaves the row untouched.
#[test]
fn reset_all_warning_dialogs_turns_a_dismissed_warning_back_on() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "showExternalScriptWarning", "value": false})).unwrap();
    open(&mut a, Some("General"));
    let rows: Vec<(String, String)> = with_pages(&mut a, |pages| {
        let general = pages.iter().find(|p| p.id == "General").expect("a General page");
        general.groups.iter().flat_map(|g| g.rows.iter().map(|r| (g.title.unwrap_or_default().to_string(), r.key.to_string()))).collect()
    });
    let at = |key: &str| rows.iter().position(|(_, k)| k == key).unwrap_or_else(|| panic!("no {key} in {rows:?}"));
    let (file, reset) = (at("prefsFile"), at("resetWarningDialogs"));
    assert!(file < reset && rows[reset].0 == "Preferences File", "the button follows Reset All Preferences… under Preferences File: {rows:?}");

    click_reset_warnings(&mut a);
    assert_eq!(field(&a, "showExternalScriptWarning"), json!(true), "the window shows the warning on");
    assert!(!a.session.prefs.show_external_script_warning, "nothing is saved before OK");
    confirm(&mut a).unwrap();
    assert!(a.session.prefs.show_external_script_warning, "OK saves the warning on");

    open(&mut a, Some("General"));
    click_reset_warnings(&mut a);
    assert!(!a.prefs.as_ref().unwrap().touched.contains("showExternalScriptWarning"), "a dimmed button changes nothing");
}

/// Preferences › AI Integrations (desktop): the page is there while the window has an agents link, it opens by
/// name, and OK saves an edited agent setting through `prefs.agents` instead of `prefs.set`.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ai_integrations_page_saves_the_agent_settings_on_ok() {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    use std::sync::{Arc, Mutex};
    let saved: Arc<Mutex<Vec<AgentSettings>>> = Arc::default();
    let into = saved.clone();
    let save: crate::agents::SaveFn = Box::new(move |s, _| {
        into.lock().unwrap().push(s.clone());
        Ok(())
    });
    let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(true, false), AgentSettings::default(), save)
        .with_default_folder(None);
    let mut a = app().with_agents(agents);
    open(&mut a, Some("ai integrations"));
    assert_eq!(page(&a), Some(crate::agents::PAGE_TITLE));
    assert!(with_pages(&mut a, |pages| pages.iter().any(|p| p.id == crate::agents::PAGE_TITLE && p.custom)));
    a.prefs.as_mut().unwrap().draft.set("integrations.whenAppClosed", &"error");
    confirm(&mut a).unwrap();
    let saved = saved.lock().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].when_app_closed, craft::automation::agents::WhenAppClosed::Error);
}

/// Once input injected through the control channel has reached the open window, OK does not save agent settings
/// changed in it while it stays open: an edit made there (such as a folder typed on AI Integrations that lands in a
/// later pass) is undone and OK says why. In a window the person opens again, OK saves what they enter.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ok_does_not_save_agent_settings_edited_while_automation_drove_the_window() {
    use craft::automation::ControlRequest;
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    use std::sync::{Arc, Mutex};
    let saved: Arc<Mutex<Vec<AgentSettings>>> = Arc::default();
    let into = saved.clone();
    let save: crate::agents::SaveFn = Box::new(move |s, _| {
        into.lock().unwrap().push(s.clone());
        Ok(())
    });
    let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(true, false), AgentSettings::default(), save)
        .with_default_folder(None);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx)).with_agents(agents);
    let ctx = crate::testing::ui_context();
    open(&mut a, Some(crate::agents::PAGE_TITLE));
    crate::testing::app_frame(&mut a, &ctx, egui::RawInput::default());
    let (req, _reply) = ControlRequest::new("ui.key", json!({"key": "A"}));
    tx.send(req).unwrap();
    a.run_control(&ctx);
    for _ in 0..3 {
        crate::testing::app_frame(&mut a, &ctx, egui::RawInput::default());
    }
    assert!(is_open(&a));
    let read_root = |a: &VectorcraftApp| a.prefs.as_ref().and_then(|w| w.draft.get::<String>("integrations.readRoot"));
    a.prefs.as_mut().unwrap().draft.set("integrations.readRoot", &"/everything");
    let refused = confirm(&mut a).expect_err("the agent folder edited while automation drove the window is not saved");
    assert!(refused.contains("person at the keyboard"), "{refused}");
    assert!(saved.lock().unwrap().is_empty(), "nothing saved");
    assert!(is_open(&a), "the window stays open");
    assert_ne!(read_root(&a).as_deref(), Some("/everything"), "the edit is undone in the window");
    a.prefs.as_mut().unwrap().draft.set("integrations.readRoot", &"/later");
    a.ui.answering_control = true;
    assert!(confirm(&mut a).is_err(), "an OK automation sends");
    a.ui.answering_control = false;
    assert_eq!(read_root(&a).as_deref(), Some("/later"), "an OK automation sends leaves the draft as it is");
    assert!(confirm(&mut a).is_err(), "the window stays guarded while it is open");
    assert!(saved.lock().unwrap().is_empty(), "still nothing saved");
    cancel(&mut a);
    open(&mut a, Some(crate::agents::PAGE_TITLE));
    a.prefs.as_mut().unwrap().draft.set("integrations.readRoot", &"/chosen");
    confirm(&mut a).unwrap();
    assert_eq!(saved.lock().unwrap().last().map(|s| s.read_root.clone()), Some("/chosen".to_string()), "the person's own edit");
}

/// An OK a control request sends saves no agent setting the person changed, and leaves their edit in the window.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ok_sent_by_automation_keeps_the_persons_agent_edit_unsaved_in_the_window() {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    use std::sync::{Arc, Mutex};
    let saved: Arc<Mutex<Vec<AgentSettings>>> = Arc::default();
    let into = saved.clone();
    let save: crate::agents::SaveFn = Box::new(move |s, _| {
        into.lock().unwrap().push(s.clone());
        Ok(())
    });
    let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(true, false), AgentSettings::default(), save)
        .with_default_folder(None);
    let mut a = app().with_agents(agents);
    open(&mut a, Some(crate::agents::PAGE_TITLE));
    a.prefs.as_mut().unwrap().draft.set("integrations.readRoot", &"/mine");
    a.ui.answering_control = true;
    let r = confirm(&mut a);
    a.ui.answering_control = false;
    assert!(r.is_err(), "{r:?}");
    assert!(saved.lock().unwrap().is_empty());
    assert_eq!(a.prefs.as_ref().and_then(|w| w.draft.get::<String>("integrations.readRoot")).as_deref(), Some("/mine"));
    confirm(&mut a).unwrap();
    assert_eq!(saved.lock().unwrap().last().map(|s| s.read_root.clone()), Some("/mine".to_string()));
}

/// OK sends only the agent settings changed in the window: one changed through `prefs.agents` while Preferences is
/// open keeps its new value.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ok_keeps_an_agent_setting_changed_while_preferences_is_open() {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    use std::sync::{Arc, Mutex};
    let saved: Arc<Mutex<Vec<AgentSettings>>> = Arc::default();
    let into = saved.clone();
    let save: crate::agents::SaveFn = Box::new(move |s, _| {
        into.lock().unwrap().push(s.clone());
        Ok(())
    });
    let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(true, false), AgentSettings::default(), save)
        .with_default_folder(None);
    let mut a = app().with_agents(agents);
    open(&mut a, Some(crate::agents::PAGE_TITLE));
    a.run("prefs.agents", json!({"readRoot": "/elsewhere"})).unwrap();
    a.prefs.as_mut().unwrap().draft.set("integrations.whenAppClosed", &"error");
    confirm(&mut a).unwrap();
    let last = saved.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.read_root, "/elsewhere", "the window did not send back the folder it opened with");
    assert_eq!(last.when_app_closed, craft::automation::agents::WhenAppClosed::Error);
}

/// Without the suite's `AI-MCP` flag, "Let AI agents use this window" is ticked only by the person: an agent's click
/// through the control channel reaches the window and leaves it off, and the person's own click turns it on.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn only_the_persons_click_lets_agents_use_the_window() {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
    const NAME: &str = "Let AI agents use this window";
    fn pass(a: &mut VectorcraftApp, events: Vec<Event>) -> egui::accesskit::TreeUpdate {
        let ctx = a.ui_ctx.clone().expect("a window context");
        let time = ctx.input(|i| i.time) + 0.1;
        let raw = RawInput {
            events,
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 900.0))),
            focused: true,
            ..Default::default()
        };
        crate::testing::app_frame(a, &ctx, raw).platform_output.accesskit_update.expect("an accessibility tree")
    }
    let on = |a: &VectorcraftApp| a.prefs.as_ref().and_then(|w| w.draft.get::<bool>("integrations.connectAgents")).unwrap_or(false);
    let save: crate::agents::SaveFn = Box::new(|_, _| Ok(()));
    let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(false, false), AgentSettings::default(), save)
        .with_default_folder(None);
    let mut a = app().with_agents(agents);
    open(&mut a, Some(crate::agents::PAGE_TITLE));
    for _ in 0..4 {
        pass(&mut a, vec![]);
    }
    let ctx = a.ui_ctx.clone().expect("a window context");
    // Named by role too, so no other node with the same name (a label beside it) makes the target ambiguous.
    let (request, _reply) = craft::automation::ControlRequest::new("ui.click", json!({"control": {"name": NAME, "role": "CheckBox"}}));
    if let craft::automation::Reply::Done(r) = crate::control::handle(&mut a, &ctx, &request) {
        assert_eq!(r["ok"], true, "the agent's click: {r}");
    }
    for _ in 0..3 {
        pass(&mut a, vec![]);
    }
    assert!(a.prefs.as_ref().is_some_and(|w| w.automated), "the agent's click reached the window");
    assert!(!on(&a), "an agent's click doesn't let agents in");
    cancel(&mut a);
    open(&mut a, Some(crate::agents::PAGE_TITLE));
    let mut tree = pass(&mut a, vec![]);
    for _ in 0..3 {
        tree = pass(&mut a, vec![]);
    }
    let (_, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(NAME) && n.bounds().is_some()).expect("the checkbox, by its name");
    let b = node.bounds().unwrap();
    let at = Pos2::new((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
    pass(&mut a, vec![Event::PointerMoved(at)]);
    for pressed in [true, false] {
        pass(&mut a, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    }
    pass(&mut a, vec![]);
    assert!(on(&a), "the person's click");
}

/// Preferences open on AI Integrations in an app with the system clipboard of `services`, installed in a folder with a
/// space in its name, or where `setup` found no command.
#[cfg(not(target_arch = "wasm32"))]
fn with_agent_setup(services: Services, problem: Option<crate::agents::SetupProblem>) -> VectorcraftApp {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    let install = std::path::Path::new("/Apps/Vector Craft/vectorcraft");
    let setup = problem.map_or_else(|| crate::agents::AgentSetup::of(install, |_| None, |_| true), Err);
    let save: crate::agents::SaveFn = Box::new(|_, _| Ok(()));
    let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), AgentSwitch::fixed(false, false), AgentSettings::default(), save)
        .with_default_folder(None)
        .with_connect_agents(true)
        .with_setup(setup);
    let mut a = crate::testing::windowed(VectorcraftApp::new(Session::new(), services)).with_agents(agents);
    open(&mut a, Some(crate::agents::PAGE_TITLE));
    a
}

/// Whether the settled window says something that starts with `line`, on screen or to a screen reader.
#[cfg(not(target_arch = "wasm32"))]
fn says(a: &mut VectorcraftApp, line: &str) -> bool {
    let tree = settled_tree(a);
    names(&tree).iter().chain(&painted_texts(a)).any(|text| text.starts_with(line))
}

/// AI Integrations shows the setup command, and its buttons put the command or the JSON on the system clipboard and say
/// so, without changing a preference.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_agent_setup_buttons_copy_the_command_and_the_json() {
    use egui::accesskit::Role;
    let mut a = with_agent_setup(crate::tests_sysclip::fake_clipboard_services(), None);
    let (_, copy_command) = the_control(&mut a, "Copy Setup Command", Role::Button);
    let tree = settled_tree(&mut a);
    let shown = tree.nodes.iter().find(|(_, n)| n.label() == Some("Setup Command")).and_then(|(_, n)| n.value()).unwrap_or_default();
    assert!(shown.starts_with("claude mcp add ") && shown.contains("Vector Craft"), "{shown}");

    click_at(&mut a, copy_command);
    assert_eq!(a.system_clipboard_text().as_deref(), Some(shown));
    assert!(says(&mut a, "Setup command copied."));

    let (_, copy_json) = the_control(&mut a, "Copy JSON Configuration", Role::Button);
    click_at(&mut a, copy_json);
    let json: Value = serde_json::from_str(&a.system_clipboard_text().unwrap()).unwrap();
    assert_eq!(json["mcpServers"]["vectorcraft"]["args"], json!(["mcp"]));
    assert!(says(&mut a, "JSON configuration copied."));

    let w = a.prefs.as_ref().unwrap();
    assert_eq!(w.draft.get::<Value>("integrations"), w.opened.get::<Value>("integrations"));
}

/// A copy the system clipboard refuses says why, and one an agent's click asks for changes nothing.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_agent_setup_copy_that_fails_or_an_agent_asks_for_leaves_the_clipboard() {
    use egui::accesskit::Role;
    let refusing = Services { clipboard: Some(Box::new(crate::tests_sysclip::write_refusing_clipboard("Older words"))), ..Default::default() };
    let mut a = with_agent_setup(refusing, None);
    let (_, copy) = the_control(&mut a, "Copy Setup Command", Role::Button);
    click_at(&mut a, copy);
    assert!(says(&mut a, "Couldn't copy to the system clipboard: "));
    assert_eq!(a.system_clipboard_text().as_deref(), Some("Older words"));

    let mut a = with_agent_setup(crate::tests_sysclip::fake_clipboard_services(), None);
    settled_tree(&mut a);
    let ctx = a.ui_ctx.clone().expect("a window context");
    let control = json!({"control": {"name": "Copy Setup Command", "role": "Button"}});
    let (request, _reply) = craft::automation::ControlRequest::new("ui.click", control);
    if let craft::automation::Reply::Done(r) = crate::control::handle(&mut a, &ctx, &request) {
        assert_eq!(r["ok"], true, "the agent's click: {r}");
    }
    settled_tree(&mut a);
    assert!(a.prefs.as_ref().is_some_and(|w| w.automated), "the agent's click reached the window");
    assert_eq!(a.system_clipboard_text(), None);
}

/// Where the command-line tool is missing, the page says so and has nothing to copy.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_install_without_the_tool_offers_no_setup_command() {
    let mut a = with_agent_setup(Services::default(), Some(crate::agents::SetupProblem::NoCli));
    let tree = settled_tree(&mut a);
    assert!(names(&tree).iter().all(|name| !name.starts_with("Copy Setup") && !name.starts_with("Copy JSON")));
    assert!(says(&mut a, "vectorcraft-cli was not found beside VectorCraft"));
}

/// In a window too short for AI Integrations, the line that says what a copy did scrolls into view, also after a copy
/// the clipboard refuses, and the page stays where it is scrolled to afterwards.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_answer_to_an_agent_setup_copy_scrolls_into_view() {
    use crate::tests::panel_harness::Panel;
    // The whole line, and not only a part of it at the edge of the page.
    let seen = |p: &Panel, line: &str| {
        let texts = p.texts();
        let runs = texts.iter().filter(|(text, _)| text.starts_with(line)).flat_map(|(text, _)| p.painted_runs(text));
        runs.into_iter().any(|(rect, clip, _)| clip.expand(0.5).contains_rect(rect))
    };
    let settle = |p: &mut Panel| {
        for _ in 0..20 {
            p.advance(0.05);
            p.frame();
        }
    };
    let refusing = Services { clipboard: Some(Box::new(crate::tests_sysclip::write_refusing_clipboard("Older words"))), ..Default::default() };
    for (services, line) in
        [(crate::tests_sysclip::fake_clipboard_services(), "Setup command copied."), (refusing, "Couldn't copy to the system clipboard: ")]
    {
        let mut panel = Panel::new(with_agent_setup(services, None), |app, ui| app.ui(ui));
        panel.exact_window(egui::vec2(560.0, 480.0));
        settle(&mut panel);
        panel.reveal("Copy Setup Command");
        settle(&mut panel);
        panel.click("Copy Setup Command");
        settle(&mut panel);
        assert!(seen(&panel, line), "{line} is in view after the copy: {:?}", panel.texts());

        let button = panel.rect("Copy Setup Command");
        for _ in 0..6 {
            panel.scroll_at(button.center(), 400.0);
        }
        settle(&mut panel);
        assert!(!seen(&panel, line), "the page scrolls away from {line} again");
    }
}

/// The setup command is a section of its own: it is further from the settings above it than from its own text.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_agent_setup_is_set_apart_from_the_settings() {
    use craft::ui::contract::Role;
    let mut panel = crate::tests::panel_harness::Panel::new(with_agent_setup(Services::default(), None), |app, ui| app.ui(ui));
    panel.exact_window(egui::vec2(1100.0, 800.0));
    panel.frame();
    panel.frame();
    let texts = panel.texts();
    let line = |start: &str| texts.iter().find(|(text, _)| text.starts_with(start)).map(|(_, rect)| *rect).expect("the section shows its text");
    let (port, heading) = (panel.rect_role("Control Port", Role::SPIN_BUTTON), line("Connect an AI App"));
    let below = line("Run the setup command in a terminal").top() - heading.bottom();
    assert!(heading.top() - port.bottom() > below + 1.0, "the heading {heading:?} under the port {port:?}, {below} above its text");
}

/// After a frame of the whole app: whether the root it gives the runtime runs right to left, and whether egui's own
/// widgets are laid out right to left.
fn interface_rtl(a: &mut VectorcraftApp) -> (bool, bool) {
    let ctx = a.ui_ctx.clone().expect("a window context");
    crate::testing::app_frame(a, &ctx, egui::RawInput::default());
    let root = a.frame_input(craft::ui::runtime::frame::take_output(&ctx)).root.direction.is_rtl();
    (root, ctx.global_style().right_to_left)
}

/// User Interface › Direction: Language lays an Arabic, Persian or Hebrew interface out right to left and an English one
/// left to right, egui's own widgets included; Left to Right and Right to Left override the language both ways.
#[test]
fn direction_follows_the_language_unless_set() {
    let mut a = app();
    assert_eq!(a.session.prefs.ui_direction, "language");
    assert_eq!(interface_rtl(&mut a), (false, false), "English runs left to right");
    for rtl in ["ar", "fa", "he"] {
        a.run("prefs.set", json!({"key": "interfaceLanguage", "value": rtl})).unwrap();
        assert_eq!(interface_rtl(&mut a), (true, true), "{rtl} runs right to left");
    }
    a.run("prefs.set", json!({"key": "uiDirection", "value": "ltr"})).unwrap();
    assert_eq!(interface_rtl(&mut a), (false, false), "Left to Right keeps a Persian interface left to right");
    a.run("prefs.set", json!({"key": "interfaceLanguage", "value": "en"})).unwrap();
    a.run("prefs.set", json!({"key": "uiDirection", "value": "rtl"})).unwrap();
    assert_eq!(interface_rtl(&mut a), (true, true), "Right to Left lays an English interface out right to left");
    a.run("prefs.set", json!({"key": "uiDirection", "value": "language"})).unwrap();
    assert_eq!(interface_rtl(&mut a), (false, false), "back to the language's direction");
}

/// Direction chosen in Preferences shows before OK, Cancel puts the saved one back, and OK keeps it.
#[test]
fn direction_shows_before_ok_and_cancel_restores_it() {
    let mut a = app();
    open(&mut a, Some("User Interface"));
    set_field(&mut a, "uiDirection", json!("rtl")).unwrap();
    assert_eq!(interface_rtl(&mut a), (true, true), "the draft's direction shows while the window is open");
    cancel(&mut a);
    assert_eq!(interface_rtl(&mut a), (false, false), "Cancel puts the saved direction back");
    open(&mut a, Some("User Interface"));
    set_field(&mut a, "uiDirection", json!("rtl")).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.ui_direction, "rtl");
    assert_eq!(interface_rtl(&mut a), (true, true), "OK keeps it");
}

/// An unavailable explicit preference keeps its identity and never claims to follow the locale.
#[test]
fn unavailable_interface_language_is_not_displayed_as_auto() {
    use crate::i18n::{Lang, LangExt as _};
    use craft::ui::patterns::preferences::RowKind;
    let gu = Lang::from_code("gu").unwrap();
    for (pref, available, expected, enabled) in [
        ("gu", false, "gu", false),
        ("gu", true, "gu", true),
        ("auto", false, "auto", true),
        ("en", false, "en", true),
        ("GU", true, "gu", true),
        ("unknown", false, "unknown", false),
    ] {
        let languages = if available { vec![Lang::EN, gu] } else { vec![Lang::EN] };
        let RowKind::Choice { value, options, .. } = model::language_choice(pref, languages) else { panic!("language choice") };
        assert_eq!(value, expected);
        let entry = options.iter().find(|e| e.value() == Some(&value)).unwrap();
        assert_eq!(entry.is_enabled(), enabled);
        if !enabled {
            assert_eq!(entry.label().as_str(), "Language unavailable");
        }
    }
    let mut a = app();
    a.run("prefs.set", json!({"key": "interfaceLanguage", "value": "gu"})).unwrap();
    open(&mut a, Some("User Interface"));
    with_pages(&mut a, |_| {});
    assert_eq!(field(&a, "interfaceLanguage"), json!("gu"));
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.interface_language, "gu");
}

/// The preferences shown on another page than their category's, with the UI-only Enable Contextual Task Bar.
const MOVED: &[(&str, &str, &str)] = &[
    ("selectSameTintPercent", "General", "Selection & Anchor Display"),
    ("moveLockedWithArtboard", "Selection & Anchor Display", "General"),
    ("forceSnapToGrid", "Smart Guides", "Guides & Grid"),
    ("preferSnapTargetsOverGrid", "Smart Guides", "Guides & Grid"),
    ("linuxDisplayServer", "Performance", "User Interface"),
    ("monitorProfileDisplay", "Performance", "User Interface"),
    ("smoothBitmaps", "File Handling", "User Interface"),
    ("antiAliasedBitmaps", "File Handling", "User Interface"),
];

/// A value of the preference `key` other than its default.
fn other_value(key: &str) -> Value {
    use vectorcraft_engine::cmd::prefscmds::PrefKind;
    let default = Prefs::default().to_json()[key].clone();
    match &spec(key).expect("a preference").kind {
        PrefKind::Bool => json!(!default.as_bool().expect("a flag")),
        PrefKind::Choice(opts) => json!(opts.iter().map(|o| o.0).find(|o| Some(*o) != default.as_str()).expect("another choice")),
        _ => panic!("`{key}` is neither a flag nor a choice"),
    }
}

/// Reset Section of the page `page` in the open window.
fn reset_section(a: &mut VectorcraftApp, page: &str) {
    let mut w = a.prefs.take().expect("Preferences is open");
    model::Live { app: &mut *a, w: &mut w }.reset_page(page);
    a.prefs = Some(w);
}

/// A built group: its title and its rows' keys.
type Group = (Option<String>, Vec<String>);

/// Every preference with a row, UI-only row and window row has exactly one place, and a preference that another control
/// or a gesture changes ([`PrefSpec::control`]) has none; the pages are the categories, in order; a
/// page's sections are built in order with their titles, and only a page's first section may be untitled.
#[test]
fn every_setting_has_one_place_under_a_titled_section() {
    use std::collections::BTreeMap;
    let ids: Vec<&str> = placement::PREF_PLACEMENT.iter().map(|p| p.id).collect();
    assert_eq!(ids, PREF_CATEGORIES, "a page per category, in order");
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for key in placement::PREF_PLACEMENT.iter().flat_map(|p| p.keys()) {
        *count.entry(key).or_default() += 1;
    }
    let mut bad: Vec<String> = count.iter().filter(|(_, n)| **n > 1).map(|(k, n)| format!("`{k}` is placed {n} times")).collect();
    let placed_elsewhere = PREF_SPECS.iter().filter_map(|s| Some((s.key, s.control.place()?))).filter(|(k, _)| count.contains_key(k));
    bad.extend(placed_elsewhere.map(|(k, place)| format!("`{k}` has a row, but its control is: {place}")));
    bad.extend(
        PREF_SPECS
            .iter()
            .filter(|s| s.control.place().is_none())
            .map(|s| s.key)
            .chain(UI_FIELDS.iter().map(|f| f.0))
            .filter(|k| !count.contains_key(k))
            .map(|k| format!("`{k}` has no place")),
    );
    for page in placement::PREF_PLACEMENT {
        for (i, section) in page.sections.iter().enumerate() {
            if i > 0 && section.title.is_empty() {
                bad.push(format!("{}: an untitled section after the first", page.id));
            }
            if page.sections.len() > 1 && section.title.is_empty() && section.keys.len() > 1 {
                bad.push(format!("{}: an untitled section beside titled ones", page.id));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));

    let mut a = app();
    open(&mut a, None);
    let built: Vec<(String, Vec<Group>)> = with_pages(&mut a, |pages| {
        pages
            .iter()
            .map(|p| {
                let groups = p.groups.iter().map(|g| (g.title.map(str::to_string), g.rows.iter().map(|r| r.key.to_string()).collect())).collect();
                (p.id.to_string(), groups)
            })
            .collect()
    });
    for page in placement::PREF_PLACEMENT {
        let (_, groups) = built.iter().find(|(id, _)| id == page.id).expect("the page is built");
        let want: Vec<Group> = page
            .sections
            .iter()
            .map(|s| ((!s.title.is_empty()).then(|| s.title.to_string()), s.keys.iter().map(|k| k.to_string()).collect()))
            .collect();
        assert_eq!(groups, &want, "{}: every placed row is built, under its section, in order", page.id);
    }
}

/// A setting shown on another page keeps its category: `prefs.list` reports it and `prefs.reset {category}` resets
/// it, and the page that shows it does not.
#[test]
fn a_moved_setting_keeps_its_category_for_prefs_list_and_prefs_reset() {
    let moved: Vec<(&str, &str, &str)> = PREF_SPECS
        .iter()
        .filter_map(|s| placement::place(s.key).filter(|(p, _)| p.id != s.category).map(|(p, _)| (s.key, s.category, p.id)))
        .collect();
    let mut want = MOVED.to_vec();
    want.sort_by_key(|m| PREF_SPECS.iter().position(|s| s.key == m.0));
    assert_eq!(moved, want);
    assert_eq!(placement::place("__taskBar").map(|(p, s)| (p.id, s.title)), Some(("User Interface", "Panels and Tools")));
    let mut a = app();
    let list = a.run("prefs.list", json!({})).unwrap();
    for &(key, category, page) in MOVED {
        let listed = list.as_array().unwrap().iter().find(|p| p["key"] == key).expect("listed");
        assert_eq!(listed["category"], category, "{key}: prefs.list keeps its category");
        let default = Prefs::default().to_json()[key].clone();
        a.run("prefs.set", json!({"key": key, "value": other_value(key)})).unwrap();
        a.run("prefs.reset", json!({"category": page})).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], other_value(key), "{key}: a reset of {page}, where it shows, keeps it");
        a.run("prefs.reset", json!({"category": category})).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], default, "{key}: a reset of {category} resets it");
    }
}

/// Reset Section resets the settings its page shows: a moved setting is reset on the page that shows it, platform
/// hidden or not, and not on its category's page. Cancel then keeps the value in use, and Apply writes the default.
#[test]
fn reset_section_resets_the_settings_its_page_shows() {
    for &(key, category, page) in MOVED {
        let default = Prefs::default().to_json()[key].clone();
        let other = other_value(key);
        let mut a = app();
        a.run("prefs.set", json!({"key": key, "value": other})).unwrap();
        open(&mut a, Some(page));
        assert_eq!(field(&a, key), other, "{key}: the window shows the saved value");
        reset_section(&mut a, category);
        assert_eq!(field(&a, key), other, "{key}: Reset Section of {category}, which no longer shows it, keeps it");
        reset_section(&mut a, page);
        assert_eq!(field(&a, key), default, "{key}: Reset Section of {page} resets it");
        cancel(&mut a);
        assert_eq!(a.session.prefs.to_json()[key], other, "{key}: Cancel keeps the value in use");
        open(&mut a, Some(page));
        reset_section(&mut a, page);
        apply(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], default, "{key}: Apply writes the default");
        cancel(&mut a);
    }
}

/// Smart Guides Preferences… opens the window at Smart Guides, and refuses parameters.
#[test]
fn smart_guides_preferences_opens_its_page() {
    let mut a = app();
    let err = a.run("view.smartGuides.preferences", json!({"category": "Type"})).unwrap_err();
    assert!(!err.is_empty() && a.prefs.is_none(), "{err}");
    a.run("view.smartGuides.preferences", json!({})).unwrap();
    assert_eq!(page(&a), Some("Smart Guides"));
    cancel(&mut a);
}

/// Opening the window on any page, as Edit › Preferences, a Settings menu item or a saved toolbar button does with
/// `edit.preferences {category}`, or choosing a page with `__category` while a search has text, shows that page, and
/// the page holds the rows placed on it.
#[test]
fn every_way_to_a_page_shows_the_rows_placed_on_it() {
    use craft::i18n::Folder;
    use craft::i18n::matcher::Matcher;
    use craft::ui::patterns::preferences::{list_pages, shown_position};

    let query = "e";
    for placed in placement::PREF_PLACEMENT {
        let mut a = app();
        a.run("edit.preferences", json!({"category": placed.id.to_lowercase()})).unwrap();
        assert_eq!(page(&a), Some(placed.id));
        let keys: Vec<String> = with_pages(&mut a, |pages| {
            let shown = pages.iter().find(|p| p.id == placed.id).expect("the page");
            shown.groups.iter().flat_map(|g| &g.rows).map(|r| r.key.to_string()).collect()
        });
        assert_eq!(keys, placed.keys().collect::<Vec<_>>(), "{}", placed.id);
        cancel(&mut a);
        // The search matches rows on both the starting page and the chosen page.
        let other = if placed.id == "Devices" { "General" } else { "Devices" };
        open(&mut a, Some(other));
        set_field(&mut a, "__search", json!(query)).unwrap();
        set_field(&mut a, "__category", json!(placed.id)).unwrap();
        let search = field(&a, "__search");
        assert_eq!(search, json!(query), "the search keeps its text");
        let matcher = Matcher::new(&Folder::new("en"), search.as_str().unwrap());
        let selected = page(&a).expect("a selected page").to_owned();
        with_pages(&mut a, |pages| {
            let listed = list_pages(pages, &matcher);
            assert!(listed.iter().any(|page| pages[page.index].id == other), "{other}: listed during the search");
            let shown = shown_position(&listed, pages, &selected).map(|position| pages[listed[position].index].id);
            assert_eq!(shown, Some(placed.id), "{}: chosen during the search", placed.id);
        });
        cancel(&mut a);
    }
}

/// The search finds a setting by its section's title in English and in the interface's language, and by the other
/// words people use for it; a match on another page lists that page.
#[test]
fn search_finds_settings_by_section_title_and_other_words() {
    use craft::i18n::Folder;
    use craft::i18n::matcher::Matcher;
    use craft::ui::patterns::preferences::{list_pages, row_shown};
    let mut a = app();
    open(&mut a, Some("General"));
    let folder = Folder::new("en");
    let found = |a: &mut VectorcraftApp, query: &str| -> Vec<(String, String)> {
        let matcher = Matcher::new(&folder, query);
        with_pages(a, |pages| {
            list_pages(pages, &matcher)
                .iter()
                .flat_map(|listed| {
                    let page = &pages[listed.index];
                    page.groups
                        .iter()
                        .flat_map(|g| &g.rows)
                        .filter(|r| row_shown(&matcher, listed, r))
                        .map(|r| (page.id.to_string(), r.key.to_string()))
                })
                .collect()
        })
    };
    let mouse = found(&mut a, "Mouse, Trackpad and Keyboard");
    for key in ["zoomWithMouseWheel", "scrubNumericFields", "holdShortcuts"] {
        assert!(mouse.contains(&("General".into(), key.into())), "{key} in {mouse:?}");
    }
    assert!(!mouse.iter().any(|(_, k)| k == "keyboardIncrement"), "{mouse:?}");
    for (query, page, key) in [
        ("autosave", "File Handling", "autosaveInterval"),
        ("double click", "General", "doubleClickToIsolate"),
        ("undo", "Performance", "historyStates"),
        ("Panels and Tools", "User Interface", "__taskBar"),
        ("Artboards", "General", "moveLockedWithArtboard"),
        ("Artboards", "General", "artboardsPanelSelectsTool"),
    ] {
        let hits = found(&mut a, query);
        assert!(hits.contains(&(page.into(), key.into())), "{query}: {hits:?}");
    }
    for query in ["worker threads", controls::AUTO_THREADS_KEY] {
        let hits = found(&mut a, query);
        let performance: Vec<&str> = hits.iter().filter(|(page, _)| page == "Performance").map(|(_, key)| key.as_str()).collect();
        assert_eq!(performance, [controls::AUTO_THREADS_KEY, "renderThreads"], "{query}");
    }
    let task_bar = found(&mut a, "Enable Contextual Task Bar");
    let pages: Vec<&str> = task_bar.iter().filter(|(_, k)| k == "__taskBar").map(|(p, _)| p.as_str()).collect();
    assert_eq!(pages, ["User Interface"], "a match on another page lists that page");
    // A translated section title is in the row's search text, whichever language the interface is in.
    let de = crate::i18n::Lang::from_code("de").unwrap();
    let grid = crate::i18n::tr(de, "Grid");
    assert_ne!(grid, "Grid", "German translates Grid");
    let words = model::keywords_in(de, "gridColor", "Color");
    assert!(craft::ui::patterns::preferences::matches(&Matcher::new(&Folder::new("de"), grid), "", words, ""), "{words}");
}

/// The folder rows drawn with Browse… are found by their translated field label, which their own control draws.
#[test]
fn search_finds_folder_picker_rows_by_translated_field_label() {
    use crate::i18n::{self, Lang};
    use craft::i18n::Folder;
    use craft::i18n::matcher::Matcher;
    use craft::ui::patterns::preferences::{RowKind, matches};

    let de = Lang::from_code("de").unwrap();
    let folder = Folder::new("de");
    let (mut a, _picker) = with_picker("General");
    let previous = i18n::current();
    i18n::set_current(de);
    with_pages(&mut a, |pages| {
        for (key, _, english) in FOLDER_ROWS {
            let label = i18n::tr(de, english);
            let row = pages.iter().flat_map(|p| &p.groups).flat_map(|g| &g.rows).find(|r| r.key == key).unwrap();
            assert!(matches!(row.kind, RowKind::Custom), "{key}");
            assert!(matches(&Matcher::new(&folder, label), "", row.keywords, ""), "{key}: {}", row.keywords);
        }
    });
    i18n::set_current(previous);
    assert!(
        FOLDER_ROWS.iter().any(|&(_, _, english)| i18n::has(de, english) && i18n::tr(de, english) != english),
        "German translates at least one folder label"
    );
}

/// One frame of the whole app with `events`, as the hosts run it → its accessibility tree.
fn app_tree(a: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = a.ui_ctx.clone().expect("a window context");
    let raw = egui::RawInput {
        events,
        time: Some(ctx.input(|i| i.time) + 0.1),
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
        focused: true,
        ..Default::default()
    };
    crate::testing::app_frame(a, &ctx, raw).platform_output.accesskit_update.expect("an accessibility tree")
}

/// Frames until the layout holds still → the last one's tree.
fn settled_tree(a: &mut VectorcraftApp) -> egui::accesskit::TreeUpdate {
    for _ in 0..5 {
        app_tree(a, vec![]);
    }
    app_tree(a, vec![])
}

/// The shown controls of `tree` with the role `role` whose name contains `name`, each with its node and box.
fn named(tree: &egui::accesskit::TreeUpdate, name: &str, role: egui::accesskit::Role) -> Vec<(egui::accesskit::NodeId, egui::Rect)> {
    tree.nodes
        .iter()
        .filter(|(_, n)| n.role() == role && n.label().is_some_and(|l| l.contains(name)))
        .filter_map(|(id, n)| n.bounds().map(|b| (*id, b)))
        .map(|(id, b)| (id, egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
        // A control scrolled out of the page has an empty box.
        .filter(|(_, r)| r.area() > 0.0)
        .collect()
}

/// A screen reader's `action` on the control `node`, in one frame of the whole app.
fn act(a: &mut VectorcraftApp, node: egui::accesskit::NodeId, action: egui::accesskit::Action) {
    use egui::accesskit::{ActionRequest, TreeId};
    app_tree(a, vec![egui::Event::AccessKitActionRequest(ActionRequest { action, target_tree: TreeId::ROOT, target_node: node, data: None })]);
}

#[test]
fn preferences_opens_at_its_compact_size_with_visible_footer() {
    use egui::accesskit::Role;

    let mut a = app();
    open(&mut a, Some("General"));
    let tree = settled_tree(&mut a);
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Dialog && n.label() == Some("Preferences"))
        .and_then(|(_, n)| n.bounds())
        .expect("Preferences dialog bounds");
    assert!((780.0..=840.0).contains(&(bounds.x1 - bounds.x0)), "{bounds:?}");
    assert!((580.0..=640.0).contains(&(bounds.y1 - bounds.y0)), "{bounds:?}");
    for label in ["Previous", "Next", "Apply", "Cancel", "OK"] {
        let button = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .expect("Preferences footer button");
        assert!(button.x1 > button.x0 && button.y1 > button.y0, "{label}: {button:?}");
        assert!(
            button.x0 >= bounds.x0 && button.y0 >= bounds.y0 && button.x1 <= bounds.x1 && button.y1 <= bounds.y1,
            "{label}: {button:?} in {bounds:?}"
        );
    }
}

#[test]
fn preferences_footer_steps_through_the_categories() {
    use egui::accesskit::{Action, Role};

    // The whole-app tree also has an app-bar Next Artboard command. Match the footer's exact label.
    let footer_step = |app: &mut VectorcraftApp, name: &str| {
        let tree = settled_tree(app);
        let buttons: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::Button && n.label() == Some(name))
            .filter(|(_, n)| n.bounds().is_some_and(|b| b.x1 > b.x0 && b.y1 > b.y0))
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(buttons.len(), 1, "{name}: {:?}", names(&tree));
        buttons[0]
    };
    let mut a = app();
    open(&mut a, Some("General"));
    let next = footer_step(&mut a, "Next");
    act(&mut a, next, Action::Click);
    settled_tree(&mut a);
    assert_eq!(page(&a), Some("Selection & Anchor Display"));

    let previous = footer_step(&mut a, "Previous");
    act(&mut a, previous, Action::Click);
    settled_tree(&mut a);
    assert_eq!(page(&a), Some("General"));
}

/// The texts one frame of the whole app paints.
fn painted_texts(a: &mut VectorcraftApp) -> Vec<String> {
    fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let ctx = a.ui_ctx.clone().expect("a window context");
    let raw = egui::RawInput {
        time: Some(ctx.input(|i| i.time) + 0.1),
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
        focused: true,
        ..Default::default()
    };
    let out = crate::testing::app_frame(a, &ctx, raw);
    let mut texts = Vec::new();
    out.shapes.iter().for_each(|s| collect(&s.shape, &mut texts));
    texts
}

/// Every name in `tree`, for a failure's message.
fn names(tree: &egui::accesskit::TreeUpdate) -> Vec<String> {
    tree.nodes.iter().filter_map(|(_, n)| n.label().map(str::to_string)).collect()
}

/// The person's click at `at`.
fn click_at(a: &mut VectorcraftApp, at: egui::Pos2) {
    app_tree(a, vec![egui::Event::PointerMoved(at)]);
    for pressed in [true, false] {
        app_tree(a, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
    }
}

/// The one shown control with the role `role` named `name`: its node and the center of its box.
fn the_control(a: &mut VectorcraftApp, name: &str, role: egui::accesskit::Role) -> (egui::accesskit::NodeId, egui::Pos2) {
    let tree = settled_tree(a);
    match named(&tree, name, role)[..] {
        [(id, rect)] => (id, rect.center()),
        ref found => panic!("{} shown {name} controls in {:?}", found.len(), names(&tree)),
    }
}

/// Searches Preferences for the folder row `key`, which leaves that row alone on the page, → the nodes of its Browse…
/// button and of its field, labeled `label`.
fn folder_row(a: &mut VectorcraftApp, key: &str, label: &str) -> (egui::accesskit::NodeId, egui::accesskit::NodeId) {
    use egui::accesskit::Role;
    let (_, search) = the_control(a, "Search", Role::TextInput);
    click_at(a, search);
    app_tree(a, vec![egui::Event::Text(key.to_string())]);
    (the_control(a, "Browse…", Role::Button).0, the_control(a, label, Role::TextInput).0)
}

/// The four folder rows, each with its page and its label.
const FOLDER_ROWS: [(&str, &str, &str); 4] = [
    ("fontsFolder", "Type", "Additional Fonts Folder"),
    ("pluginsFolder", "Plug-ins & Scratch Disks", "Additional Plug-ins Folder"),
    ("recoveryFolder", "File Handling", "Recovery Folder"),
    ("templatesFolder", "File Handling", "Templates Folder"),
];

/// Preferences open on `page` in an app with a scripted file service.
fn with_picker(page: &str) -> (VectorcraftApp, crate::tests::picks::Picker) {
    let mut a = app();
    let picker = crate::tests::picks::scripted(&mut a);
    a.session.recovery.set_default_folder(Some("/app/Recovery".into()));
    open(&mut a, Some(page));
    (a, picker)
}

/// Every folder row offers Browse… and shows the folder used while it is empty, where the host can pick a folder.
#[test]
fn every_folder_row_has_browse_and_names_its_default() {
    let templates = vectorcraft_engine::cmd::fileio::templates_folder(&vectorcraft_engine::Prefs::default());
    for (key, page, label) in FOLDER_ROWS {
        let (mut a, _picker) = with_picker(page);
        let custom = with_pages(&mut a, |pages| {
            pages
                .iter()
                .flat_map(|p| &p.groups)
                .flat_map(|g| &g.rows)
                .any(|r| r.key == key && matches!(r.kind, craft::ui::patterns::preferences::RowKind::Custom))
        });
        assert!(custom, "{key} is drawn as a folder row");
        folder_row(&mut a, key, label);
        let hint = match key {
            "recoveryFolder" => "/app/Recovery".to_string(),
            "templatesFolder" => templates.clone().unwrap_or_else(|| "None".into()),
            _ => "None".to_string(),
        };
        let shown = painted_texts(&mut a);
        assert!(shown.contains(&hint), "{key}: the empty field shows {hint:?}, not in {shown:?}");
    }
}

/// Browse… writes the picked folder into the draft and OK saves it; Cancel in the picker changes nothing.
#[test]
fn browse_picks_a_folder_and_cancel_keeps_the_field() {
    for (key, page, label) in FOLDER_ROWS {
        let (mut a, picker) = with_picker(page);
        let dir = temp_folder(&format!("browse-{key}"));
        let picked = dir.to_string_lossy().into_owned();
        let (browse, _) = folder_row(&mut a, key, label);
        act(&mut a, browse, egui::accesskit::Action::Click);
        settled_tree(&mut a);
        let asked = picker.requests().last().map(|r| (r.kind == craft::host::PickKind::Folder, r.purpose.clone()));
        assert_eq!(asked, Some((true, key.to_string())), "{key}: Browse asks for a folder");
        picker.cancel();
        settled_tree(&mut a);
        assert_eq!(field(&a, key), json!(""), "{key}: a canceled pick keeps the field");
        act(&mut a, browse, egui::accesskit::Action::Click);
        picker.answer(&[&picked]);
        settled_tree(&mut a);
        assert_eq!(field(&a, key), json!(picked), "{key}: the picked folder is in the field");
        assert!(a.prefs.as_ref().unwrap().touched.contains(key), "{key}: the pick counts as set in the window");
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(picked), "{key}: OK saves it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Picking the folder already shown overrides a later `prefs.set` when OK saves. Canceling the picker keeps the `prefs.set` value.
#[test]
fn browsing_for_the_draft_folder_overrides_a_later_prefs_set() {
    let key = "fontsFolder";
    let original = temp_folder("browse-draft-fonts");
    let other = temp_folder("browse-external-fonts");
    let original_path = original.to_str().unwrap();
    let other_path = other.to_str().unwrap();
    for canceled in [true, false] {
        let mut a = app();
        let picker = crate::tests::picks::scripted(&mut a);
        a.run("prefs.set", json!({"key": key, "value": original_path})).unwrap();
        open(&mut a, Some("Type"));
        a.run("prefs.set", json!({"key": key, "value": other_path})).unwrap();
        let (browse, _) = folder_row(&mut a, key, "Additional Fonts Folder");
        assert_eq!(field(&a, key), json!(original_path));
        act(&mut a, browse, egui::accesskit::Action::Click);
        let expected = if canceled {
            picker.cancel();
            other_path
        } else {
            picker.answer(&[original_path]);
            original_path
        };
        settled_tree(&mut a);
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(expected), "canceled: {canceled}");
    }
    let _ = std::fs::remove_dir_all(&original);
    let _ = std::fs::remove_dir_all(&other);
}

/// A folder typed into the field is in the draft once the field is left, and OK saves it.
#[test]
fn a_typed_folder_is_saved() {
    for (key, page, label) in FOLDER_ROWS {
        let (mut a, _picker) = with_picker(page);
        let dir = temp_folder(&format!("typed-{key}"));
        let typed = dir.to_string_lossy().into_owned();
        let (_, input) = folder_row(&mut a, key, label);
        act(&mut a, input, egui::accesskit::Action::Focus);
        app_tree(&mut a, vec![egui::Event::Text(typed.clone())]);
        // Tab leaves the field, which commits what was typed (Enter would also press OK).
        app_tree(
            &mut a,
            vec![egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
        );
        settled_tree(&mut a);
        assert!(is_open(&a), "{key}: the window stays open");
        assert_eq!(field(&a, key), json!(typed), "{key}: the typed folder is in the field");
        assert!(a.prefs.as_ref().unwrap().touched.contains(key), "{key}: the typed folder counts as set in the window");
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(typed), "{key}: OK saves it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A folder row picked away from the saved folder and back to it is not written on OK: nothing changed.
#[test]
fn restoring_the_saved_folder_skips_prefs_set() {
    let mut a = app();
    let picker = crate::tests::picks::scripted(&mut a);
    let key = "pluginsFolder";
    let saved = temp_folder("browse-saved-plugins");
    let other = temp_folder("browse-other-plugins");
    let saved_path = saved.to_str().unwrap();
    let other_path = other.to_str().unwrap();
    a.run("prefs.set", json!({"key": key, "value": saved_path})).unwrap();
    open(&mut a, Some("Plug-ins & Scratch Disks"));
    let (browse, _) = folder_row(&mut a, key, "Additional Plug-ins Folder");
    for path in [other_path, saved_path] {
        act(&mut a, browse, egui::accesskit::Action::Click);
        picker.answer(&[path]);
        settled_tree(&mut a);
        assert_eq!(field(&a, key), json!(path));
    }
    assert!(a.prefs.as_ref().unwrap().touched.contains(key));
    a.take_prefs_changed();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.to_json()[key], json!(saved_path));
    assert!(!a.take_prefs_changed());
    let _ = std::fs::remove_dir_all(&saved);
    let _ = std::fs::remove_dir_all(&other);
}

/// A folder picked after Reset Section, from a Browse… clicked before it, is in the field: the person's later choice.
/// The page's other rows keep their reset values.
#[test]
fn a_folder_picked_after_reset_section_is_kept() {
    let (mut a, picker) = with_picker("File Handling");
    let dir = temp_folder("browse-after-reset");
    let picked = dir.to_string_lossy().into_owned();
    set_field(&mut a, "templatesFolder", json!("/old/templates")).unwrap();
    set_field(&mut a, "recentFilesCount", json!(3)).unwrap();
    let (browse, _) = folder_row(&mut a, "templatesFolder", "Templates Folder");
    act(&mut a, browse, egui::accesskit::Action::Click);
    assert_eq!(picker.requests().len(), 1, "Browse asks for a folder");
    {
        let mut w = a.prefs.take().expect("Preferences is open");
        model::Live { app: &mut a, w: &mut w }.reset_page("File Handling");
        a.prefs = Some(w);
    }
    assert_eq!(field(&a, "templatesFolder"), json!(""), "Reset Section empties the field");
    picker.answer(&[&picked]);
    settled_tree(&mut a);
    assert_eq!(field(&a, "templatesFolder"), json!(picked), "the folder picked afterwards is in the field");
    assert!(same(&field(&a, "recentFilesCount"), &json!(Prefs::default().recent_files_count)), "the other rows stay reset");
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.templates_folder, picked);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A row that opens an options dialog.
struct OptionRow {
    key: &'static str,
    page: &'static str,
    section: &'static str,
    /// The preference group the dialog's OK sets.
    group: &'static str,
    /// A field of the dialog that the tests change.
    field: &'static str,
    /// The sample size the tests choose, for a field that is no flag; a flag is turned over.
    size: Option<u64>,
}

const OPTION_ROWS: &[OptionRow] = &[
    OptionRow {
        key: "openEyedropperOptions",
        page: "General",
        section: "Objects and Transform",
        group: "eyedropper",
        field: "sampleSize",
        size: Some(5),
    },
    OptionRow {
        key: "openPathfinderOptions",
        page: "General",
        section: "Objects and Transform",
        group: "pathfinder",
        field: "removeRedundantPoints",
        size: None,
    },
    OptionRow {
        key: "openPerspectiveGridOptions",
        page: "Guides & Grid",
        section: "Perspective Grid",
        group: "perspectiveWidget",
        field: "show",
        size: None,
    },
    OptionRow { key: "openPixelSnapOptions", page: "Smart Guides", section: "Snapping", group: "pixelSnap", field: "drawing", size: None },
    OptionRow { key: "openGlyphSnapOptions", page: "Smart Guides", section: "Snapping", group: "glyphSnap", field: "baseline", size: None },
];

/// The options dialog of the row `key`, opened over the open window with the passes its host needs.
fn open_options_dialog(a: &mut VectorcraftApp, key: &str) {
    let ctx = a.ui_ctx.clone().expect("a window context");
    frame(a, &ctx);
    let mut w = a.prefs.take().expect("Preferences is open");
    model::Live { app: &mut *a, w: &mut w }.open_options(key);
    a.prefs = Some(w);
    frame(a, &ctx);
}

/// Sets `field` of the open options dialog as automation does.
fn set_in_options_dialog(a: &mut VectorcraftApp, field: &str, value: Value) {
    let ctx = a.ui_ctx.clone().expect("a window context");
    let id = options_id(a).expect("an options dialog is open");
    let w = a.prefs.as_mut().expect("Preferences is open");
    w.nested.set_json_fields(&ctx, id, &[(field.to_string(), value)]).expect("the dialog takes the value");
}

/// Answers the open options dialog: OK with `values` set in its fields, or Cancel without them.
fn answer_options_dialog(a: &mut VectorcraftApp, values: Option<(&str, Value)>) {
    let ctx = a.ui_ctx.clone().expect("a window context");
    let mut w = a.prefs.take().expect("Preferences is open");
    let id = w.options_asked.as_ref().expect("an options dialog is open").id;
    match values {
        Some((field, value)) => {
            w.nested.set_json_fields(&ctx, id, &[(field.to_string(), value)]).expect("the dialog takes the value");
            // The dialog holds its OK: the answer is filed for the window, which runs the command.
            w.nested.confirm_by_id(&ctx, id);
        }
        None => assert!(w.nested.cancel_by_id(&ctx, id), "Cancel closes the dialog"),
    }
    a.prefs = Some(w);
    // The window's pass runs OK's command, the next closes the dialog and the last takes its result.
    for _ in 0..3 {
        frame(a, &ctx);
    }
    assert!(a.prefs.as_ref().is_some_and(|w| w.options_asked.is_none() && w.nested.is_empty()), "the dialog is closed");
}

/// Each options dialog has a row with a button on its page and opens over the window. Cancel changes nothing, OK sets
/// its options at once, and in both cases the window keeps its own unapplied edit, which OK in Preferences applies.
#[test]
fn option_rows_open_their_dialogs_and_keep_the_window_edits() {
    for &OptionRow { key, page, section, group, field: field_key, size } in OPTION_ROWS {
        assert_eq!(placement::place(key).map(|(p, s)| (p.id, s.title)), Some((page, section)), "{key}");
        let mut a = app();
        a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 5})).unwrap();
        open(&mut a, Some(page));
        let shown = with_pages(&mut a, |pages| {
            pages.iter().find(|p| p.id == page).is_some_and(|p| p.groups.iter().flat_map(|g| &g.rows).any(|r| r.key == key && r.visible))
        });
        assert!(shown, "{key}: a row on {page}");
        set_field(&mut a, "keyboardIncrement", json!(7)).unwrap();
        let before = a.session.prefs.to_json()[group].clone();

        open_options_dialog(&mut a, key);
        answer_options_dialog(&mut a, None);
        assert_eq!(a.session.prefs.to_json()[group], before, "{key}: Cancel changes nothing");
        assert!(same(&field(&a, "keyboardIncrement"), &json!(7)), "{key}: Cancel keeps the window's edit");

        // The dialog shows the sample size as a choice of text.
        let flag = before[field_key].as_bool();
        let value = size.map_or_else(|| json!(!flag.expect("a flag")), |n| json!(n.to_string()));
        let want = size.map_or_else(|| json!(!flag.expect("a flag")), |n| json!(n));
        open_options_dialog(&mut a, key);
        answer_options_dialog(&mut a, Some((field_key, value)));
        assert_eq!(a.session.prefs.to_json()[group][field_key], want, "{key}: OK sets the option at once");
        assert!(same(&field(&a, "keyboardIncrement"), &json!(7)), "{key}: OK keeps the window's edit");
        assert_eq!(a.session.prefs.keyboard_increment, 5.0, "{key}: the window's edit waits for OK in Preferences");

        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.keyboard_increment, 7.0, "{key}: OK in Preferences applies its edit");
        assert_eq!(a.session.prefs.to_json()[group][field_key], want, "{key}: and keeps the option the dialog set");
    }
}

/// A search lists the settings kept in the tools' own dialogs on General with where to change them; without a search
/// General does not show them.
#[test]
fn a_search_lists_the_settings_kept_in_the_tools_dialogs() {
    let mut a = app();
    let ctx = a.ui_ctx.clone().expect("a window context");
    open(&mut a, Some("General"));
    // Each is found by its name and by a word of what it does, which only the dialog's tool tip says.
    for (key, words, does, place) in [
        ("easeArcEnds", "ease arc", "thick stroke", "Arc Segment Tool Options"),
        ("keepEllipseAnchorsLive", "ellipses with other anchor", "pie", "Ellipse Tool Options"),
        ("paintbrushClickDrawsDot", "draws a dot", "named brush", "Paintbrush Tool Options"),
    ] {
        set_field(&mut a, "__search", json!("")).unwrap();
        frame(&mut a, &ctx);
        assert_eq!(row_state(&mut a, key), None, "{key}: no row without a search");
        set_field(&mut a, "__search", json!(words)).unwrap();
        frame(&mut a, &ctx);
        let (enabled, help) = row_state(&mut a, key).unwrap_or_else(|| panic!("{key}: a row during a search"));
        assert!(enabled && help.as_ref().is_some_and(|help| help.contains(place)), "{key}: {help:?}");
        let matcher = craft::i18n::matcher::Matcher::new(&craft::i18n::Folder::new("en"), words);
        with_pages(&mut a, |pages| {
            let listed = craft::ui::patterns::preferences::list_pages(pages, &matcher);
            assert!(listed.iter().any(|page| pages[page.index].id == "General"), "{key}: the search lists General");
            let row = pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows).find(|row| row.key == key).unwrap();
            let does_matcher = craft::i18n::matcher::Matcher::new(&craft::i18n::Folder::new("en"), does);
            assert!(craft::ui::patterns::preferences::matches(&does_matcher, "", row.keywords, ""), "{key}: {}", row.keywords);
        });
    }
}

/// The button a search shows for a setting kept in a tool's options opens them over the window and keeps the tool in
/// use.
#[test]
fn a_moved_settings_button_opens_the_tools_options() {
    use egui::accesskit::{Action, Role};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut a = app();
    open(&mut a, Some("General"));
    settled_tree(&mut a);
    set_field(&mut a, "__search", json!("ellipses with other anchor")).unwrap();
    let (button, _) = the_control(&mut a, "Ellipse Tool Options…", Role::Button);
    let tool = a.session.tool_id().to_string();
    act(&mut a, button, Action::Click);
    app_tree(&mut a, vec![]);
    assert!(options_id(&a).is_some(), "the options are open");
    assert!(is_open(&a), "over the window");
    assert_eq!(a.session.tool_id(), tool);
}

/// The options a search's row opens are the tool's own: OK sets the preference beside them and keeps the options, and
/// the window keeps its unapplied edit.
#[test]
fn a_moved_settings_row_opens_the_tools_options() {
    for (key, field_key, tool, option, kept) in [
        ("easeArcEnds", "easeEnds", "arc", "slope", json!(-30.0)),
        ("keepEllipseAnchorsLive", "live", "ellipse", "anchors", json!(6)),
        ("paintbrushClickDrawsDot", "clickDrawsDot", "paintbrush", "fidelity", json!(7.0)),
    ] {
        let mut a = app();
        a.run("tool.setOption", json!({"tool": tool, "values": {option: kept}})).unwrap();
        a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 5})).unwrap();
        open(&mut a, Some("General"));
        set_field(&mut a, "keyboardIncrement", json!(7)).unwrap();

        open_options_dialog(&mut a, key);
        answer_options_dialog(&mut a, None);
        assert_eq!(a.session.prefs.to_json()[key], json!(false), "{key}: Cancel changes nothing");

        open_options_dialog(&mut a, key);
        answer_options_dialog(&mut a, Some((field_key, json!(true))));
        assert_eq!(a.session.prefs.to_json()[key], json!(true), "{key}: OK sets it at once");
        assert_eq!(a.session.tool_options_of(tool)[option], kept, "{key}: the tool keeps its options");
        assert_eq!(a.session.prefs.keyboard_increment, 5.0, "{key}: the window's edit waits for OK in Preferences");
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.keyboard_increment, 7.0, "{key}: OK in Preferences applies its edit");
        assert_eq!(a.session.prefs.to_json()[key], json!(true), "{key}: and keeps the setting");
    }
}

/// OK in a tool's options over a pending Reset All Preferences: the setting changed there wins, also when a command then
/// set the same value while the dialog was open. With only another option of the tool changed, the reset still applies.
#[test]
fn a_moved_setting_wins_over_a_pending_reset_only_when_changed() {
    for (key, switch, tool, option, value) in [
        ("easeArcEnds", "easeEnds", "arc", "slope", json!(20.0)),
        ("keepEllipseAnchorsLive", "live", "ellipse", "anchors", json!(6)),
        ("paintbrushClickDrawsDot", "clickDrawsDot", "paintbrush", "fidelity", json!(9.0)),
    ] {
        let mut a = app();
        open(&mut a, Some("General"));
        reset_preferences(&mut a, PromptChoice::Proceed);
        open_options_dialog(&mut a, key);
        set_in_options_dialog(&mut a, switch, json!(true));
        a.run("prefs.set", json!({"key": key, "value": true})).unwrap();
        answer_options_dialog(&mut a, Some((switch, json!(true))));
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(true), "{key}: the accepted setting survives the reset");

        open(&mut a, Some("General"));
        reset_preferences(&mut a, PromptChoice::Proceed);
        open_options_dialog(&mut a, key);
        answer_options_dialog(&mut a, Some((option, value.clone())));
        assert_eq!(a.session.tool_options_of(tool)[option].as_f64(), value.as_f64(), "{key}: OK sets the tool's option");
        assert_eq!(a.session.prefs.to_json()[key], json!(true), "{key}: the reset waits for OK in Preferences");
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[key], json!(false), "{key}: the reset still applies");
    }
}

/// OK in a tool's options opened from a search sends only what changed there: an option set some other way while the
/// dialog was open stays.
#[test]
fn a_moved_setting_leaves_the_tools_other_options_alone() {
    for (key, switch, tool, option, value) in [
        ("easeArcEnds", "easeEnds", "arc", "slope", json!(-30.0)),
        ("keepEllipseAnchorsLive", "live", "ellipse", "anchors", json!(6)),
        ("paintbrushClickDrawsDot", "clickDrawsDot", "paintbrush", "fidelity", json!(7.0)),
    ] {
        let mut a = app();
        open(&mut a, Some("General"));
        open_options_dialog(&mut a, key);
        a.run("tool.setOption", json!({"tool": tool, "values": {option: value}})).unwrap();
        answer_options_dialog(&mut a, Some((switch, json!(true))));
        assert_eq!(a.session.prefs.to_json()[key], json!(true), "{key}");
        assert_eq!(a.session.tool_options_of(tool)[option], value, "{key}: the later option stays");
    }
}

/// A setting left alone in a tool's options over the window follows its preference. Set back there to the value the
/// options opened on, it is a change: OK stores it.
#[test]
fn a_moved_setting_left_alone_follows_its_preference() {
    use craft::ui::patterns::form_dialogs::HostedParamDialog;
    use egui::accesskit::Role;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    for (key, switch, message) in [
        ("easeArcEnds", "easeEnds", "Ease Arc Ends Toward the Chord is now on."),
        ("keepEllipseAnchorsLive", "live", "Keep Ellipses with Other Anchor Counts Live is now on."),
        ("paintbrushClickDrawsDot", "clickDrawsDot", "Paintbrush Click Draws a Dot is now on."),
    ] {
        let mut a = app();
        open(&mut a, Some("General"));
        open_options_dialog(&mut a, key);
        a.run("prefs.set", json!({"key": key, "value": true})).unwrap();
        let announced = (0..3).any(|_| {
            app_tree(&mut a, vec![]).nodes.iter().any(|(_, node)| node.role() == Role::Status && node.label().is_some_and(|l| l.contains(message)))
        });
        assert!(announced, "{key}: the changed preference is announced over Preferences");
        let id = options_id(&a).expect("the options are open");
        let shown = |a: &VectorcraftApp| a.prefs.as_ref().and_then(|w| w.nested.get_by_id::<HostedParamDialog>(id)?.fields().bool(switch));
        assert_eq!(shown(&a), Some(true), "{key}: the options show the changed preference");
        set_in_options_dialog(&mut a, switch, json!(false));
        crate::dialogs::host::reset_top(&mut a).unwrap();
        assert_eq!(shown(&a), Some(true), "{key}: Reset acts on the options over Preferences");
        answer_options_dialog(&mut a, Some((switch, json!(false))));
        assert_eq!(a.session.prefs.to_json()[key], json!(false), "{key}: OK stores the change");
    }
}

/// The picture in Arc Segment Tool Options follows General › Constrain Angle while the dialog is open over Preferences,
/// and the change is announced.
#[test]
fn the_arc_picture_over_preferences_follows_the_constrain_angle() {
    use egui::accesskit::Role;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut a = app();
    open(&mut a, Some("General"));
    settled_tree(&mut a);
    let announced = |a: &mut VectorcraftApp| {
        (0..3).any(|_| {
            let message = "The arc preview now follows the changed General preferences.";
            app_tree(a, vec![]).nodes.iter().any(|(_, node)| node.role() == Role::Status && node.label().is_some_and(|l| l.contains(message)))
        })
    };
    let mut w = a.prefs.take().expect("Preferences is open");
    model::Live { app: &mut a, w: &mut w }.open_options("easeArcEnds");
    a.prefs = Some(w);
    assert!(!announced(&mut a), "opening the dialog announces nothing");
    a.run("prefs.set", json!({"key": "constrainAngle", "value": 30})).unwrap();
    assert!(announced(&mut a), "the changed picture is announced");
    assert!(options_id(&a).is_some(), "the dialog is still open");
}

/// Reset Section of the page that shows an options row leaves the dialog's options as they are.
#[test]
fn reset_section_leaves_the_options_of_an_options_row_alone() {
    for &OptionRow { key, page, group, field: field_key, .. } in OPTION_ROWS {
        let mut a = app();
        let default = Prefs::default().to_json()[group].clone();
        let changed = match &default[field_key] {
            Value::Bool(on) => json!({ field_key: !on }),
            _ => json!({ field_key: 3 }),
        };
        a.run("prefs.set", json!({"key": group, "value": changed})).unwrap();
        let set = a.session.prefs.to_json()[group].clone();
        assert_ne!(set, default, "{group}: set away from its default");
        open(&mut a, Some(page));
        reset_section(&mut a, page);
        let mut w = a.prefs.take().expect("Preferences is open");
        model::Live { app: &mut a, w: &mut w }.open_options(key);
        let opened = w.options_asked.is_some();
        a.prefs = Some(w);
        assert!(opened, "{key}: its row opens a dialog");
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.to_json()[group], set, "{key}: Reset Section of {page} and OK keep the options");
    }
}

/// `ui.dialog.confirm` on an options dialog returns an error, and the dialog stays open with the options unchanged,
/// when its form refuses OK and when its command does.
#[test]
fn automation_reports_both_kinds_of_options_confirmation_refusal() {
    use craft::ui::patterns::form_dialogs::HostedParamDialog;

    let mut a = app();
    open(&mut a, Some("General"));
    open_options_dialog(&mut a, "openPathfinderOptions");
    let before = a.session.prefs.to_json()["pathfinder"].clone();
    let w = a.prefs.as_mut().unwrap();
    let id = w.options_asked.as_ref().unwrap().id;
    w.nested.get_mut_by_id::<HostedParamDialog>(id).unwrap().refuse_field("precision", Some("Invalid precision".into()));

    let r = crate::testing::control_reply(&mut a, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], false, "a form that refuses to file OK returns an error: {r}");
    assert!(a.prefs.as_ref().unwrap().nested.stack().contains(id));
    assert_eq!(a.session.prefs.to_json()["pathfinder"], before);

    let w = a.prefs.as_mut().unwrap();
    w.nested.get_mut_by_id::<HostedParamDialog>(id).unwrap().refuse_field("precision", None);
    w.options_asked.as_mut().unwrap().ok = Box::new(|app, _| app.run("object.pathfinder.options", json!({"precision": 0})).map(drop));
    let ctx = a.ui_ctx.clone().unwrap();
    let changed = !before["removeRedundantPoints"].as_bool().unwrap();
    a.prefs.as_mut().unwrap().nested.set_json_field(&ctx, id, "removeRedundantPoints", json!(changed)).unwrap();
    let r = crate::testing::control_reply(&mut a, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], false, "an options command that refuses OK returns an error: {r}");
    assert!(r["error"].as_str().unwrap().contains("precision must be"), "{r}");
    assert!(a.prefs.as_ref().unwrap().nested.stack().contains(id));
    assert_eq!(a.session.prefs.to_json()["pathfinder"], before);
}

#[test]
fn a_refused_preferences_batch_leaves_the_entire_draft_unchanged() {
    let mut a = app();
    open(&mut a, None);
    set_field(&mut a, "keyboardIncrement", json!(7)).unwrap();
    let before = fields(&a).unwrap();
    let reply = crate::testing::control_reply(
        &mut a,
        "ui.dialog.set",
        json!({
            "dialog": "preferences",
            "fields": [
                {"field": "__category", "value": "Smart Guides"},
                {"field": "__search", "value": "grid"},
                {"field": "keyboardIncrement", "value": 9},
                {"field": "keyboardIncrement", "value": "invalid"},
            ],
            "action": "confirm"
        }),
    );
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(fields(&a).unwrap(), before);
    assert!(is_open(&a));
    let reply = crate::testing::control_reply(&mut a, "ui.dialog.confirm", json!({"dialog": "preferences"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(a.session.prefs.to_json()["keyboardIncrement"].as_f64(), Some(7.0));
}

/// `ui.inspect` lists the options dialog, `ui.dialog.set` with `"top"` or its id edits and answers it, and requests
/// to `"preferences"` are refused while it is open, so the window's draft stays as it was.
#[test]
fn automation_inspects_edits_and_answers_the_nested_dialog() {
    let mut a = app();
    open(&mut a, Some("Smart Guides"));
    let parent = field(&a, "keyboardIncrement");
    let before = a.session.prefs.to_json()["pixelSnap"].clone();
    let drawing = !before["drawing"].as_bool().unwrap();
    let method = crate::testing::control_reply;
    open_options_dialog(&mut a, "openPixelSnapOptions");

    let inspected = method(&mut a, "ui.inspect", json!({}));
    let child = inspected["result"]["dialogs"].as_array().unwrap().last().unwrap();
    assert_eq!(child["key"], "pixelSnapOptions");
    assert_eq!(child["fields"]["drawing"], before["drawing"]);
    let id = &child["id"];
    let r = method(&mut a, "ui.dialog.set", json!({"dialog": "preferences", "field": "keyboardIncrement", "value": 9}));
    assert_eq!(r["ok"], false, "the parent draft is protected: {r}");
    let r = method(
        &mut a,
        "ui.dialog.set",
        json!({
            "fields": [{"field": "drawing", "value": drawing}, {"field": "keyboardIncrement", "value": 9}], "action": "confirm"
        }),
    );
    assert_eq!(r["ok"], false, "an unknown field refuses the entire edit: {r}");
    let r = method(&mut a, "ui.inspect", json!({}));
    assert_eq!(r["result"]["dialogs"].as_array().unwrap().last().unwrap(), child);

    let r = method(&mut a, "ui.dialog.set", json!({"dialog": id, "field": "drawing", "value": drawing}));
    assert_eq!(r["result"]["fields"]["drawing"], drawing, "{r}");
    let r = method(&mut a, "ui.dialog.set", json!({"fields": [], "action": "cancel"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["dialog"]["id"], *id);
    assert_eq!(a.session.prefs.to_json()["pixelSnap"], before);

    open_options_dialog(&mut a, "openPixelSnapOptions");
    let r = method(&mut a, "ui.dialog.set", json!({"fields": [{"field": "drawing", "value": drawing}], "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["drawing"], drawing);
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["drawing"], drawing);
    assert_eq!(field(&a, "keyboardIncrement"), parent);
    assert!(is_open(&a));
}

/// The parent draft stays open and unchanged until the options dialog closes after accepting OK.
#[test]
fn automation_blocks_preferences_until_accepted_options_close() {
    let mut a = app();
    let ctx = a.ui_ctx.clone().unwrap();
    let saved = a.session.prefs.keyboard_increment;
    let staged = json!(saved + 1.0);
    open(&mut a, Some("Smart Guides"));
    set_field(&mut a, "keyboardIncrement", staged.clone()).unwrap();
    open_options_dialog(&mut a, "openPixelSnapOptions");

    let request = |a: &mut VectorcraftApp, method, params| {
        let (request, _) = craft::automation::ControlRequest::new(method, params);
        let craft::automation::Reply::Done(reply) = crate::control::handle(a, &ctx, &request) else {
            panic!("expected an immediate reply to {method}");
        };
        reply
    };
    let r = request(&mut a, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(options_id(&a).is_none(), "the accepted options dialog cannot receive another request");
    for method in ["ui.dialog.confirm", "ui.dialog.cancel", "ui.dialog.set"] {
        let params = if method == "ui.dialog.set" {
            json!({"dialog": "preferences", "field": "keyboardIncrement", "value": saved + 2.0})
        } else {
            json!({"dialog": "preferences"})
        };
        let r = request(&mut a, method, params);
        assert_eq!(r["ok"], false, "{method}: {r}");
        assert_eq!(field(&a, "keyboardIncrement"), staged);
        assert_eq!(a.session.prefs.keyboard_increment, saved);
    }

    frame(&mut a, &ctx);
    let r = request(&mut a, "ui.dialog.confirm", json!({"dialog": "preferences"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(a.session.prefs.to_json()["keyboardIncrement"], staged);
}

/// OK in Eyedropper Options preserves a staged flag beside the flag it applies in the same tree.
#[test]
fn confirming_eyedropper_options_preserves_a_staged_flag_in_the_same_tree() {
    let mut a = app();
    let mut pick_up = a.session.prefs.to_json()["eyedropper"]["pickUp"].clone();
    let character = !pick_up["character"].as_bool().unwrap();
    let paragraph = !pick_up["paragraph"].as_bool().unwrap();
    open(&mut a, Some("General"));
    set_field(&mut a, "eyedropper", json!({"pickUp": {"character": character}})).unwrap();

    open_options_dialog(&mut a, "openEyedropperOptions");
    pick_up["paragraph"] = json!(paragraph);
    answer_options_dialog(&mut a, Some(("pickUp", pick_up)));
    assert_eq!(a.session.prefs.to_json()["eyedropper"]["pickUp"]["character"], !character);
    assert_eq!(field(&a, "eyedropper")["pickUp"]["character"], character);
    assert_eq!(field(&a, "eyedropper")["pickUp"]["paragraph"], paragraph);

    confirm(&mut a).unwrap();
    let prefs = a.session.prefs.to_json();
    assert_eq!(prefs["eyedropper"]["pickUp"]["character"], character);
    assert_eq!(prefs["eyedropper"]["pickUp"]["paragraph"], paragraph);
}

/// OK with `pickUp: true` turns on every flag, including a flag that a command turned off while the dialog was open.
/// The Preferences draft also records the whole branch.
#[test]
fn confirming_eyedropper_options_applies_a_whole_branch_assignment() {
    let mut a = app();
    a.run("eyedropper.setOptions", json!({"pickUp": true})).unwrap();
    let all_enabled = a.session.prefs.to_json()["eyedropper"]["pickUp"].clone();
    a.run("eyedropper.setOptions", json!({"pickUp": {"paragraph": false}})).unwrap();
    open(&mut a, Some("General"));
    set_field(&mut a, "eyedropper", json!({"pickUp": {"character": false}})).unwrap();
    open_options_dialog(&mut a, "openEyedropperOptions");
    a.run("eyedropper.setOptions", json!({"pickUp": {"character": false}})).unwrap();

    answer_options_dialog(&mut a, Some(("pickUp", json!(true))));
    assert_eq!(a.session.prefs.to_json()["eyedropper"]["pickUp"], all_enabled);
    assert_eq!(field(&a, "eyedropper")["pickUp"], all_enabled);
}

/// An empty object at a boolean flag makes automation confirmation return an error and keeps Eyedropper Options open.
#[test]
fn confirming_eyedropper_options_rejects_an_empty_object_at_a_flag() {
    let mut a = app();
    open(&mut a, Some("General"));
    open_options_dialog(&mut a, "openEyedropperOptions");
    let before = a.session.prefs.to_json()["eyedropper"].clone();
    let ctx = a.ui_ctx.clone().unwrap();
    let w = a.prefs.as_mut().unwrap();
    let id = w.options_asked.as_ref().unwrap().id;
    w.nested.set_json_field(&ctx, id, "pickUp", json!({"character": {}})).unwrap();

    let r = crate::testing::control_reply(&mut a, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], false, "an object at a boolean flag returns an error: {r}");
    assert!(a.prefs.as_ref().unwrap().nested.stack().contains(id));
    assert_eq!(a.session.prefs.to_json()["eyedropper"], before);
}

/// OK in Preferences applies its staged field and keeps a later command's edit of the field the options dialog applied.
#[test]
fn confirming_preferences_preserves_a_later_edit_to_an_applied_option() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "pixelSnap", "value": {"moving": true, "drawing": true}})).unwrap();
    open(&mut a, Some("Smart Guides"));
    let r = crate::testing::control_reply(&mut a, "ui.dialog.set", json!({"field": "pixelSnap", "value": {"moving": false}}));
    assert_eq!(r["ok"], true, "{r}");

    open_options_dialog(&mut a, "openPixelSnapOptions");
    answer_options_dialog(&mut a, Some(("drawing", json!(false))));
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["moving"], true, "Moving is still staged");
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["drawing"], false, "Drawing applies immediately");
    assert_eq!(field(&a, "pixelSnap")["moving"], false);
    assert_eq!(field(&a, "pixelSnap")["drawing"], false);
    a.run("prefs.set", json!({"key": "pixelSnap", "value": {"drawing": true}})).unwrap();
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["moving"], false);
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["drawing"], true);
}

/// `ui.dialog.confirm` gives an options dialog open over the window its OK and leaves Preferences open. The options
/// it set then win over a pending Reset All Preferences, which still resets the other settings.
#[test]
fn an_options_dialog_takes_automation_and_wins_over_a_pending_reset() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "keyboardIncrement", "value": 5})).unwrap();
    a.run("prefs.set", json!({"key": "pixelSnap", "value": {"moving": false}})).unwrap();
    let on = a.session.prefs.to_json()["pixelSnap"]["drawing"].as_bool().expect("a flag");
    open(&mut a, Some("Smart Guides"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    open_options_dialog(&mut a, "openPixelSnapOptions");
    let r = crate::testing::control_reply(&mut a, "ui.dialog.set", json!({"field": "keyboardIncrement", "value": 9}));
    assert_eq!(r["ok"], false, "the window's fields wait for the dialog: {r}");
    let ctx = a.ui_ctx.clone().expect("a window context");
    let mut w = a.prefs.take().expect("Preferences is open");
    let id = w.options_asked.as_ref().expect("an options dialog is open").id;
    w.nested.set_json_fields(&ctx, id, &[("drawing".to_string(), json!(!on))]).expect("the dialog takes the value");
    a.prefs = Some(w);
    let r = crate::testing::control_reply(&mut a, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(is_open(&a), "Preferences stays open");
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["drawing"], json!(!on), "OK in the dialog sets the option");
    frame(&mut a, &ctx);
    assert!(options_id(&a).is_none(), "the dialog closes");
    confirm(&mut a).unwrap();
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["drawing"], json!(!on), "the dialog's option wins over the reset");
    assert_eq!(a.session.prefs.to_json()["pixelSnap"]["moving"], Prefs::default().to_json()["pixelSnap"]["moving"]);
    assert_eq!(a.session.prefs.keyboard_increment, Prefs::default().keyboard_increment, "the reset applies to the rest");
}

/// OK in an options dialog keeps the field it changed over a pending Reset All Preferences, even when a command set the
/// same value while the dialog was open, so its OK changes no live option. The other fields still reset.
#[test]
fn an_options_dialog_clears_a_pending_reset_for_a_field_already_set() {
    let mut a = app();
    a.run("prefs.set", json!({"key": "pixelSnap", "value": {"drawing": true, "moving": false}})).unwrap();
    open(&mut a, Some("Smart Guides"));
    reset_preferences(&mut a, PromptChoice::Proceed);
    open_options_dialog(&mut a, "openPixelSnapOptions");
    a.run("prefs.set", json!({"key": "pixelSnap", "value": {"drawing": false}})).unwrap();
    let live = a.session.prefs.to_json()["pixelSnap"].clone();

    answer_options_dialog(&mut a, Some(("drawing", json!(false))));
    assert_eq!(a.session.prefs.to_json()["pixelSnap"], live, "the dialog leaves the live options unchanged");
    confirm(&mut a).unwrap();

    let prefs = a.session.prefs.to_json();
    assert_eq!(prefs["pixelSnap"]["drawing"], false, "the accepted value survives the reset");
    assert_eq!(prefs["pixelSnap"]["moving"], Prefs::default().to_json()["pixelSnap"]["moving"], "the other field still resets");
}

/// The start arrow's switch is in the Control bar. A search of the window finds it there: the button of its row selects
/// the Width tool, shows the bar and closes the window. While the window holds a change to apply, the button is disabled
/// and its help says what to do first; Apply enables it.
#[test]
fn a_search_leads_to_the_start_arrow_switch_in_the_control_bar() {
    use egui::accesskit::Role;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    for changed in [false, true] {
        let mut a = app();
        a.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        a.ui.control_bar = false;
        a.ui.control_bar_hidden_groups = ["toolOptions".to_string()].into();
        let tool = a.session.tool_id().to_string();
        let other = !a.session.prefs.select_newly_drawn_objects;
        open(&mut a, Some("Selection & Anchor Display"));
        if changed {
            set_field(&mut a, "selectNewlyDrawnObjects", json!(other)).unwrap();
        }
        assert!(named(&settled_tree(&mut a), "Show in the Control Bar", Role::Button).is_empty(), "the page has no row for it before a search");
        set_field(&mut a, "__search", json!("start arrow")).unwrap();
        let (button, _) = the_control(&mut a, "Show in the Control Bar", Role::Button);
        let state = |a: &mut VectorcraftApp| {
            let tree = settled_tree(a);
            let disabled = tree.nodes.iter().any(|(id, node)| *id == button && node.is_disabled());
            let says = |node: &egui::accesskit::Node| {
                [node.label(), node.value(), node.description()].into_iter().flatten().any(|t| t.contains("choose Apply"))
            };
            (disabled, tree.nodes.iter().any(|(_, node)| says(node)))
        };
        assert_eq!(state(&mut a), (changed, changed), "the button is disabled, with the next step in its help, only while a change waits");
        if changed {
            act(&mut a, button, egui::accesskit::Action::Click);
            app_tree(&mut a, vec![]);
            assert_eq!((a.session.tool_id(), a.ui.control_bar, is_open(&a)), (tool.as_str(), false, true), "nothing changes behind the window");
            let (apply, _) = the_control(&mut a, "Apply", Role::Button);
            act(&mut a, apply, egui::accesskit::Action::Click);
            assert_eq!(state(&mut a), (false, false), "Apply leaves nothing to apply");
            assert_eq!(a.session.prefs.select_newly_drawn_objects, other);
        }
        act(&mut a, button, egui::accesskit::Action::Click);
        app_tree(&mut a, vec![]);
        assert_eq!(a.session.tool_id(), "width", "{}", a.ui.status);
        assert!(a.ui.control_bar);
        assert!(!is_open(&a), "the window closes on the way there");
        assert!(names(&settled_tree(&mut a)).iter().any(|name| name == "Start Arrow"), "the bar shows the switch");
    }
}

/// Translators get the help of a setting that is in the Control bar from the scan of the sources.
#[test]
fn the_help_of_a_setting_elsewhere_is_listed_for_translation() {
    let literals = crate::i18n::tests::tl_literals();
    let help = model::ELSEWHERE.iter().flat_map(|elsewhere| [elsewhere.place, elsewhere.off, elsewhere.unapplied]);
    let missing: Vec<&str> = help.filter(|text| !literals.contains(*text)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

/// With no document, the Control bar can't show the switch: the search still finds it, and its button is disabled.
#[test]
fn the_start_arrow_button_is_disabled_with_no_document() {
    use egui::accesskit::Role;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut a = app();
    open(&mut a, Some("Selection & Anchor Display"));
    settled_tree(&mut a);
    set_field(&mut a, "__search", json!("start arrow")).unwrap();
    let (button, _) = the_control(&mut a, "Show in the Control Bar", Role::Button);
    let tree = settled_tree(&mut a);
    assert!(tree.nodes.iter().any(|(id, node)| *id == button && node.is_disabled()));
}

/// OK in an options dialog with the values it opened with runs nothing; OK with a changed value runs its command once.
#[test]
fn an_options_dialog_runs_nothing_when_its_values_are_unchanged() {
    let mut a = app();
    open(&mut a, Some("General"));
    let runs = |a: &VectorcraftApp| a.session.journal_for_action(0).iter().filter(|(id, _)| id == "object.pathfinder.options").count();
    let before = runs(&a);
    let current = a.session.prefs.to_json()["pathfinder"]["removeRedundantPoints"].clone();
    open_options_dialog(&mut a, "openPathfinderOptions");
    answer_options_dialog(&mut a, Some(("removeRedundantPoints", current.clone())));
    assert_eq!(runs(&a), before, "OK with the opening values runs nothing");
    open_options_dialog(&mut a, "openPathfinderOptions");
    answer_options_dialog(&mut a, Some(("removeRedundantPoints", json!(!current.as_bool().expect("a flag")))));
    assert_eq!(runs(&a), before + 1, "OK with a changed value runs the command once");
}

/// File Handling › Warn When Type Runs Over an Artboard's Edge (#3784): off by default, a row of the
/// File Handling page, and OK turns an export's warning about type cut off at the edge on and off.
#[test]
fn warn_type_over_artboard_edge_turns_the_export_warning_on_and_off() {
    let mut a = app();
    a.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let long = "This line is much too long for a 300 pt wide artboard";
    a.run("text.create", json!({"x": 20, "y": 100, "text": long, "size": 24})).unwrap();
    let warns = |a: &mut VectorcraftApp| {
        let v = a.run("document.export", json!({"format": "png"})).unwrap();
        v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).any(|w| w.contains("runs over the edge of its artboard"))
    };
    assert!(!a.session.prefs.warn_type_over_artboard_edge, "off by default");
    assert!(!warns(&mut a));
    for on in [true, false] {
        open(&mut a, Some("File Handling"));
        assert_eq!(page(&a), Some("File Handling"));
        assert_eq!(row_state(&mut a, "warnTypeOverArtboardEdge").map(|(enabled, _)| enabled), Some(true), "the row shows");
        built_row(&mut a, "warnTypeOverArtboardEdge", |row| assert_eq!(row.label, "Warn When Type Runs Over an Artboard's Edge"));
        set_field(&mut a, "warnTypeOverArtboardEdge", json!(on)).unwrap();
        confirm(&mut a).unwrap();
        assert_eq!(a.session.prefs.warn_type_over_artboard_edge, on);
        assert_eq!(warns(&mut a), on, "on: {on}");
    }
}
