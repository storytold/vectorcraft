use egui::pos2;
use serde_json::{Value, json};
use vectorcraft_text::FontDb;

use super::*;

include!("../../../../ui-egui/src/tests/support/canvas/alternates_bar/tests.rs");

#[test]
fn vertical_character_alternates_stay_clear_of_a_wide_pinned_task_bar() {
    use crate::tests::taskbar::{BAR, on_canvas};
    use craft::ui::canvas_controls::TaskBarPlace;
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font};

    crate::i18n::set_current(crate::i18n::Lang::EN);
    FontDb::global().add_font(alternates_font(true).expect("the test font builds"));
    let (mut app, id) = editing("xay", true);
    app.run("text.setRangeStyle", json!({"id": id, "font": alternates_family(true)})).unwrap();
    select(&mut app, 1, 2);
    app.ui.task_bar = true;
    let key = (app.session.active().unwrap().uid, false);
    app.ui.task_bar_place.set(key, TaskBarPlace::new(true, Some([0.0, 0.0])));

    on_canvas(&mut app, |rig| {
        let bar_at_origin = rig.target(BAR).expect("the Contextual Task Bar shows").rect;
        let alternates = rig.target("Character Alternates").expect("the selected vertical letter has alternates").rect;
        let overlap = (bar_at_origin.width() / 8.0).min(alternates.width() / 2.0);
        let desired = pos2(alternates.left() + overlap - bar_at_origin.width(), alternates.top());
        let offset = desired - bar_at_origin.min;
        rig.app().ui.task_bar_place.set(key, TaskBarPlace::new(true, Some(offset.into())));

        let bar = rig.target(BAR).expect("the pinned task bar still shows").rect;
        assert!(bar.intersects(alternates), "the pinned task bar reaches where the alternates were: {bar:?} and {alternates:?}");
        let moved = rig.target("Character Alternates").expect("the alternate glyphs stay visible").rect;
        assert!(!bar.intersects(moved), "the row stays clear of the pinned task bar: {moved:?} and {bar:?}");
    });
}
