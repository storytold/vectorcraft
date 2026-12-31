pub(crate) use vectorcraft_ui_egui::panels::swatch_strip::*;

mod tests {
    use egui::{Modifiers, vec2};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_engine::Session;

    use super::show;
    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    include!("../../../ui-egui/src/tests/support/panels/swatch_strip/tests.rs");

    /// The fill and stroke the Fill and Stroke proxies show: the selected rectangle's.
    fn paints(panel: &Panel) -> (Paint, Paint) {
        crate::panels::current_paints(&panel.app())
    }

    /// The swatch a solid paint is linked to.
    fn swatch_of(paint: &Paint) -> Option<String> {
        match paint {
            Paint::Solid { swatch, .. } => swatch.clone(),
            _ => None,
        }
    }

    #[test]
    fn a_click_sets_the_fill_and_a_right_click_or_alt_click_the_stroke() {
        let mut panel = Panel::new(app(), show);
        let fill_active = panel.app().session.fill_active;

        panel.click("Strip Red");
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&fill).as_deref(), Some("Strip Red"), "a click sets the fill");
        assert_ne!(swatch_of(&stroke).as_deref(), Some("Strip Red"), "a click leaves the stroke");

        panel.secondary_click("Strip Green");
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Green"), "a right-click sets the stroke");
        assert_eq!(swatch_of(&fill).as_deref(), Some("Strip Red"), "a right-click leaves the fill");

        panel.click_with("Strip Blue", Modifiers::ALT);
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Blue"), "an Alt-click sets the stroke");
        assert_eq!(swatch_of(&fill).as_deref(), Some("Strip Red"), "an Alt-click leaves the fill");

        assert_eq!(panel.app().session.fill_active, fill_active, "the active proxy stays as it was");
    }

    #[test]
    fn shift_f10_on_the_focused_chip_sets_the_stroke() {
        let mut panel = Panel::new(app(), show);
        let before = paints(&panel);
        panel.focus("Strip Red");
        assert!(panel.focused("Strip Red"), "the chip takes the focus");
        assert_eq!(paints(&panel), before, "focus alone sets nothing");

        panel.key(egui::Key::F10, Modifiers::SHIFT);
        panel.frame();
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Red"), "Shift+F10 sets the stroke");
        assert_eq!(fill, before.0, "Shift+F10 leaves the fill");
    }

    #[test]
    fn a_screen_readers_context_menu_action_sets_the_stroke() {
        let mut panel = Panel::new(app(), show);
        assert!(panel.offers_context_menu("Strip Green"), "the chip offers the context menu action");
        let before = paints(&panel).0;
        panel.show_context_menu("Strip Green");
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Green"), "the action sets the stroke");
        assert_eq!(fill, before, "the action leaves the fill");
    }

    #[test]
    fn a_right_drag_from_outside_onto_a_chip_leaves_the_stroke() {
        let mut panel = Panel::new(app(), show);
        let before = paints(&panel).1;
        let chip = panel.rect("Strip Green");
        let outside = egui::pos2(chip.center().x, chip.bottom() + chip.height() * 3.0);
        let button =
            |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(outside)]);
        panel.frame_with(vec![button(outside, true)]);
        panel.frame_with(vec![egui::Event::PointerMoved(chip.center())]);
        panel.frame_with(vec![button(chip.center(), false)]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "a right-button release on a chip whose press began elsewhere sets nothing");

        panel.frame_with(vec![
            egui::Event::PointerMoved(outside),
            button(outside, true),
            egui::Event::PointerMoved(chip.center()),
            button(chip.center(), false),
        ]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "the same gesture within one frame sets nothing either");

        panel.secondary_click("Strip Green");
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "a right-click on the chip still sets the stroke");
    }

    #[test]
    fn the_strip_cancels_interrupted_secondary_presses() {
        use egui::{Event, PointerButton};

        for cancel in [Event::PointerGone, Event::WindowFocused(false)] {
            let mut panel = Panel::new(app(), show);
            let before = paints(&panel);
            let at = panel.rect("Strip Green").center();
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
            panel.frame_with(vec![cancel.clone(), Event::WindowFocused(true), Event::PointerMoved(at), button(false)]);
            panel.frame();
            assert_eq!(paints(&panel), before, "{cancel:?} cancels the press");

            panel.frame_with(vec![Event::PointerMoved(at), button(true)]);
            panel.frame_with(vec![button(false), Event::PointerGone]);
            panel.frame();
            assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "the release comes before the pointer leaves");
        }
    }

    #[test]
    fn a_right_click_counts_for_the_swatch_pressed_when_the_list_reorders_under_it() {
        let mut panel = Panel::new(app(), show);
        let from = panel.rect("Strip Red").center();
        let button =
            |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(from)]);
        panel.frame_with(vec![button(from, true)]);
        panel.app().run("swatch.move", json!({"names": ["Strip Blue"], "to": 0})).unwrap();
        panel.frame();
        let to = panel.rect("Strip Red").center();
        assert_ne!(from, to, "the move shifts the pressed chip: {from:?}");
        panel.frame_with(vec![egui::Event::PointerMoved(to), button(to, false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Red"), "the release on the same swatch sets the stroke");
    }

    #[test]
    fn a_click_counts_for_the_swatch_pressed_when_another_moves_in_under_it() {
        let mut panel = Panel::new(app(), show);
        let from = panel.rect("Strip Red").center();
        let button = |pressed| egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(from)]);
        panel.frame_with(vec![button(true)]);
        panel.app().run("swatch.move", json!({"names": ["Strip Blue"], "to": 0})).unwrap();
        panel.frame();
        assert!(!panel.rect("Strip Red").contains(from), "the move takes the pressed chip from under the pointer");
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).0).as_deref(), Some("Strip Red"), "the click sets the pressed swatch, not the one that moved in");
    }

    #[test]
    fn a_click_released_in_another_document_leaves_its_fill() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("swatch.new", json!({"name": "Strip Green", "color": "#22aa44", "global": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, show);
        let at = panel.rect("Strip Green").center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.frame_with(vec![button(true)]);
        assert!(panel.app().session.set_active(0), "the first document becomes active");
        panel.frame();
        let before = paints(&panel).0;
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(paints(&panel).0, before, "a press in one document and a release in another set nothing");
    }

    #[test]
    fn a_right_click_in_the_frame_the_strip_remeasures_still_sets_the_stroke() {
        let mut panel = Panel::new(app(), show);
        panel.room(vec2(4000.0, 200.0)).frame();
        panel.frame();
        let at = panel.rect("Strip Green").center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        // A new width makes the strip measure itself again in the frame that carries the press.
        panel.room(vec2(3000.0, 200.0));
        panel.frame_with(vec![button(true)]);
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "the right-click sets the stroke");
    }

    #[test]
    fn a_right_release_in_another_document_leaves_its_stroke() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("swatch.new", json!({"name": "Strip Green", "color": "#22aa44", "global": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, show);
        let from = panel.rect("Strip Green").center();
        let button =
            |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(from)]);
        panel.frame_with(vec![button(from, true)]);
        assert!(panel.app().session.set_active(0), "the first document becomes active");
        panel.frame();
        let before = paints(&panel).1;
        let to = panel.rect("Strip Green").center();
        panel.frame_with(vec![egui::Event::PointerMoved(to), button(to, false)]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "a press in one document and a release in another set nothing");
    }

    /// The strip measured first in an invisible sizing pass elsewhere on the screen, with the same scope id, then shown.
    fn measured(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        let away = ui.max_rect().translate(vec2(5000.0, 5000.0));
        let mut sizing = ui.new_child(egui::UiBuilder::new().scope_id(ui.scope_id()).max_rect(away).sizing_pass().invisible());
        show(app, &mut sizing);
        show(app, ui);
    }

    #[test]
    fn a_sizing_pass_leaves_the_right_click_to_the_shown_strip() {
        let mut panel = Panel::new(app(), measured);
        let at = panel.rect("Strip Green").center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.frame_with(vec![button(true)]);
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "the shown strip's right-click sets the stroke");

        let steps = |panel: &Panel| panel.app().session.active().map_or(0, |st| st.history.undo.len());
        let before = steps(&panel);
        panel.focus("Strip Blue");
        panel.key(egui::Key::F10, Modifiers::SHIFT);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Blue"), "Shift+F10 on the shown strip sets the stroke");
        assert_eq!(steps(&panel), before + 1, "the sizing pass and the shown strip set it once between them");
    }

    thread_local! {
        /// Whether [`covered`] draws its cover.
        static COVER: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    }

    /// The strip with a foreground area covering the first 400 by 400 points while [`COVER`] is set.
    fn covered(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        show(app, ui);
        if COVER.with(|c| c.get()) {
            egui::Area::new(egui::Id::unique("strip-cover")).order(egui::Order::Foreground).fixed_pos(egui::pos2(0.0, 0.0)).show(ui.ctx(), |ui| {
                ui.allocate_exact_size(vec2(400.0, 400.0), egui::Sense::click());
            });
        }
    }

    #[test]
    fn a_right_press_on_a_layer_covering_a_chip_leaves_the_stroke() {
        COVER.with(|c| c.set(true));
        let mut panel = Panel::new(app(), covered);
        let before = paints(&panel).1;
        let at = panel.rect("Strip Green").center();
        assert!(at.x < 400.0 && at.y < 400.0, "the cover lies over the chip: {at:?}");
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.frame_with(vec![button(true)]);
        // The cover goes away while the button is down, so the release lands on the chip itself.
        COVER.with(|c| c.set(false));
        panel.frame();
        panel.frame();
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "a press on the covering layer does not count as a press on the chip");

        panel.secondary_click("Strip Green");
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "with the cover gone a right-click reaches the chip");
    }

    #[test]
    fn the_none_chip_comes_first_and_takes_the_paint_off() {
        let mut panel = Panel::new(app(), show);
        let none = panel.rect("None");
        let red = panel.rect("Strip Red");
        assert!(none.left() < red.left() || none.top() < red.top(), "the None chip comes before the swatches: {none:?} {red:?}");

        panel.click("Strip Red");
        panel.click("None");
        assert!(paints(&panel).0.is_none(), "a click on None takes the fill off");
        panel.secondary_click("None");
        assert!(paints(&panel).1.is_none(), "a right-click on None takes the stroke off");
    }

    #[test]
    fn only_color_swatches_get_chips() {
        let panel = Panel::new(app(), show);
        assert!(panel.shows("Strip Red"), "a color swatch has a chip");
        assert!(!panel.shows("Strip Ramp"), "a gradient swatch has none");
    }

    #[test]
    fn two_swatches_with_one_name_keep_a_chip_each() {
        let mut app = app();
        let st = app.session.doc_mut().expect("a document");
        let green = std::sync::Arc::make_mut(&mut st.doc).swatch_mut("Strip Green").expect("the green swatch");
        green.name = "Strip Red".to_owned();
        let panel = Panel::new(app, show);
        assert_eq!(panel.count_named("Strip Red"), 2, "each of the two swatches named Strip Red has a control of its own");
    }

    #[test]
    fn the_chips_run_along_a_wide_strip_and_wrap_down_a_narrow_one() {
        let mut panel = Panel::new(app(), show);
        let names = ["None", "Strip Red", "Strip Green", "Strip Blue"];

        panel.room(vec2(4000.0, 200.0)).frame();
        panel.frame();
        let rects: Vec<_> = names.iter().map(|n| panel.rect(n)).collect();
        for pair in rects.windows(2) {
            assert!((pair[0].center().y - pair[1].center().y).abs() < 1.0, "the chips share one line: {pair:?}");
            assert!(pair[0].right() <= pair[1].left(), "each chip lies after the one before it without overlapping: {pair:?}");
        }

        let one_chip = rects[0].width();
        panel.room(vec2(one_chip * 2.5, 2000.0)).frame();
        panel.frame();
        let first = panel.rect("None");
        let last = panel.rect("Strip Blue");
        assert!(last.top() >= first.bottom(), "in a narrow column a later chip wraps below the first: {first:?} {last:?}");
        assert!(last.right() <= one_chip * 2.5 + 0.5, "the chips stay inside the column: {last:?}");
    }

    /// In a CMYK document a chip shows an out-of-gamut swatch as its nearest CMYK reproduction; a click sets the
    /// swatch's own color. An RGB document's chip shows the swatch's color.
    #[test]
    fn a_cmyk_documents_chips_show_printable_colors() {
        use crate::tests::panel_harness::{assert_shown_printable, previews_of};
        use vectorcraft_color::Color;

        let blue = Color::rgb8(0, 0, 255);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        app.run("swatch.new", json!({"name": "Vivid Blue", "color": "#0000ff", "keepModel": true})).unwrap();
        let mut panel = Panel::new(app, show);
        assert_shown_printable(&mut panel, blue, 1);
        panel.click("Vivid Blue");
        assert_eq!(paints(&panel).0.color(), Some(blue), "the click sets the stored color");

        panel.app().run("file.documentColorMode", json!({"mode": "rgb", "convert": false})).unwrap();
        panel.frame();
        assert_eq!(previews_of(&mut panel, blue), 1, "an RGB document shows the blue itself");
    }
}
