use craft_geom::Point;
use vectorcraft_engine::doc::CanvasKind;

pub(crate) use vectorcraft_ui_egui::state::*;

mod tests {
    use super::*;

    /// storytold/vectorcraft#2719: 100% in the zoom field matches Actual Size when Display Print Size is on.
    #[test]
    fn zoom_percent_honors_display_print_size_baseline() {
        let print = zoom_baseline(print_ppi(true, None));
        assert!(print > zoom_baseline(None), "an inch in 96 points zooms in past one point per point");
        for display_print_size in [None, print_ppi(true, None)] {
            let baseline = zoom_baseline(display_print_size);
            assert!((zoom_display_percent(baseline, display_print_size) - 100.0).abs() < 1e-9, "{display_print_size:?}");
            assert!((zoom_from_display_percent(100.0, display_print_size) - baseline).abs() < 1e-9, "{display_print_size:?}");
            let up = next_zoom(baseline, true, display_print_size, CanvasKind::Standard, false);
            let down = next_zoom(baseline, false, display_print_size, CanvasKind::Standard, false);
            assert!(up > baseline && down < baseline, "{display_print_size:?}: {down} < {baseline} < {up}");
            assert!(zoom_display_percent(up, display_print_size) > 100.0, "{display_print_size:?}");
        }
    }

    /// #9051: with Display Print Size on, 100% follows the measured density of the display, so an
    /// inch of the document takes as many screen points as an inch of that display holds. A
    /// density that is not finite and positive counts as no measurement.
    #[test]
    fn print_size_follows_the_displays_measured_density() {
        assert_eq!(print_ppi(false, Some(127.0)), None, "the preference off ignores the display");
        let (dense, sparse) = (print_ppi(true, Some(127.0)), print_ppi(true, Some(91.0)));
        assert!(zoom_baseline(dense) > zoom_baseline(print_ppi(true, None)), "a denser display than the reference zooms 100% further in");
        assert!(zoom_baseline(sparse) < zoom_baseline(print_ppi(true, None)), "a sparser one zooms it out");
        assert!((zoom_baseline(dense) * 72.0 - 127.0).abs() < 1e-9, "an inch of the document fills an inch of the display");
        for wrong in [Some(0.0), Some(-5.0), Some(f64::NAN), Some(f64::INFINITY), Some(f64::NEG_INFINITY), None] {
            assert_eq!(print_ppi(true, wrong), print_ppi(true, None), "{wrong:?} is no measurement");
        }
        assert_eq!(print_ppi(true, Some(23.15)), Some(23.15), "a display at a large scale factor has few points to an inch");
        assert_eq!(print_ppi(true, Some(1600.0)), Some(1600.0), "and one at a scale below 1 many");
        assert_eq!(zoom_label(zoom_from_display_percent(100.0, dense), dense), "100%");
        let thin = print_ppi(true, Some(40.0));
        let standard = CanvasKind::Standard;
        assert!(next_zoom(0.0313, false, thin, standard, false) >= 0.0313, "the last stop down stays in the zoom range");
        assert!(next_zoom(600.0, true, print_ppi(true, Some(900.0)), standard, false) <= 640.0, "and the last stop up");
        let reference = print_ppi(true, None);
        assert!(next_zoom(0.0313, false, reference, standard, false) <= 0.0313, "past the last stop, zooming out does not zoom in");
        assert!(next_zoom(640.0, true, thin, standard, false) >= 640.0, "nor zooming in out");
    }

    #[test]
    fn a_document_opens_on_the_artboard_its_file_names_as_active() {
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        let first = doc.artboards[0].clone();
        for id in [2, 3] {
            let x0 = f64::from(id - 1) * 150.0;
            doc.artboards.push(vectorcraft_doc::Artboard { id, rect: craft_geom::Rect::new(x0, 0.0, x0 + 100.0, 100.0), ..first.clone() });
        }
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        for (opened, active) in [(Some(3), 2), (None, 0), (Some(9), 0)] {
            let mut d = doc.clone();
            d.opened_artboard = opened;
            app.session.add_document(d, None);
            app.sync_views();
            assert_eq!(app.view().map(|v| v.artboard), Some(active), "{opened:?}");
        }
        // With the view the document was saved with too.
        doc.opened_artboard = Some(2);
        doc.last_view = Some(vectorcraft_doc::SavedView { name: String::new(), center: Point::new(400.0, 50.0), zoom: 2.0, rotation: 0.0 });
        app.session.add_document(doc, None);
        app.sync_views();
        assert_eq!(app.view().map(|v| (v.artboard, v.zoom)), Some((1, 2.0)));
    }
}
