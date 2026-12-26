//! Headless frames of the Stroke panel's width profile library: the ≡ menu's Add to Profiles…,
//! Delete Profile and Reset Profiles, and the Profile select listing saved profiles and disabled
//! while the strokes draw with a brush.

// PLAN: the name dialog is read through assumed `DialogHost::open_dialogs()` entries with an `id` (hub-w1).

use craft::ui::runtime::commands::CommandStates;
use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_doc::WidthProfile;

use crate::tests::panel_harness::Panel;
// PLAN: assumed path of object-panels-w8's `Panel` harness (op.A15).
use super::tests_appearance::run;
use super::*;

fn app_with_line() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    run(&mut app, "shape.line", json!({"x1": 10, "y1": 100, "x2": 150, "y2": 100}));
    app
}

fn panel() -> Panel {
    Panel::new(app_with_line(), stroke::show)
}

fn custom() -> WidthProfile {
    WidthProfile { points: vec![(0.0, 0.3, 0.3), (0.6, 1.4, 1.4), (1.0, 0.0, 0.0)] }
}

/// Give the selected line `p` as its variable width.
fn set_profile(app: &mut VectorcraftApp, p: WidthProfile) {
    app.session
        .edit("Width", |d, sel| {
            let id = sel.objects[0];
            d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(p);
            Ok(())
        })
        .unwrap();
}

fn profile_points(app: &VectorcraftApp) -> Option<Vec<(f64, f64, f64)>> {
    current_stroke(app).and_then(|s| s.profile).map(|p| p.points)
}

/// Runs the ≡ menu row of command `id` the way the menu does: only when its state is enabled.
fn menu_row(app: &mut VectorcraftApp, id: &str) {
    let mut states = CommandStates::new();
    stroke::menu_states(app, &mut states);
    let rows = stroke::menu_rows(app);
    let command = rows
        .iter()
        .find_map(|r| match r {
            craft::ui::menu::PanelRow::Command(c) if c.id == id => Some(c.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no menu row {id}"));
    assert!(states.get(&command).is_some_and(|s| s.is_enabled()), "{id} is disabled");
    app.run(&command.id, command.params).unwrap();
}

#[test]
fn menu_saves_deletes_and_resets_profiles() {
    let panel = panel();
    set_profile(&mut panel.app(), custom());
    menu_row(&mut panel.app(), "ui.paramDialog");
    // A name dialog (OK runs stroke.widthProfile.add).
    let mut app = panel.app();
    let id = crate::tests::picks::open_dialogs(&app).first().map(|d| d.id).expect("name dialog");
    crate::tests::picks::answer_dialog(&mut app, id, &[("name", json!("Mine"))], true);
    assert_eq!(app.session.prefs.width_profiles[0].name, "Mine");
    // Saved profiles don't trip the Preferences dialog, which only edits preferences.
    crate::prefs_dialog::open(&mut app, None);
    crate::prefs_dialog::confirm(&mut app).unwrap();
    assert_eq!(app.session.prefs.width_profiles.len(), 1);

    // Delete Profile removes the selected stroke's saved profile; the stroke keeps its widths.
    menu_row(&mut app, "stroke.widthProfile.delete");
    assert!(app.session.prefs.width_profiles.is_empty());
    assert_eq!(profile_points(&app), Some(custom().points));

    run(&mut app, "stroke.widthProfile.add", json!({"name": "A"}));
    menu_row(&mut app, "stroke.widthProfile.reset");
    assert!(app.session.prefs.width_profiles.is_empty());
}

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

/// Is the Profile select disabled for the stroke the panels show?
fn dimmed(panel: &Panel) -> bool {
    let mut app = panel.app();
    let st = current_stroke(&app);
    stroke::brush_keeps_size(&mut app, st.as_ref()).is_some()
}

/// The rows the Profile select lists after a click on it.
fn listed(panel: &mut Panel) -> Vec<&'static str> {
    panel.frame();
    if panel.enabled("Profile") {
        panel.click("Profile");
    }
    let out = WidthProfile::PRESETS.iter().map(|p| p.label).filter(|l| panel.shows(l)).collect();
    panel.key(Key::Escape, Modifiers::NONE);
    out
}

/// While the Live Paint Bucket is active, the select follows the stroke the bucket paints with,
/// not a selected line that draws with a brush.
#[test]
fn the_live_paint_bucket_stroke_decides_whether_the_dropdown_is_dimmed() {
    let mut panel = panel();
    let id = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "brush.apply", json!({"ids": [id], "name": "Bristle Round"}));
    assert!(dimmed(&panel));
    panel.app().session.select_tool("livePaintBucket", Default::default()).unwrap();
    assert!(current_stroke(&panel.app()).is_some_and(|s| s.brush.is_none()), "the bucket's stroke has no brush");
    assert!(!dimmed(&panel));
    assert_eq!(listed(&mut panel).len(), WidthProfile::PRESETS.len());
}

/// With an Appearance panel stroke row active, the select follows that row: a brushed row below
/// a plain top stroke dims it, and the plain row does not.
#[test]
fn the_active_stroke_row_decides_whether_the_dropdown_is_dimmed() {
    let mut panel = panel();
    let id = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "brush.apply", json!({"ids": [id], "name": "Bristle Round"}));
    run(&mut panel.app(), "appearance.addStroke", json!({}));
    let items = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.items.clone();
    let rows: Vec<(usize, bool)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| if let vectorcraft_doc::AppearanceItem::Stroke(s) = it { Some((i, s.brush.is_some())) } else { None })
        .collect();
    let [(lower, true), (top, false)] = rows[..] else { panic!("{rows:?}") };
    assert!(!dimmed(&panel), "the top stroke has no brush");
    run(&mut panel.app(), "appearance.setActiveItem", json!({"index": lower}));
    assert!(dimmed(&panel));
    assert_eq!(listed(&mut panel), Vec::<&str>::new());
    run(&mut panel.app(), "appearance.setActiveItem", json!({"index": top}));
    assert!(!dimmed(&panel));
}

