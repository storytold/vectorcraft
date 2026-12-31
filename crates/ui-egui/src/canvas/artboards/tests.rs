use craft::ui::canvas::{PageBorder, PageFill, PasteboardColor};
use serde_json::json;
use vectorcraft_doc::GridSize;
use vectorcraft_engine::Session;

use super::*;
use crate::menus;

fn app_with(boards: usize) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "artboards": boards})).unwrap();
    app
}

fn frames_of(app: &VectorcraftApp, outline: bool) -> Vec<PageFrame> {
    let st = app.session.active().unwrap();
    frames(app, st, app.view().unwrap(), outline)
}

fn use_tool(app: &mut VectorcraftApp, id: &str) {
    let info = app.view_info();
    app.session.select_tool(id, info).unwrap();
}

#[test]
fn the_artboard_tool_names_its_active_artboard_once() {
    let mut app = app_with(2);
    let names: Vec<_> = frames_of(&app, false).into_iter().map(|f| f.name).collect();
    assert_eq!(names.len(), 2);
    assert!(names.iter().enumerate().all(|(i, n)| n.as_deref().is_some_and(|n| n.starts_with(&format!("{:02} - ", i + 1)))));
    let mut single = app_with(1);
    use_tool(&mut single, "selection");
    let unnamed = frames_of(&single, false);
    assert!(unnamed.len() == 1 && unnamed[0].name.is_none(), "{:?}", unnamed.len());
    use_tool(&mut single, "artboard");
    let named = frames_of(&single, false);
    assert!(named.len() == 1 && named[0].name.is_some(), "{:?}", named.len());
    use_tool(&mut app, "artboard");
    assert_eq!(frames_of(&app, false).iter().filter(|f| f.name.is_some()).count(), 2);
}

#[test]
fn shift_clicking_a_name_toggles_selection_and_a_plain_click_activates() {
    let mut app = app_with(2);
    use_tool(&mut app, "artboard");
    select_named_artboard(&mut app, 1, Mods::default());
    assert_eq!(app.session.tool_options()["active"], json!(1));
    select_named_artboard(&mut app, 0, Mods::SHIFT);
    assert!(app.session.tool_options()["selected"].as_array().is_some_and(|a| a.contains(&json!(0))));
}

#[test]
fn a_plain_name_click_enters_the_artboard_tool_on_the_named_board() {
    let mut app = app_with(2);
    app.run("artboard.setProps", json!({"index": 1, "locked": true})).unwrap();
    select_named_artboard(&mut app, 1, Mods::default());
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(app.view().unwrap().artboard, 1);
    app.run("artboard.setProps", json!({"index": 1, "locked": false})).unwrap();
    select_named_artboard(&mut app, 0, Mods::SHIFT);
    assert_eq!(app.session.tool_id(), "selection");
    select_named_artboard(&mut app, 1, Mods::default());
    assert_eq!(app.session.tool_id(), "artboard");
    assert_eq!(app.session.tool_options()["active"], json!(1));
}

#[test]
fn dragging_a_title_copies_that_board_and_its_art_in_one_undo_step() {
    let mut app = app_with(2);
    let art = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    let source = app.session.active().unwrap().doc.artboards[1].rect;
    app.run("shape.rectangle", json!({"x": source.x0 + 30.0, "y": source.y0 + 30.0, "width": 20, "height": 35})).unwrap();
    let origin = Point::new(source.x0 + 20.0, source.y0 - 12.0);
    start_name_copy(&mut app, 1, origin);
    assert_eq!(app.session.tool_id(), "artboard");
    let pos = Point::new(origin.x + 320.0, origin.y + 25.0);
    name_copy(&mut app, pos, true, false);
    assert!(app.session.tool_transforming());
    let preview = app.session.active().unwrap().doc.artboards[2].rect;
    assert_eq!(preview.y0, source.y0);
    assert!(preview.x0 > source.x1);
    name_copy(&mut app, pos, true, true);
    let boards = &app.session.active().unwrap().doc.artboards;
    assert_eq!((boards.len(), boards[1].rect, boards[2].rect), (3, source, preview));
    assert_eq!(art(&app), 2);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc.artboards.len(), 2);
    assert_eq!(art(&app), 1);
}

