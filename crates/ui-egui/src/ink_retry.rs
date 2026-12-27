//! Thumbnails and other small pictures of art that leave out a CMYK image, for want of memory for
//! its inks, are made again while they are shown, as the canvas's frame is
//! ([`crate::CanvasCache::no_inks`]): the framework keeps a picture until its revision changes, and
//! memory coming back changes no document. [`InkRetry`] is for the pictures of the framework's
//! thumbnail stores, [`KeptPicture`] for those the app keeps itself.

pub(crate) use vectorcraft_ui_dialogs::ink_retry::{InkRetry, KeptPicture};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::INKS_RETRY_SECS;

    /// A memoized view, which otherwise adds its last run again, runs once the picture it shows is to
    /// be made again.
    #[test]
    fn a_memoized_view_runs_when_its_picture_is_due() {
        use craft::ui::contract::{MemoView, Show as _};
        thread_local! {
            static RUNS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
            static TRIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        }
        fn body(_: &mut (), ui: &mut egui::Ui) {
            RUNS.set(RUNS.get() + 1);
            TRIES.set(KeptPicture::new(ui.ctx(), "ink-retry-test-memo", 1).tries());
            craft::ui::display::Text::new("Picture").show(ui);
        }
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        let mut frame = |time: f64| {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0)));
            let raw = egui::RawInput { screen_rect, time: Some(time), ..Default::default() };
            crate::testing::part_frame(&mut app, &ctx, raw, |_, ui| {
                let _ = MemoView::new("picture", (), body).show(ui);
            });
        };
        vectorcraft_ui_dialogs::ink_retry::testing::lacks_image("ink-retry-test-memo", 1);
        for i in 0..5 {
            frame(1.0 + f64::from(i) / 100.0);
        }
        let (runs, tries) = (RUNS.get(), TRIES.get());
        assert!(runs > 0);
        frame(1.0 + INKS_RETRY_SECS / 2.0);
        assert_eq!(RUNS.get(), runs, "the view is added again");
        frame(1.1 + INKS_RETRY_SECS);
        assert!(RUNS.get() > runs, "the view runs");
        assert_eq!(TRIES.get(), tries + 1, "and its picture is made again");
    }
}