/// A selected group with a brushed stroke of its own dims the select: the panel shows the group's
/// stroke, which the list edits, not its members' plain strokes.
#[test]
fn a_groups_own_brushed_stroke_dims_the_dropdown() {
    let mut panel = panel();
    let a = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "shape.line", json!({"x1": 10, "y1": 150, "x2": 150, "y2": 150}));
    let b = panel.app().session.active().unwrap().selection.objects[0].0;
    let g = run(&mut panel.app(), "object.group", json!({"ids": [a, b]}))["id"].as_u64().unwrap();
    run(&mut panel.app(), "appearance.addStroke", json!({"ids": [g]}));
    panel
        .app()
        .session
        .edit("Brush", |d, _| {
            d.node_mut(vectorcraft_doc::NodeId(g)).unwrap().appearance.stroke_mut().unwrap().brush = Some("Bristle Round".into());
            Ok(())
        })
        .unwrap();
    run(&mut panel.app(), "select.set", json!({"ids": [g]}));
    assert!(current_stroke(&panel.app()).is_some_and(|s| s.brush.is_some()), "the panel shows the group's own stroke");
    assert!(dimmed(&panel));
    assert_eq!(listed(&mut panel), Vec::<&str>::new());
}

/// A selection change with no edit between decides whether the select is dimmed: from a brushed
/// line to a plain one and back.
#[test]
fn selecting_another_object_without_an_edit_updates_the_dimming() {
    let panel = panel();
    let a = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "shape.line", json!({"x1": 10, "y1": 150, "x2": 150, "y2": 150}));
    let b = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "brush.apply", json!({"ids": [a], "name": "Bristle Round"}));
    run(&mut panel.app(), "select.set", json!({"ids": [a]}));
    assert!(dimmed(&panel));
    run(&mut panel.app(), "select.set", json!({"ids": [b]}));
    assert!(!dimmed(&panel), "the plain line follows a profile");
    run(&mut panel.app(), "select.set", json!({"ids": [a]}));
    assert!(dimmed(&panel));
}

/// The Flip Along and Flip Across buttons beside a dimmed select do not flip a brushed stroke's
/// profile, which does not change what the stroke draws.
#[test]
fn flip_buttons_leave_a_brushed_strokes_profile_alone() {
    let mut panel = panel();
    set_profile(&mut panel.app(), custom());
    panel.frame();
    panel.click("Flip Along");
    let flipped = profile_points(&panel.app());
    assert_ne!(flipped, Some(custom().points), "Flip Along flips a plain stroke's profile");
    let id = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "brush.apply", json!({"ids": [id], "name": "Bristle Round"}));
    panel.frame();
    assert!(dimmed(&panel));
    assert!(!panel.enabled("Flip Along") && !panel.enabled("Flip Across"), "the buttons are off on a brushed stroke");
    let before = profile_points(&panel.app());
    assert!(before.is_some());
}

