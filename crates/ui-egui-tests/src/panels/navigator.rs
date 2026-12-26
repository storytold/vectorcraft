use egui::{Rect, Ui, pos2};
use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::navigator::*;

mod tests {
    use super::*;

    #[test]
    fn navigator_reports_a_malformed_zoom_entry() {
        assert_malformed_zoom_entry_reported(show);
    }

    #[test]
    fn status_bar_reports_a_malformed_zoom_entry() {
        assert_malformed_zoom_entry_reported(crate::chrome::status_bar);
    }

    fn assert_malformed_zoom_entry_reported(draw: fn(&mut VectorcraftApp, &mut Ui)) {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.view_mut().unwrap().rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(460.0, 260.0));
        app.run("view.setZoom", json!({"zoom": 100})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, draw);
        panel.app().ui.status.clear();
        let decimal = craft::i18n::Format::new(&craft::i18n::Region::system(), craft::i18n::Digits::Latin).number_ungrouped(0.2, 1);
        let mark = decimal.strip_prefix('0').unwrap().strip_suffix('2').unwrap();
        panel.type_into("Zoom", &format!("80{mark}{mark}2"));
        {
            let app = panel.app();
            assert!((app.view().unwrap().zoom - 0.8).abs() < 1e-9, "applies the valid prefix");
            assert!(app.ui.status.contains("Closest value inserted"), "reports the partial entry: {:?}", app.ui.status);
        }
        panel.app().ui.status.clear();
        panel.type_into("Zoom", "200");
        {
            let app = panel.app();
            assert!((app.view().unwrap().zoom - 2.0).abs() < 1e-9, "still accepts a valid entry");
            assert!(!app.ui.status.contains("Closest value inserted"), "does not warn for a valid entry");
        }
    }

    /// At UI Scaling 150% the panel's zoom field shows the zoom `view.setZoom` set, and a zoom typed into it is the
    /// zoom the view gets, as at 100%: 200% gives the view the zoom `view.setZoom` gives for 200%.
    #[test]
    fn the_zoom_field_sets_the_typed_zoom_at_any_ui_scaling() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.session.prefs.ui_scaling = 1.5;
        app.view_mut().unwrap().rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(460.0, 260.0));
        app.run("view.setZoom", json!({"zoom": 200})).unwrap();
        let wanted = app.view().unwrap().zoom;
        app.run("view.setZoom", json!({"zoom": 100})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        assert!((panel.ctx().zoom_factor() - 1.5).abs() < 1e-6, "the interface is zoomed by UI Scaling");
        let shown = |panel: &crate::tests::panel_harness::Panel| panel.value("Zoom").unwrap_or_default();
        assert!(shown(&panel).starts_with("100"), "the field shows the zoom view.setZoom set: {}", shown(&panel));
        panel.type_into("Zoom", "200");
        let zoom = panel.app().view().unwrap().zoom;
        assert!((zoom - wanted).abs() < 1e-9, "typing 200% gives the zoom of view.setZoom 200%: {zoom}, not {wanted}");
        assert!(shown(&panel).starts_with("200"), "the field shows the typed zoom: {}", shown(&panel));
    }

    /// View Artboard Contents Only is on by default, and on for UI state saved without it, whether
    /// the panel's options are missing or saved before the option existed; a saved off stays off.
    #[test]
    fn view_artboard_contents_only_is_on_by_default_and_a_saved_off_stays_off() {
        assert!(PanelOptions::default().view_artboard_contents_only);
        let none: crate::UiState = serde_json::from_value(json!({})).unwrap();
        assert!(none.navigator_panel.view_artboard_contents_only, "UI state saved without the panel's options");
        let older: crate::UiState = serde_json::from_value(json!({"navigator_panel": {"color": "#123456", "solidDashes": true}})).unwrap();
        let o = &older.navigator_panel;
        assert!(o.view_artboard_contents_only && o.solid_dashes && o.color == "#123456", "options saved before the option existed: {o:?}");
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.ui.navigator_panel.view_artboard_contents_only);
        let set = app.run("ui.navigatorPanelOptions", json!({"viewArtboardContentsOnly": false})).unwrap();
        assert_eq!(set, json!({"color": "#ff3030", "solidDashes": false, "viewArtboardContentsOnly": false}));
        let back: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert!(!back.navigator_panel.view_artboard_contents_only, "a saved off stays off");
    }
}
