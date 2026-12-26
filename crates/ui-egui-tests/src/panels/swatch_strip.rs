pub(crate) use vectorcraft_ui_egui::panels::swatch_strip::*;

mod tests {
    use egui::vec2;
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::show;
    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    include!("../../../ui-egui/src/tests/support/panels/swatch_strip/tests.rs");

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
}