/// With several objects selected, the select is dimmed only while every one of their strokes
/// draws with a brush: a profile still changes the strokes without one. A brush name the
/// document's brushes lack draws a plain stroke, which follows the profile.
#[test]
fn mixed_selection_dims_the_dropdown_only_when_every_stroke_has_a_brush() {
    let mut panel = panel();
    let a = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "shape.line", json!({"x1": 10, "y1": 150, "x2": 150, "y2": 150}));
    let b = panel.app().session.active().unwrap().selection.objects[0].0;
    run(&mut panel.app(), "brush.apply", json!({"ids": [a], "name": "Bristle Round"}));
    // The first selected object is the brushed one, whose stroke the panel shows.
    run(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
    assert!(current_stroke(&panel.app()).and_then(|s| s.brush).is_some());
    assert!(!dimmed(&panel));
    assert_eq!(listed(&mut panel).len(), WidthProfile::PRESETS.len());

    run(&mut panel.app(), "brush.apply", json!({"ids": [b], "name": "Bristle Round"}));
    run(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
    assert!(dimmed(&panel));
    assert_eq!(listed(&mut panel), Vec::<&str>::new());

    // The shown stroke is uniform and the other has a profile: Uniform still removes it.
    let edit = |panel: &Panel, f: &dyn Fn(&mut vectorcraft_doc::Appearance)| {
        panel
            .app()
            .session
            .edit("Edit", |d, _| {
                f(&mut d.node_mut(vectorcraft_doc::NodeId(b)).unwrap().appearance);
                Ok(())
            })
            .unwrap();
    };
    edit(&panel, &|ap| ap.stroke_mut().unwrap().profile = Some(custom()));
    assert_eq!(current_stroke(&panel.app()).and_then(|s| s.profile), None);
    assert_eq!(listed(&mut panel), ["Uniform"]);
    panel.click("Profile");
    panel.click("Uniform");
    let node = |panel: &Panel| panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(b)).unwrap().clone();
    assert_eq!(node(&panel).appearance.stroke().unwrap().profile, None, "Uniform reset the other stroke");

    edit(&panel, &|ap| ap.stroke_mut().unwrap().brush = Some("No Such Brush".into()));
    assert!(!dimmed(&panel));

    // An object without a stroke item takes a plain stroke from a profile.
    edit(&panel, &|ap| ap.items.retain(|i| !matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_))));
    assert!(node(&panel).appearance.stroke().is_none());
    assert!(!dimmed(&panel));
    assert_eq!(listed(&mut panel).len(), WidthProfile::PRESETS.len());
}

#[test]
fn every_arrowhead_preview_draws_its_head() {
    use vectorcraft_doc::Arrowhead;
    // Rendered on transparent: the head adds ink to its half of the preview.
    let ink = |a: Option<Arrowhead>, start: bool| {
        let d = stroke::arrow_doc(a, start, 56.0, 22.0).unwrap();
        let img = vectorcraft_render::Renderer::new().render_region(&d, craft_geom::Rect::new(0.0, 0.0, 56.0, 22.0), 2.0, false);
        let xs = if start { 0..56 } else { 56..112 };
        xs.flat_map(|x| (0..44).map(move |y| (x, y))).filter(|&(x, y)| img.pixel(x, y)[3] > 64).count()
    };
    let plain = (ink(None, false), ink(None, true));
    for a in Arrowhead::ALL {
        assert!(ink(Some(a.clone()), false) > plain.0 + 20, "{a:?} at the end");
        assert!(ink(Some(a.clone()), true) > plain.1 + 20, "{a:?} at the start");
    }
    // So does a custom head: a 4 × 4 square behind its tip.
    let pts = [(0.0, -2.0), (4.0, -2.0), (4.0, 2.0), (0.0, 2.0)].map(|(x, y)| craft_geom::Point::new(x, y));
    let square = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, true));
    let custom = Arrowhead::Custom(std::sync::Arc::new(vectorcraft_doc::CustomArrowhead::new("Square".into(), square)));
    assert!(ink(Some(custom.clone()), false) > plain.0 + 20);
    assert!(ink(Some(custom), true) > plain.1 + 20);
}

