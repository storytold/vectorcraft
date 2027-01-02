use craft::ui::text::NumberField;
use egui::{Rect, pos2};
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::{Arrowhead, Unit, WidthProfile};
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panels::current_stroke};

pub(crate) use vectorcraft_ui_egui::panels::stroke::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;

    include!("../../../ui-egui/src/tests/support/panels/stroke/tests.rs");

    #[test]
    fn consecutive_weight_wheel_runs_do_not_retarget_the_field() {
        let (mut app, _) = profiled_line(None);
        app.run("stroke.set", json!({"weight": 1.0})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.wheel_field("Weight", 1);
        panel.end_wheel();
        let first = current_stroke(&panel.app()).unwrap().width;
        assert!(first > 1.0, "the first wheel run changed the stroke");
        panel.wheel_on("Weight", 1);
        panel.end_wheel();
        assert!(current_stroke(&panel.app()).unwrap().width > first, "the next wheel run still changes the stroke");
    }

    #[test]
    fn the_full_weight_field_fine_steps_use_the_point_grid() {
        for (unit, start, expected) in [("inches", 720.099, 720.1), ("meters", 720.0, 720.1), ("inches", 0.55, Unit::Inches.to_pt(0.0078))] {
            let (mut app, _) = profiled_line(None);
            app.session.prefs.units_stroke = unit.into();
            app.run("stroke.set", json!({"weight": start})).unwrap();
            let mut panel = Panel::new(app, show);
            panel.click_part("Weight", NumberField::STEP_UP, egui::Modifiers::ALT);
            let up = current_stroke(&panel.app()).unwrap().width;
            assert!((up - expected).abs() < 1e-9, "the nearest grid step or preset from {start} pt in {unit}: {up} pt");
        }
    }

    #[test]
    fn a_fallback_stroke_unit_steps_through_point_presets() {
        let (mut app, _) = profiled_line(None);
        app.session.prefs.units_stroke = "meters".into();
        app.run("stroke.set", json!({"weight": 0.52})).unwrap();
        let mut panel = Panel::new(app, show);
        assert_eq!(panel.value("Weight").as_deref(), Some("0.52 pt"));
        panel.click_part("Weight", NumberField::STEP_DOWN, egui::Modifiers::NONE);
        let down = current_stroke(&panel.app()).unwrap().width;
        assert!((down - 0.5).abs() < 1e-9, "the next point preset below 0.52 pt: {down} pt");
    }

    /// The Profile and arrowhead selects name a current value that is none of their choices on the closed face, and
    /// the open list keeps only the choices.
    #[test]
    fn stroke_selects_name_a_current_value_outside_their_choices() {
        use craft::ui::contract::Role;
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_doc::CustomArrowhead;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let path = app.run("shape.line", json!({"x1": 10, "y1": 50, "x2": 90, "y2": 50})).unwrap();
        let outline = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
        let imported = |name: &str| Arrowhead::Custom(std::sync::Arc::new(CustomArrowhead::new(name.into(), outline.clone())));
        app.run("stroke.set", json!({"weight": 6, "startArrow": imported("Imported Wedge")})).unwrap();
        app.run("stroke.widthProfile.set", json!({"ids": [path["id"]], "points": [[0, 1, 1], [0.5, 2, 3], [1, 1, 1]]})).unwrap();
        let before = current_stroke(&app).unwrap();

        let mut panel = Panel::new(app, show);
        let face = |panel: &Panel, name| panel.value_role(name, Role::COMBO_BOX);
        assert_eq!(face(&panel, tl!("Profile")).as_deref(), Some(tl!("Custom")), "an unsaved profile is named on the face");
        assert_eq!(face(&panel, tl!("Start arrowhead")).as_deref(), Some("Imported Wedge"), "an imported head is named on the face");
        panel.click(tl!("Start arrowhead"));
        assert!(!panel.shows("Imported Wedge"), "the imported head is not added to the choices");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.click(tl!("Profile"));
        assert!(panel.shows(tl!("Uniform")) && panel.shows(tl!("Lens")), "the open list keeps its choices");
        assert!(!panel.shows(tl!("Custom")), "the unsaved profile is not added to the choices");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(current_stroke(&panel.app()).unwrap(), before, "opening and closing the lists changes nothing");

        panel.app().run("stroke.set", json!({"startArrow": imported(" ")})).unwrap();
        panel.frame();
        assert_eq!(face(&panel, tl!("Start arrowhead")).as_deref(), Some(tl!("Custom")), "a head with a blank name reads Custom");
    }

    /// A click on an arrowhead row's picture picks the head, as a click on its name does (#13762).
    #[test]
    fn clicking_an_arrowheads_picture_picks_it() {
        use craft::ui::list::ThumbTarget;
        let (app, _) = profiled_line(None);
        let mut panel = Panel::new(app, show);
        panel.click(tl!("Start arrowhead"));
        panel.click_part("Barbed", ThumbTarget::First.part(), egui::Modifiers::NONE);
        panel.click(tl!("End arrowhead"));
        panel.click_part("Chevron", ThumbTarget::First.part(), egui::Modifiers::NONE);
        let st = current_stroke(&panel.app()).unwrap();
        assert_eq!(st.start_arrow, Some(Arrowhead::Barbed), "the picture's head is the stroke's start head");
        assert_eq!(st.end_arrow, Some(Arrowhead::Chevron), "the picture's head is the stroke's end head");
    }

    /// The arrowhead rows' pictures are a size up from a picker's usual small thumbnail (18 points in both size
    /// sets), so the heads read apart (#13762).
    #[test]
    fn arrowhead_pictures_are_larger_than_a_small_thumbnail() {
        use craft::ui::contract::Role;
        use craft::ui::list::ThumbTarget;
        let (app, _) = profiled_line(None);
        let mut panel = Panel::new(app, show);
        panel.click(tl!("Start arrowhead"));
        let thumb = panel.part_rect_role("Barbed", Role::LIST_BOX_OPTION, ThumbTarget::First.part()).expect("the Barbed row has a picture");
        assert!(thumb.height() > 18.0, "the picture {thumb:?} stands taller than a small thumbnail");
    }

    /// Whether the latest frame paints the Profile select's tooltip.
    fn shows_profile_tip(panel: &Panel) -> bool {
        let tip = crate::i18n::fmt(tl!("Variable Width Profile: {profile}"), &[("profile", tl!("Uniform"))]);
        panel.texts().iter().any(|(text, _)| *text == tip)
    }

    /// Lets the tooltip delay pass and settles the frames after it.
    fn rest(panel: &mut Panel) {
        panel.advance(2.0);
        panel.frame();
        panel.frame();
    }

    /// A click on the Profile select's face opens its list, and the select's tooltip stays hidden over the open list
    /// while the pointer rests on the face, and after Escape closes the list.
    #[test]
    fn a_click_that_opens_the_profile_list_hides_its_tooltip() {
        let (app, _) = profiled_line(None);
        let mut panel = Panel::new(app, show);
        panel.hover(tl!("Profile"));
        rest(&mut panel);
        assert!(shows_profile_tip(&panel), "a rest on the select shows its tooltip");

        panel.click(tl!("Profile"));
        rest(&mut panel);
        assert!(panel.shows(tl!("Lens")), "the click opens the list");
        assert!(!shows_profile_tip(&panel), "the tooltip stays hidden over the open list");

        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        rest(&mut panel);
        assert!(!panel.shows(tl!("Lens")), "Escape closes the list");
        assert!(!shows_profile_tip(&panel), "the tooltip stays hidden after the list closes while the pointer rests on the face");
    }

    /// A Profile list opened with Space hides the tooltip the keyboard showed on the focused select.
    #[test]
    fn a_profile_list_opened_with_space_hides_its_tooltip() {
        let (app, _) = profiled_line(None);
        let mut panel = Panel::new(app, show);
        // Tab away and back, so the focus on the select came from the keyboard.
        panel.focus(tl!("Profile"));
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.key(egui::Key::Tab, egui::Modifiers::SHIFT);
        assert!(panel.focused(tl!("Profile")), "Shift+Tab brings the focus back to the select");
        rest(&mut panel);
        assert!(shows_profile_tip(&panel), "the keyboard on the select shows its tooltip");

        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        rest(&mut panel);
        assert!(panel.shows(tl!("Lens")), "Space opens the list");
        assert!(!shows_profile_tip(&panel), "the tooltip hides while the list is open");
    }

    /// Opens the select named `name` from the keyboard, moves its lead down one row, and ends with `end`.
    fn key_through(panel: &mut Panel, name: &str, end: egui::Key) {
        panel.focus(name);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(end, egui::Modifiers::NONE);
    }

    /// Escape after the arrow keys previewed a row puts back the stroke's own profile, also an unsaved one that no
    /// row lists, and leaves no undo step behind; Enter still applies the previewed row as one step.
    #[test]
    fn escape_after_a_keyboard_preview_keeps_a_profile_outside_the_list() {
        let custom = json!([[0, 1, 1], [0.5, 2, 3], [1, 1, 1]]);
        for profile in [custom.clone(), json!("lens")] {
            let (app, _) = profiled_line(Some(profile.clone()));
            let before = current_stroke(&app).unwrap();
            let mut panel = Panel::new(app, show);
            key_through(&mut panel, tl!("Profile"), egui::Key::Escape);
            assert_eq!(current_stroke(&panel.app()).unwrap(), before, "Escape keeps the profile {profile}");
            panel.app().run("edit.undo", json!({})).unwrap();
            let undone = current_stroke(&panel.app()).unwrap();
            assert!(undone.profile.is_none(), "Undo takes back the profile {profile} itself, not a preview: {:?}", undone.profile);
        }

        let (app, _) = profiled_line(Some(custom));
        let before = current_stroke(&app).unwrap();
        let mut panel = Panel::new(app, show);
        key_through(&mut panel, tl!("Profile"), egui::Key::Enter);
        let after = current_stroke(&panel.app()).unwrap();
        assert_ne!(after.profile, before.profile, "Enter applies the previewed row");
        assert!(panel.app().session.profile_entry(after.profile.as_ref()).is_some(), "the applied profile is a listed one");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(current_stroke(&panel.app()).unwrap(), before, "one Undo takes back the applied row");
    }

    /// With nothing selected the selects set the new-art defaults: Escape after the arrow keys previewed a row puts
    /// them back, a head the list does not hold included.
    #[test]
    fn escape_after_a_keyboard_preview_keeps_the_new_art_defaults() {
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_doc::CustomArrowhead;

        let (mut app, _) = profiled_line(None);
        app.run("select.none", json!({})).unwrap();
        let outline = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
        let head = Arrowhead::Custom(std::sync::Arc::new(CustomArrowhead::new("Imported Wedge".into(), outline)));
        app.run("stroke.set", json!({"weight": 3, "profile": "lens", "startArrow": head})).unwrap();
        let before = app.session.paint.clone();
        let mut panel = Panel::new(app, show);
        for select in [tl!("Profile"), tl!("Start arrowhead")] {
            key_through(&mut panel, select, egui::Key::Escape);
            assert_eq!(panel.app().session.paint, before, "Escape in {select} keeps the new-art defaults");
        }
    }

    /// With nothing selected, Escape after a Profile preview puts back the new-art profile and keeps a new-art fill set
    /// between two keyboard previews while the list was open.
    #[test]
    fn escape_after_a_keyboard_preview_keeps_a_fill_set_meanwhile() {
        let (mut app, _) = profiled_line(None);
        app.run("select.none", json!({})).unwrap();
        app.run("stroke.set", json!({"profile": "lens"})).unwrap();
        let before = app.session.new_art_stroke().profile;
        let old_fill = app.session.paint.fill.clone();
        let mut panel = Panel::new(app, show);
        panel.focus(tl!("Profile"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_ne!(panel.app().session.new_art_stroke().profile, before, "the keys preview a different profile");
        panel.app().run("paint.setFill", json!({"color": "#cc4422"})).unwrap();
        let fill = panel.app().session.paint.fill.clone();
        assert_ne!(fill, old_fill, "the command changes the default fill");
        let preview = panel.app().session.new_art_stroke().profile;
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_ne!(panel.app().session.new_art_stroke().profile, preview, "the keys preview another profile");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.paint.fill, fill, "Escape preserves the independent fill change");
        assert_eq!(panel.app().session.new_art_stroke().profile, before, "Escape restores the profile");
    }

    /// Nothing selected and New Art Has Basic Appearance on, after new art took a selection's profile with it off. The
    /// profile is the second value.
    fn kept_profile() -> (VectorcraftApp, Option<WidthProfile>) {
        let (mut app, path) = profiled_line(None);
        app.run("appearance.setNewArtBasic", json!({"on": false})).unwrap();
        app.run("stroke.set", json!({"ids": [path["id"]], "profile": "lens"})).unwrap();
        app.run("select.none", json!({})).unwrap();
        let inherited = app.session.new_art_stroke().profile;
        assert!(inherited.is_some(), "new art takes the selection's profile");
        app.run("appearance.setNewArtBasic", json!({"on": true})).unwrap();
        (app, inherited)
    }

    /// A dash set with New Art Has Basic Appearance on during a Profile preview replaces the appearance taken from a
    /// selection, so Escape brings back none of it, whether the option goes off or on during the preview.
    #[test]
    fn escape_brings_back_no_profile_of_a_replaced_look() {
        for on_at_first in [true, false] {
            let (mut app, _) = kept_profile();
            app.run("appearance.setNewArtBasic", json!({"on": on_at_first})).unwrap();
            let mut panel = Panel::new(app, show);
            panel.focus(tl!("Profile"));
            panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            if !on_at_first {
                panel.app().run("appearance.setNewArtBasic", json!({"on": true})).unwrap();
            }
            panel.app().run("stroke.set", json!({"dash": [4, 2]})).unwrap();
            if on_at_first {
                panel.app().run("appearance.setNewArtBasic", json!({"on": false})).unwrap();
            } else {
                panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            }
            assert!(panel.app().session.new_art_stroke().profile.is_some(), "the keys preview a profile, on at first: {on_at_first}");
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            let st = panel.app().session.new_art_stroke();
            assert_eq!((st.profile, st.dash.is_some()), (None, true), "on at first: {on_at_first}");
        }
    }

    /// With New Art Has Basic Appearance turned on after new art took a selection's profile, Escape after a Profile
    /// preview shows no profile, and turning the option off brings the selection's back, also when another command
    /// changed the new-art fill or weight during the preview. A dash set meanwhile stays, and the profile is still taken back.
    #[test]
    fn escape_after_a_keyboard_preview_keeps_the_inherited_look_for_later() {
        let (app, inherited) = kept_profile();
        let mut panel = Panel::new(app, show);
        // Escape after two previews with `command` run between them.
        let preview_around = |panel: &mut Panel, command: &str, params: Value| {
            panel.focus(tl!("Profile"));
            panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            assert!(panel.app().session.new_art_stroke().profile.is_some(), "the keys preview a profile");
            panel.app().run(command, params).unwrap();
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            assert_eq!(panel.app().session.new_art_stroke().profile, None, "Escape puts back the plain stroke after {command}");
        };
        for (command, params) in [("paint.setFill", json!({"color": "#cc4422"})), ("stroke.set", json!({"weight": 8}))] {
            preview_around(&mut panel, command, params);
            panel.app().run("appearance.setNewArtBasic", json!({"on": false})).unwrap();
            assert_eq!(panel.app().session.new_art_stroke().profile, inherited, "the option off again after {command}");
            panel.app().run("appearance.setNewArtBasic", json!({"on": true})).unwrap();
        }
        let paint = panel.app().session.paint.clone();
        assert_eq!((paint.fill.color(), paint.stroke_width), (Color::from_hex("#cc4422"), 8.0), "the fill and weight set meanwhile stay");
        preview_around(&mut panel, "stroke.set", json!({"dash": [4, 2]}));
        assert!(panel.app().session.new_art_stroke().dash.is_some(), "the dash set meanwhile stays");
    }

    /// On a brushed stroke with a profile, a typed letter opens the list on Uniform and Enter applies it. While Uniform
    /// is previewed the stroke has no profile, and the list still offers only Uniform. Escape keeps the profile.
    #[test]
    fn a_brushed_stroke_takes_uniform_from_the_keyboard() {
        for (end, kept) in [(egui::Key::Enter, false), (egui::Key::Escape, true)] {
            let (mut app, path) = profiled_line(Some(json!("lens")));
            app.run("brush.apply", json!({"ids": [path["id"]], "name": "Bristle Round"})).unwrap();
            let before = current_stroke(&app).unwrap();
            let mut panel = Panel::new(app, show);
            panel.focus(tl!("Profile"));
            panel.type_text(&tl!("Uniform")[..1]);
            panel.frame();
            assert!(current_stroke(&panel.app()).unwrap().profile.is_none(), "the typed letter previews Uniform");
            assert!(panel.shows(tl!("Uniform")), "the list stays open");
            assert!(!panel.shows(tl!("Lens")), "the list still offers only Uniform");
            panel.key(end, egui::Modifiers::NONE);
            let after = current_stroke(&panel.app()).unwrap();
            assert_eq!(after.profile.is_some(), kept, "{end:?} leaves the profile {:?}", after.profile);
            assert_eq!(after.brush, before.brush, "the brush stays");
            if !kept {
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(current_stroke(&panel.app()).unwrap(), before, "one Undo puts the profile back");
            }
        }
    }

    /// Pointing at rows of the open Profile list and leaving it with Escape keeps an unsaved profile.
    #[test]
    fn escape_after_pointing_at_rows_keeps_a_profile_outside_the_list() {
        let (app, _) = profiled_line(Some(json!([[0, 1, 1], [0.5, 2, 3], [1, 1, 1]])));
        let before = current_stroke(&app).unwrap();
        let mut panel = Panel::new(app, show);
        panel.click(tl!("Profile"));
        for row in [tl!("Lens"), tl!("Uniform")] {
            let at = panel.rect(row).center();
            panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        }
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(current_stroke(&panel.app()).unwrap(), before);
    }

    /// Escape after the arrow keys previewed a row puts back an arrowhead the list does not hold (one an opened file
    /// brought), with no undo step left behind.
    #[test]
    fn escape_after_a_keyboard_preview_keeps_an_arrowhead_outside_the_list() {
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_doc::CustomArrowhead;

        let (mut app, _) = profiled_line(None);
        let outline = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
        let head = Arrowhead::Custom(std::sync::Arc::new(CustomArrowhead::new("Imported Wedge".into(), outline)));
        app.run("stroke.set", json!({"startArrow": head})).unwrap();
        let before = current_stroke(&app).unwrap();
        let mut panel = Panel::new(app, show);
        key_through(&mut panel, tl!("Start arrowhead"), egui::Key::Escape);
        assert_eq!(current_stroke(&panel.app()).unwrap(), before, "Escape keeps the imported head");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert!(current_stroke(&panel.app()).unwrap().start_arrow.is_none(), "Undo takes back the imported head itself");
    }

    /// While a brush keeps the stroke's size, the Profile list offers only Uniform: the face still names the stroke's
    /// listed profile, and the control says why the profile has no effect.
    #[test]
    fn a_brushed_stroke_names_its_profile_outside_the_uniform_choice() {
        use craft::ui::contract::Role;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let path = app.run("shape.line", json!({"x1": 10, "y1": 50, "x2": 90, "y2": 50})).unwrap();
        app.run("stroke.set", json!({"weight": 4, "profile": "lens"})).unwrap();
        app.run("brush.apply", json!({"ids": [path["id"]], "name": "Bristle Round"})).unwrap();

        let mut panel = Panel::new(app, show);
        assert_eq!(panel.value_role(tl!("Profile"), Role::COMBO_BOX).as_deref(), Some(tl!("Lens")), "the face names the profile");
        assert!(
            panel.description(tl!("Profile")).is_some_and(|text| text.contains("keeps its own size")),
            "the enabled select says the brush ignores the profile"
        );
        panel.click(tl!("Profile"));
        assert!(panel.shows(tl!("Uniform")));
        assert!(!panel.shows(tl!("Lens")), "a brushed stroke offers only Uniform");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    }

    /// With no document open `stroke.set` can't run, so the panel's Weight field and Flip Along are dimmed while the
    /// Profile menu stays on, browsing it previews nothing and a pick from it reports the error; a new document, and Home over it, turn them on.
    #[test]
    fn with_no_document_the_stroke_panel_is_dimmed() {
        let role = craft::ui::contract::Role::SPIN_BUTTON;
        let mut panel = Panel::new(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()), show);
        panel.frame();
        assert!(!panel.enabled_role("Weight", role), "no document: the Weight field is dimmed");
        assert!(!panel.enabled("Flip Along"), "no document: Flip Along is dimmed");
        assert!(panel.enabled("Profile"), "no document: saved profiles can still be renamed and reordered");
        panel.click(tl!("Profile"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.app().ui.status, "", "no document: browsing the list previews nothing");
        panel.click(tl!("Lens"));
        assert!(panel.app().ui.status.ends_with("no document open"), "no document: a picked profile reports why, {}", panel.app().ui.status);
        panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
        panel.frame();
        assert!(panel.enabled_role("Weight", role), "a document: the Weight field takes input");
        panel.app().run("app.home", json!({})).unwrap();
        panel.frame();
        assert!(panel.enabled_role("Weight", role), "Home over a document: the Weight field takes input");
    }

    /// Both Arrowheads pull-down menus omit the leading checkmark column: the chosen row keeps its
    /// selected state, draws no checkmark stroke before its thumbnail, and starts its thumbnail at
    /// the same left inset as the Profile menu beside it (#15447).
    #[test]
    fn arrowhead_lists_omit_the_checkmark_column() {
        use craft::ui::contract::Role;
        use craft::ui::list::ThumbTarget;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.line", json!({"x1": 10, "y1": 50, "x2": 90, "y2": 50})).unwrap();
        app.run("stroke.set", json!({"weight": 4, "startArrow": "Barbed", "endArrow": "Chevron"})).unwrap();

        let mut panel = Panel::new(app, show);
        panel.click(tl!("Profile"));
        let profile_row = panel.rect_role(tl!("Uniform"), Role::LIST_BOX_OPTION);
        let profile_thumb =
            panel.part_rect_role(tl!("Uniform"), Role::LIST_BOX_OPTION, ThumbTarget::First.part()).expect("profile row has a thumbnail");
        let profile_inset = profile_thumb.left() - profile_row.left();
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);

        for (combo, chosen) in [(tl!("Start arrowhead"), "Barbed"), (tl!("End arrowhead"), "Chevron")] {
            panel.click(combo);
            assert_eq!(panel.selected_role(chosen, Role::LIST_BOX_OPTION), Some(true), "{combo}: {chosen} stays selected");
            let row = panel.rect_role(chosen, Role::LIST_BOX_OPTION);
            let thumb = panel.part_rect_role(chosen, Role::LIST_BOX_OPTION, ThumbTarget::First.part()).expect("arrowhead row has a thumbnail");
            let inset = thumb.left() - row.left();
            assert!(
                (inset - profile_inset).abs() < 1.0,
                "{combo}: thumbnail inset {inset:.1} matches checkmark-free Profile inset {profile_inset:.1}"
            );
            let gutter = Rect::from_min_max(row.min, pos2(thumb.left(), row.bottom()));
            let (shapes, _) = panel.paint_at(1.0);
            let has_check_stroke = shapes.iter().any(|shape| match shape {
                egui::Shape::Path(path) => !path.points.is_empty() && path.points.iter().all(|pt| gutter.contains(*pt)),
                _ => false,
            });
            assert!(!has_check_stroke, "{combo}: chosen row draws no checkmark stroke left of its thumbnail");
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        }
    }
}