#[test]
fn dragging_a_selected_title_copies_the_selection_and_cancel_restores_it() {
    let mut app = app_with(3);
    app.run("artboard.setProps", json!({"index": 2, "locked": true})).unwrap();
    let origin = Point::new(15.0, -10.0);
    start_name_copy(&mut app, 2, origin);
    assert!(!app.session.pointer_held());
    assert_eq!(app.session.tool_id(), "selection");
    select_named_artboard(&mut app, 0, Mods::NONE);
    select_named_artboard(&mut app, 1, Mods::SHIFT);
    let pos = Point::new(15.0, -400.0);
    start_name_copy(&mut app, 0, origin);
    name_copy(&mut app, pos, false, false);
    assert_eq!(app.session.active().unwrap().doc.artboards.len(), 5);
    app.session.drop_tool_press(app.view_info()).unwrap();
    assert!(!app.session.pointer_held());
    assert_eq!(app.session.active().unwrap().doc.artboards.len(), 3);
    start_name_copy(&mut app, 0, origin);
    name_copy(&mut app, pos, false, true);
    assert_eq!(app.session.active().unwrap().doc.artboards.len(), 5);
    assert_eq!(app.session.tool_options()["selected"].as_array().unwrap().len(), 2);
}

#[test]
fn outline_has_white_artboards_on_a_white_canvas_with_line_edges() {
    let _view = crate::testing::DefaultProofView::new();
    let app = app_with(2);
    let st = app.session.active().unwrap();
    assert_eq!(pasteboard_color(&app, st, true), PasteboardColor::Custom(DataColor::new(Color32::WHITE)));
    assert_eq!(border(&app, true), PageBorder::Line);
    let outline = frames_of(&app, true);
    assert_eq!(outline.len(), 2, "a frame for each artboard");
    assert!(outline.iter().all(|f| f.fill == Some(PageFill::Color(DataColor::new(Color32::WHITE)))));
    assert_eq!(pasteboard_color(&app, st, false), PasteboardColor::Default);
    assert_eq!(border(&app, false), PageBorder::DropShadow);
    let preview = frames_of(&app, false);
    assert_eq!(preview.len(), 2, "a frame for each artboard");
    assert!(preview.iter().all(|f| f.fill.is_some()));
}

/// Overprint Preview, and Separations Preview, which turns it on, draw a white canvas around the artboards and no
/// shadows, in every Canvas Color; the artboards keep their paper. Outline keeps its line edges, and Hide Artboards its
/// paper canvas. Turning the preview off brings back the pasteboard color and the shadows.
#[test]
fn overprint_preview_draws_a_white_canvas_without_shadows() {
    let _view = crate::testing::DefaultProofView::new();
    let mut app = app_with(2);
    let white = PasteboardColor::Custom(DataColor::new(Color32::WHITE));
    let (overprint, separations) = ("view.overprintPreview", "view.separationsPreview");
    for canvas_color in ["matchUi", "darkGray", "lightGray"] {
        app.run("prefs.set", json!({"key": "canvasColor", "value": canvas_color})).unwrap();
        let before = pasteboard_color(&app, app.session.active().unwrap(), false);
        for (id, on) in [(overprint, true), (overprint, false), (separations, true), (separations, false)] {
            app.run(id, json!({"on": on})).unwrap();
            let st = app.session.active().unwrap();
            let at = format!("{id} {on}, canvas color {canvas_color}");
            if on {
                assert_eq!(pasteboard_color(&app, st, false), white, "{at}");
                assert_eq!(border(&app, false), PageBorder::None, "{at}");
            } else {
                assert_eq!(pasteboard_color(&app, st, false), before, "{at}");
                assert_eq!(border(&app, false), PageBorder::DropShadow, "{at}");
            }
            assert_eq!(border(&app, true), PageBorder::Line, "{at}");
            let frames = frames_of(&app, false);
            assert_eq!(frames.len(), 2, "{at}: a frame for each artboard");
            assert!(frames.iter().all(|f| f.fill.is_some()), "{at}");
        }
    }
    app.run("view.overprintPreview", json!({"on": true})).unwrap();
    app.ui.view.artboards = false;
    let st = app.session.active().unwrap();
    assert_eq!(pasteboard_color(&app, st, false), PasteboardColor::Custom(DataColor::new(paper_color(&st.doc.setup))));
}