#[test]
fn a_long_custom_arrowhead_preview_fits_in_its_box() {
    use vectorcraft_doc::Arrowhead;
    // 40 units long and 4 wide, reaching 4 units past its tip.
    let pts = [(-4.0, -2.0), (36.0, -2.0), (36.0, 2.0), (-4.0, 2.0)].map(|(x, y)| craft_geom::Point::new(x, y));
    let bar = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, true));
    // 120 units across: smaller than the smallest head weight can draw it.
    let pts = [(0.0, -60.0), (4.0, -60.0), (4.0, 60.0), (0.0, 60.0)].map(|(x, y)| craft_geom::Point::new(x, y));
    let wall = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, true));
    let heads = [bar, wall].map(|p| Arrowhead::Custom(std::sync::Arc::new(vectorcraft_doc::CustomArrowhead::new("Bar".into(), p))));
    for (head, start) in heads.iter().flat_map(|h| [(h, false), (h, true)]) {
        let d = stroke::arrow_doc(Some(head.clone()), start, 56.0, 22.0).unwrap();
        // Rendered well beyond the 56 × 22 pt box, at 1 pixel a point: all the ink is inside it.
        let img = vectorcraft_render::Renderer::new().render_region(&d, craft_geom::Rect::new(-100.0, -50.0, 156.0, 72.0), 1.0, false);
        let ink: Vec<(u32, u32)> = (0..256).flat_map(|x| (0..122).map(move |y| (x, y))).filter(|&(x, y)| img.pixel(x, y)[3] > 64).collect();
        assert!(ink.len() > 40, "start {start}: the line and head draw");
        let outside: Vec<&(u32, u32)> = ink.iter().filter(|&&(x, y)| !(100..156).contains(&x) || !(50..72).contains(&y)).collect();
        assert!(outside.is_empty(), "start {start}: {} pixels outside the box, e.g. {:?}", outside.len(), outside.first());
    }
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

/// Where the open Profile list paints `name` inside the row of that name, and whether each run is cut.
/// The closed control may paint the same name.
fn names_in_row(panel: &Panel, name: &str) -> Vec<(egui::Rect, bool)> {
    let row = panel.rect(name);
    panel.painted_runs(name).into_iter().filter(|(at, _, _)| row.contains(at.center())).map(|(at, _, cut)| (at, cut)).collect()
}

/// A saved name too long for the list ends in an ellipsis inside its row, and a rest on the row shows it whole.
#[test]
fn dropdown_cuts_a_long_saved_name_and_shows_it_whole_on_hover() {
    use craft::ui::contract::Role;
    let mut app = app_with_line();
    set_profile(&mut app, custom());
    let name = "Tapered ribbon with a late swell ".repeat(4).trim_end().to_owned();
    run(&mut app, "stroke.widthProfile.add", json!({"name": name}));
    let mut panel = Panel::new(app, stroke::profile_select);
    panel.click_role("Profile", Role::COMBO_BOX);
    let (row, window) = (panel.rect(&name), panel.ctx().content_rect());
    assert!(row.width() < window.width() / 2.0, "the list does not grow with the name: {row:?} in {window:?}");
    let shown = names_in_row(&panel, &name);
    let [(at, true)] = shown.as_slice() else { panic!("the row shows the name once, cut: {shown:?}") };
    assert!(row.contains_rect(*at), "the cut name stays inside its row: {at:?} in {row:?}");
    panel.hover(&name);
    panel.advance(craft::ui::contract::tooltip::DELAY);
    panel.frame();
    panel.frame();
    let runs = panel.painted_runs(&name);
    assert!(runs.iter().any(|(at, clip, cut)| !cut && clip.contains_rect(*at)), "a rest on the row shows the whole name: {runs:?}");
}

#[test]
fn dropdown_footer_manages_profiles_and_confirms_reset() {
    use craft::ui::contract::Role;
    use craft::ui::dialog::StackDialog as _;

    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 400, "height": 400})).unwrap();
    let id = session.execute("shape.rectangle", &serde_json::json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    session.execute("stroke.set", &serde_json::json!({"weight": 6.0, "profile": "taperStart"})).unwrap();

    let app = crate::VectorcraftApp::new(session, Default::default());
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::stroke::profile_select);

    assert!(panel.rect("Profile").width() <= 165.0, "closed dropdown shrinks to compact width: {:?}", panel.rect("Profile"));
    panel.click_role("Profile", Role::COMBO_BOX);
    assert!(!panel.shows("Flip Along"), "Flip Along button is not shown inside the dropdown");
    assert!(!panel.shows("Flip Across"), "Flip Across button is not shown inside the dropdown");
    assert!(panel.shows("Add to Profiles"), "dropdown shows Add to Profiles footer button");
    assert!(panel.shows("Delete Profile"), "dropdown shows Delete Profile footer button");
    assert!(panel.shows("Reset Profiles"), "dropdown shows Reset Profiles footer button");
    assert!(!panel.enabled("Delete Profile"), "a built-in profile can't be deleted");
    assert!(
        panel.rect("Reset Profiles").left() >= panel.rect("Delete Profile").right() - 0.5
            && panel.rect("Delete Profile").left() >= panel.rect("Add to Profiles").right() - 0.5,
        "Reset Profiles sits rightmost in the footer"
    );
    assert!(panel.rect("Wave").width() <= 165.0, "dropdown shrinks to fit its items: {:?}", panel.rect("Wave"));

    // Selecting Uniform disables Delete Profile; Uniform cannot be deleted.
    panel.click("Uniform");
    panel.click_role("Profile", Role::COMBO_BOX);
    assert!(!panel.enabled("Delete Profile"), "Uniform profile cannot be deleted");

    // Custom profile: Add to Profiles asks for a name and saves the profile under it, and the dropdown shows
    // the saved name beside its thumbnail.
    panel.app().session.execute("stroke.widthPoint.set", &serde_json::json!({"id": id, "t": 0.35, "left": 12.0, "right": 3.0})).unwrap();
    panel.frame();
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Custom"));
    panel.click("Add to Profiles");
    assert!(panel.app().session.prefs.width_profiles.is_empty(), "Add to Profiles saves nothing before the name is given");
    {
        let mut app = panel.app();
        let dialog = crate::tests::picks::open_dialogs(&app).first().map(|d| d.id).expect("Add to Profiles asks for a name");
        crate::tests::picks::answer_dialog(&mut app, dialog, &[("name", serde_json::json!("Ribbon"))], true);
    }
    panel.frame();
    let saved_label = panel.app().session.profile_entries().find(|e| !e.built_in).map(|e| e.label.to_owned()).unwrap();
    assert_eq!(saved_label, "Ribbon", "the profile is saved under the name given");
    // The name dialog may have closed the list on taking focus; the checks below read the open list.
    if !panel.shows("Reset Profiles") {
        panel.click_role("Profile", Role::COMBO_BOX);
    }
    assert!(panel.enabled("Delete Profile"), "the saved profile the stroke uses can be deleted");
    let (saved_names, built_in_names) = (names_in_row(&panel, &saved_label), names_in_row(&panel, "Wave"));
    let ([(saved_name, false)], [(built_in_name, false)]) = (saved_names.as_slice(), built_in_names.as_slice()) else {
        panic!("each row shows its profile's name once and whole: {saved_names:?} {built_in_names:?}");
    };
    assert!((saved_name.left() - built_in_name.left()).abs() < 0.5, "saved and built-in names line up: {saved_name:?} {built_in_name:?}");

    // No three-dot menu buttons appear next to any profile row.
    assert!(!panel.shows("More (Uniform)"));
    assert!(!panel.shows("More (Wave)"));
    assert!(!panel.shows(&format!("More ({saved_label})")));

    // Clicking Reset Profiles closes the dropdown and opens the confirmation prompt ("Do you want to reset profiles?").
    panel.click("Reset Profiles");
    assert!(!panel.shows("Add to Profiles"), "dropdown closes when confirmation prompt opens");
    let ctx = panel.ctx().clone();
    {
        let mut app = panel.app();
        let (message, _, command) = crate::dialogs::confirm::open_question(&app).expect("reset confirmation is open");
        assert_eq!(message, "Do you want to reset profiles?");
        assert_eq!(command, "stroke.widthProfile.reset");
        app.dialogs().unwrap().with(|host| {
            let qid = host.get::<crate::dialogs::confirm::Question>().expect("reset confirmation is open").id();
            assert!(host.cancel_by_id(&ctx, qid));
        });
        crate::dialogs::confirm::pump(&mut app, &ctx);
        assert!(app.session.profile_entries().any(|e| !e.built_in), "cancelling reset preserves profiles");
    }

    // Confirming OK executes the reset.
    panel.click_role("Profile", Role::COMBO_BOX);
    panel.click("Reset Profiles");
    let mut app = panel.app();
    app.dialogs().unwrap().with(|host| {
        let qid = host.get::<crate::dialogs::confirm::Question>().expect("reset confirmation is open").id();
        host.set_json_field(&ctx, qid, "choice", serde_json::json!("proceed")).unwrap();
        assert!(host.confirm_by_id(&ctx, qid));
    });
    crate::dialogs::confirm::pump(&mut app, &ctx);
    assert!(app.session.profile_entries().all(|e| e.built_in), "Reset Profiles clears saved presets");
}