/// User Interface › Canvas Color paints the pasteboard in Preview; Outline keeps its white one.
#[test]
fn the_canvas_color_preference_paints_the_pasteboard() {
    let _view = crate::testing::DefaultProofView::new();
    let mut app = app_with(1);
    app.run("prefs.set", json!({"key": "canvasColor", "value": "darkGray"})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(pasteboard_color(&app, st, false), PasteboardColor::Custom(DataColor::new(Color32::from_gray(0x5a))));
    assert_eq!(pasteboard_color(&app, st, true), PasteboardColor::Custom(DataColor::new(Color32::WHITE)));
}

#[test]
fn hidden_artboards_leave_a_paper_canvas_and_the_artboard_tool_brings_them_back() {
    let mut app = app_with(2);
    app.ui.view.artboards = false;
    assert!(frames_of(&app, false).is_empty());
    let st = app.session.active().unwrap();
    assert_eq!(pasteboard_color(&app, st, false), PasteboardColor::Custom(DataColor::new(paper_color(&st.doc.setup))));
    use_tool(&mut app, "artboard");
    assert_eq!(frames_of(&app, false).len(), 2);
}

#[test]
fn the_fade_follows_the_tool_presentation_mode_and_drag_state() {
    let mut app = app_with(1);
    app.session.prefs.fade_region_outside_artboard = true;
    assert!(!fades_outside_artboards(&app));
    use_tool(&mut app, "artboard");
    assert!(fades_outside_artboards(&app));
    app.ui.screen_mode = 3;
    assert!(!fades_outside_artboards(&app));
    app.ui.screen_mode = 0;
    app.session.prefs.artboard_update_while_dragging = false;
    assert_eq!(fades_outside_artboards(&app), !app.session.tool_transforming());
}

#[test]
fn the_fade_covers_the_pasteboard_and_not_the_boards() {
    let app = app_with(2);
    let frames = frames_of(&app, false);
    // No canvas has shown the view: it is shown in an 800 × 600 point area.
    let view = app.view().unwrap().canvas(app.ui_scaling(), egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
    let quads = fade_quads(&view, &frames);
    let covers = |p: Point| {
        let s = view.to_screen(p);
        quads.iter().any(|q| {
            let (lo, hi) = (
                q.iter().fold(egui::Pos2::new(f32::MAX, f32::MAX), |a, p| a.min(*p)),
                q.iter().fold(egui::Pos2::new(f32::MIN, f32::MIN), |a, p| a.max(*p)),
            );
            s.x > lo.x && s.x < hi.x && s.y > lo.y && s.y < hi.y
        })
    };
    for f in &frames {
        assert!(!covers(Point::new(f.rect.center().x, f.rect.center().y)));
    }
    // The fade is drawn over the visible pasteboard only: a point just inside the canvas's corner.
    assert!(covers(view.to_doc(view.rect.min + egui::vec2(1.0, 1.0))));
}

#[test]
fn a_rename_commit_renames_with_the_trimmed_name_and_empty_or_same_sends_nothing() {
    let mut app = app_with(1);
    assert_eq!(frames_of(&app, false).len(), 1);
    assert!(frames_of(&app, false).iter().all(|f| f.renames));
    commit_artboard_name(&mut app, 0, "  Cover  ");
    assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Cover");
    commit_artboard_name(&mut app, 0, "   ");
    commit_artboard_name(&mut app, 0, "Cover");
    assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Cover");
}

#[test]
fn a_locked_artboards_name_does_not_rename() {
    let mut app = app_with(1);
    app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
    assert!(frames_of(&app, false).iter().all(|f| !f.renames));
}

#[test]
fn paper_is_the_artboard_color_times_the_simulated_paper() {
    let mut app = app_with(1);
    let st = app.session.active().unwrap();
    assert_eq!(paper_color(&st.doc.setup), Color32::WHITE);
    let mut ab = st.doc.artboards[0].clone();
    ab.color = Some(vectorcraft_color::Color::rgb(0.2, 0.4, 0.6));
    let paper = Color32::from_rgb(255, 238, 204);
    assert_eq!(artboard_paper(&ab, paper), Color32::from_rgb(51, 95, 122));
    assert_eq!(artboard_paper(&ab, Color32::WHITE), Color32::from_rgb(51, 102, 153));
    // The frame carries the same fill.
    app.run("view.transparencyGrid", json!({})).unwrap();
    let frames = frames_of(&app, false);
    assert_eq!(frames.len(), 1, "the artboard's frame");
    assert!(frames.iter().all(|f| matches!(f.fill, Some(PageFill::Checker(_)))));
}

#[test]
fn marks_follow_the_artboard_options_at_any_zoom() {
    let mut app = app_with(1);
    let st = app.session.active().unwrap();
    assert!(mark_paths(st, 1.0).is_empty() && bleed_paths(st).is_empty());
    app.run("artboard.setProps", json!({"index": 0, "showCrossHairs": true, "showCenterMark": true, "showVideoSafeAreas": true})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(mark_paths(st, 1.0).len(), 2 + 2 + 2);
    assert_eq!(mark_paths(st, 4.0).len(), 6);
}

#[test]
fn the_transparency_grid_follows_each_document_and_the_view_menu_label() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let visible = |app: &VectorcraftApp| shows_transparency_grid(app.session.active().unwrap(), app.session.prefs.transparency_grid_by_default);
    assert!(!visible(&app));
    assert_eq!(menus::dynamic_label(&app, "view.transparencyGrid", ""), "Show Transparency Grid");
    assert_eq!(app.run("view.transparencyGrid", json!({})).unwrap(), json!({"on": true}));
    assert!(visible(&app));
    let frames = frames_of(&app, false);
    assert_eq!(frames.len(), 1, "the artboard's frame");
    assert!(frames.iter().all(|f| matches!(f.fill, Some(PageFill::Checker(_)))));
    assert_eq!(menus::dynamic_label(&app, "view.transparencyGrid", ""), "Hide Transparency Grid");
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert!(!visible(&app));
    assert_eq!(menus::dynamic_label(&app, "view.transparencyGrid", ""), "Show Transparency Grid");
    app.run("prefs.set", json!({"key": "transparencyGridByDefault", "value": true})).unwrap();
    assert!(visible(&app));
    let normal_frames = frames_of(&app, false);
    assert_eq!(normal_frames.len(), 1, "the normal-view artboard frame");
    assert!(matches!(normal_frames[0].fill, Some(PageFill::Checker(_))));
    let outline_frames = frames_of(&app, true);
    assert_eq!(outline_frames.len(), 1, "the outline-view artboard frame");
    assert!(!matches!(outline_frames[0].fill, Some(PageFill::Checker(_))));
    assert_eq!(menus::dynamic_label(&app, "view.transparencyGrid", ""), "Hide Transparency Grid");
    assert_eq!(app.run("view.transparencyGrid", json!({})).unwrap(), json!({"on": false}));
    assert!(!visible(&app));
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("prefs.set", json!({"key": "transparencyGridByDefault", "value": false})).unwrap();
    assert!(visible(&app));
}

#[test]
fn the_global_transparency_grid_appearance_reaches_each_visible_document() {
    let mut app = app_with(1);
    app.run("document.setup", json!({"gridSize": "small", "gridColors": ["#123456", "#abcdef"]})).unwrap();
    app.run("view.transparencyGrid", json!({"on": true})).unwrap();
    let checker = |app: &VectorcraftApp| match frames_of(app, false).into_iter().next().unwrap().fill {
        Some(PageFill::Checker(appearance)) => appearance,
        other => panic!("expected a checkerboard, got {other:?}"),
    };
    let first = checker(&app);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("document.setup", json!({"gridSize": "medium", "gridColors": ["#abcdef", "#123456"]})).unwrap();
    app.run("view.transparencyGrid", json!({"on": true})).unwrap();
    let second = checker(&app);
    assert_ne!(first, second);
    app.run(
        "prefs.set",
        json!({"values": {
            "transparencyGridOverride": true, "transparencyGridSize": "large",
            "transparencyGridColor1": "#1e1e1e", "transparencyGridColor2": "#1e1e1e"
        }}),
    )
    .unwrap();
    let global = checker(&app);
    assert_eq!(global.size, Some(GridSize::Large.cell()));
    assert_eq!(global.light, Some(DataColor::new(Color32::from_gray(30))));
    assert_eq!(global.dark, global.light, "matching colors make a solid checkerboard background");
    assert!(matches!(frames_of(&app, true).first().unwrap().fill, Some(PageFill::Color(_))), "Outline keeps its paper");

    app.display_profile.report(crate::display_profile::Reading {
        display: Some("DP-1".into()),
        found: crate::display_profile::Found::Profile { icc: crate::display_profile::tests::p3(), from: "test".into() },
    });
    let active = app.session.active().unwrap();
    let backdrop = super::super::raster::backdrop(&app, active, false).unwrap();
    assert_eq!(backdrop.grid, Some(([[30; 3]; 2], GridSize::Large.cell())));

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(checker(&app), global);
    app.run("view.transparencyGrid", json!({"on": false})).unwrap();
    assert!(matches!(frames_of(&app, false).first().unwrap().fill, Some(PageFill::Color(_))), "the View action still hides the grid");
    app.run("view.transparencyGrid", json!({"on": true})).unwrap();
    app.run("prefs.set", json!({"key": "transparencyGridOverride", "value": false})).unwrap();
    assert_eq!(checker(&app), first);
    app.run("document.activate", json!({"index": 1})).unwrap();
    assert_eq!(checker(&app), second);
}

#[test]
fn drawing_area_bounds_and_void_quads() {
    let app = app_with(1);
    let st = app.session.active().unwrap();
    let da = st.doc.drawing_area();
    assert_eq!(da.width(), 16_383.0);
    assert_eq!(da.height(), 16_383.0);

    // 1. At normal zoom centered on artboard, the view (800x600 pt) is inside the drawing area:
    let normal_view = app.view().unwrap().canvas(app.ui_scaling(), egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
    let void_at_normal = Pasteboard::quads(&normal_view, &[PageFrame::new(da)], &[]);
    assert!(void_at_normal.is_empty(), "inside drawing area: no void should be visible");

    // 2. Zoomed out so the visible area extends far past 16,383 pt:
    let mut zoomed_out_cv = normal_view;
    zoomed_out_cv.zoom = 0.01;
    let void_zoomed_out = Pasteboard::quads(&zoomed_out_cv, &[PageFrame::new(da)], &[]);
    assert!(!void_zoomed_out.is_empty(), "zoomed out: void quads must cover the pasteboard outside drawing area");

    let covers = |p: Point| {
        let s = zoomed_out_cv.to_screen(p);
        void_zoomed_out.iter().any(|q| {
            let (lo, hi) = (
                q.iter().fold(egui::Pos2::new(f32::MAX, f32::MAX), |a, pt| a.min(*pt)),
                q.iter().fold(egui::Pos2::new(f32::MIN, f32::MIN), |a, pt| a.max(*pt)),
            );
            s.x >= lo.x && s.x <= hi.x && s.y >= lo.y && s.y <= hi.y
        })
    };

    // Point on the artboard (100, 100) must NOT be in the void:
    assert!(!covers(Point::new(100.0, 100.0)), "artboard must not be covered by void");
    // Point inside the drawing area (4000, 4000) must NOT be in the void:
    assert!(!covers(Point::new(4000.0, 4000.0)), "drawing area canvas must not be covered by void");
    // Point outside the 16,383 pt drawing area (e.g. 15,000, 15,000) MUST be in the void:
    assert!(covers(Point::new(15_000.0, 15_000.0)), "point outside 16,383 pt must be covered by void");
}