#[test]
fn dropdown_row_menu_deletes_saved_profiles_only() {
    use craft::ui::contract::Role;

    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 400, "height": 400})).unwrap();
    let id = session.execute("shape.rectangle", &serde_json::json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    session.execute("stroke.set", &serde_json::json!({"weight": 6.0})).unwrap();
    session.execute("stroke.widthPoint.set", &serde_json::json!({"id": id, "t": 0.35, "left": 12.0, "right": 3.0})).unwrap();
    session.execute("stroke.widthProfile.add", &serde_json::json!({"name": "Mine"})).unwrap();

    let app = crate::VectorcraftApp::new(session, Default::default());
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::stroke::profile_select);
    panel.click_role("Profile", Role::COMBO_BOX);

    // A built-in row offers no Delete Profile.
    for built_in in ["Uniform", "Wave"] {
        panel.secondary_click(built_in);
        assert!(!panel.shows_role("Delete Profile", Role::MENU_ITEM), "{built_in} can't be deleted");
    }

    // A saved row's menu deletes it.
    panel.secondary_click("Mine");
    assert!(panel.shows_role("Delete Profile", Role::MENU_ITEM), "a saved profile offers Delete Profile");
    panel.click_menu_item("Delete Profile");
    assert!(!panel.app().session.profile_entries().any(|e| e.id == "Mine"), "the saved profile is deleted");
    assert!(panel.app().session.profile_entries().any(|e| e.id == "wave"), "the built-ins stay");
}

/// A saved row's menu offers Rename…, which opens a field over the row; Enter renames the profile in the library. A
/// built-in row offers no Rename…, and a name the library refuses leaves the profile as it was.
#[test]
fn dropdown_row_menu_renames_saved_profiles_only() {
    use craft::ui::contract::Role;

    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 400, "height": 400})).unwrap();
    let id = session.execute("shape.rectangle", &serde_json::json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    session.execute("stroke.set", &serde_json::json!({"weight": 6.0})).unwrap();
    session.execute("stroke.widthPoint.set", &serde_json::json!({"id": id, "t": 0.35, "left": 12.0, "right": 3.0})).unwrap();
    session.execute("stroke.widthProfile.add", &serde_json::json!({"name": "Other"})).unwrap();
    session.execute("stroke.widthPoint.set", &serde_json::json!({"id": id, "t": 0.35, "left": 2.0, "right": 9.0})).unwrap();
    session.execute("stroke.widthProfile.add", &serde_json::json!({"name": "Mine"})).unwrap();

    let app = crate::VectorcraftApp::new(session, Default::default());
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::stroke::profile_select);
    let saved = |panel: &crate::tests::panel_harness::Panel| -> Vec<String> {
        panel.app().session.prefs.width_profiles.iter().map(|p| p.name.clone()).collect()
    };
    panel.click_role("Profile", Role::COMBO_BOX);

    panel.secondary_click("Wave");
    assert!(!panel.shows_role("Rename…", Role::MENU_ITEM), "a built-in can't be renamed");
    panel.key(Key::Escape, Modifiers::NONE);

    // A taken name is refused, and the profile keeps its name.
    if !panel.shows("Mine") {
        panel.click_role("Profile", Role::COMBO_BOX);
    }
    panel.secondary_click("Mine");
    panel.click_menu_item("Rename…");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("Other");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(saved(&panel), ["Other", "Mine"], "a taken name is refused");
    let status = panel.app().ui.status.clone();
    assert!(status.contains("already called Other"), "the status bar says why: {status}");
    // The arrow keys preview the row with that name as before.
    if !panel.shows("Mine") {
        panel.click_role("Profile", Role::COMBO_BOX);
    }
    panel.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Other"), "a refused rename leaves the keys alone");
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Mine"));

    if !panel.shows("Mine") {
        panel.click_role("Profile", Role::COMBO_BOX);
    }
    panel.secondary_click("Mine");
    assert!(panel.shows_role("Rename…", Role::MENU_ITEM), "a saved profile offers Rename…");
    panel.click_menu_item("Rename…");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("Ribbon");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(saved(&panel), ["Other", "Ribbon"], "Enter renames the saved profile");
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Ribbon"), "the stroke's profile shows its new name");

    // Renaming a profile the stroke doesn't use leaves the stroke and the document alone.
    let undo_depth = panel.app().session.doc().unwrap().history.undo.len();
    if !panel.shows("Other") {
        panel.click_role("Profile", Role::COMBO_BOX);
    }
    panel.secondary_click("Other");
    panel.click_menu_item("Rename…");
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Ribbon"), "opening the field previews nothing");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("Lace");
    panel.key(Key::Space, Modifiers::NONE);
    panel.type_text(" Edge");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(saved(&panel), ["Lace Edge", "Ribbon"]);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Ribbon"), "the Enter that renames applies nothing");
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Ribbon"), "leaving the list applies nothing");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo_depth, "renaming records no undo step");

    // Enter on an unchanged name ends the rename and applies nothing; the arrow keys then step the list again.
    if !panel.shows("Lace Edge") {
        panel.click_role("Profile", Role::COMBO_BOX);
    }
    panel.secondary_click("Lace Edge");
    panel.click_menu_item("Rename…");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(saved(&panel), ["Lace Edge", "Ribbon"]);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Ribbon"), "an unchanged name applies nothing");
    assert!(panel.shows("Lace Edge"), "the list stays open");
    panel.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Wave"), "the arrow keys preview rows again");
}

#[test]
fn dropdown_rows_drag_to_a_new_place_below_uniform() {
    use craft::ui::contract::Role;
    use egui::{Modifiers, pos2};

    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 400, "height": 400})).unwrap();
    let id = session.execute("shape.rectangle", &serde_json::json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    session.execute("stroke.set", &serde_json::json!({"weight": 6.0})).unwrap();
    session.execute("stroke.widthPoint.set", &serde_json::json!({"id": id, "t": 0.35, "left": 12.0, "right": 3.0})).unwrap();
    session.execute("stroke.widthProfile.add", &serde_json::json!({"name": "Mine"})).unwrap();
    let order = |panel: &mut crate::tests::panel_harness::Panel| panel.app().session.profile_entries().map(|e| e.id.to_owned()).collect::<Vec<_>>();

    let app = crate::VectorcraftApp::new(session, Default::default());
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::stroke::profile_select);
    let open = |panel: &mut crate::tests::panel_harness::Panel| {
        if !panel.shows("Lens") {
            panel.click_role("Profile", Role::COMBO_BOX);
        }
    };

    // Uniform's row does not drag, and nothing lands above it.
    open(&mut panel);
    let first = order(&mut panel);
    panel.drag("Uniform", "Wave", Modifiers::NONE);
    open(&mut panel);
    let uniform = panel.rect("Uniform");
    panel.drag_to("Wave", pos2(uniform.center().x, uniform.top() + 1.0), Modifiers::NONE);
    assert_eq!(order(&mut panel), first, "Uniform stays first");

    // A saved row dropped on the top edge of Lens's row goes right after Uniform.
    open(&mut panel);
    let lens = panel.rect("Lens");
    panel.drag_to("Mine", pos2(lens.center().x, lens.top() + 1.0), Modifiers::NONE);
    let moved = order(&mut panel);
    assert_eq!(&moved[..3], ["uniform", "Mine", "lens"], "{moved:?}");
    assert_eq!(panel.app().session.prefs.width_profile_order.first().map(String::as_str), Some("Mine"));

    // A built-in moves past the saved profile the same way.
    open(&mut panel);
    let mine = panel.rect("Mine");
    panel.drag_to("Wave", pos2(mine.center().x, mine.top() + 1.0), Modifiers::NONE);
    let moved = order(&mut panel);
    assert_eq!(&moved[..3], ["uniform", "wave", "Mine"], "{moved:?}");
}

#[test]
fn dropdown_expands_into_available_vertical_space() {
    use craft::ui::contract::Role;

    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 400, "height": 400})).unwrap();
    let id = session.execute("shape.rectangle", &serde_json::json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    session.execute("stroke.set", &serde_json::json!({"weight": 6.0})).unwrap();
    for i in 0..10 {
        session
            .execute(
                "stroke.widthPoint.set",
                &serde_json::json!({"id": id, "t": 0.25 + 0.05 * f64::from(i), "left": 8.0 + f64::from(i), "right": 4.0}),
            )
            .unwrap();
        session.execute("stroke.widthProfile.add", &serde_json::json!({"name": format!("Saved {i}")})).unwrap();
    }

    let app = crate::VectorcraftApp::new(session, Default::default());
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::stroke::profile_select);

    assert!(panel.rect("Profile").width() <= 165.0, "closed dropdown stays compact even with custom profiles: {:?}", panel.rect("Profile"));
    panel.click_role("Profile", Role::COMBO_BOX);
    assert!(panel.shows("Saved 9"), "dropdown expands past 12 rows when space is available");
    assert!(
        panel.rect("Saved 9").bottom() - panel.rect("Uniform").top() > 350.0,
        "dropdown opens taller when vertical space allows: uniform={:?}, last={:?}",
        panel.rect("Uniform"),
        panel.rect("Saved 9")
    );
    assert!(panel.shows("Reset Profiles"), "footer remains visible with expanded list");
}

#[test]
fn dropdown_keeps_sentinel_named_profile_interactive_and_commits_tab_preview() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 400, "height": 400})).unwrap();
    let id = session.execute("shape.rectangle", &serde_json::json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    session.execute("stroke.set", &serde_json::json!({"weight": 6.0})).unwrap();
    session.execute("stroke.widthPoint.set", &serde_json::json!({"id": id, "t": 0.35, "left": 12.0, "right": 3.0})).unwrap();
    session.execute("stroke.widthProfile.add", &serde_json::json!({"name": "__profile_separator__"})).unwrap();
    session.execute("stroke.set", &serde_json::json!({"profile": "uniform"})).unwrap();

    let app = crate::VectorcraftApp::new(session, Default::default());
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::stroke::profile_select);

    // A saved profile literally named "__profile_separator__" stays selectable and applies.
    panel.click_role("Profile", Role::COMBO_BOX);
    assert!(panel.shows("__profile_separator__"));
    panel.click("__profile_separator__");
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("__profile_separator__"));

    // Keyboard preview followed by Tab commits the previewed profile instead of cancelling it.
    panel.click_role("Profile", Role::COMBO_BOX);
    panel.click("Uniform");
    panel.click_role("Profile", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Lens"));
    panel.key(Key::Tab, Modifiers::NONE);
    assert_eq!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Lens"));

    // A fractional scroll-wheel delta steps the closed profile control cleanly.
    let face_center = panel.rect("Profile").center();
    panel.scroll_at(face_center, -0.5);
    assert_ne!(panel.value_role("Profile", Role::COMBO_BOX).as_deref(), Some("Lens"));
}

#[test]
fn a_screen_reader_sets_and_steps_the_profile() {
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;

    let mut panel = Panel::new(app_with_line(), stroke::profile_select);
    let picked = |panel: &Panel| current_stroke(&panel.app()).and_then(|s| s.profile);
    let preset = |id: &str| WidthProfile::PRESETS.iter().find(|p| p.id == id).map(|p| p.points.to_vec());

    // The value is the row's place in the list: Uniform, Lens, Taper Start, ...
    let numeric = panel.numeric_role("Profile", Role::COMBO_BOX).expect("the drop-down reports a numeric value");
    assert_eq!(numeric.value, Some(0.0), "Uniform is the first row");
    assert_eq!(*numeric.range.end(), (WidthProfile::PRESETS.len() - 1) as f64, "the range ends at the last row");
    assert_eq!(numeric.text.as_deref(), Some("Uniform"), "the value reads as the row's label");
    panel.access_role("Profile", Role::COMBO_BOX, AccessActionKind::SetValue(2.0));
    assert_eq!(picked(&panel).map(|p| p.points), preset("taperStart"), "SetValue picks the third row");
    assert_eq!(panel.numeric_role("Profile", Role::COMBO_BOX).and_then(|n| n.value), Some(2.0), "the value follows the pick");
    panel.access_role("Profile", Role::COMBO_BOX, AccessActionKind::Decrement);
    assert_eq!(picked(&panel).map(|p| p.points), preset("lens"), "Decrement picks the row above");
    panel.access_role("Profile", Role::COMBO_BOX, AccessActionKind::Increment);
    assert_eq!(picked(&panel).map(|p| p.points), preset("taperStart"), "Increment picks the row below");
}
