use vectorcraft_ui_egui::{
    VectorcraftApp,
    dialogs::{new_document_without_dialog as create_without_dialog, open_new_document as open},
};

mod tests {
    use crate::tests::panel_harness::Panel;
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/new_document/tests.rs");

    /// New Without Dialog makes the document the dialog opens on: the copied art's size with the preference on, and
    /// the most recent entry with it off.
    #[test]
    fn new_without_dialog_uses_the_copied_art_size_when_enabled() {
        let mut app = copied_rectangle(300.0, 500.0, true);
        let bounds = app.session.clipboard.bounds().unwrap();
        create_without_dialog(&mut app).unwrap();
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert_eq!((board.width(), board.height()), (bounds.width(), bounds.height()));

        let mut app = copied_rectangle(300.0, 500.0, false);
        let bounds = app.session.clipboard.bounds().unwrap();
        create_without_dialog(&mut app).unwrap();
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert_ne!((board.width(), board.height()), (bounds.width(), bounds.height()));
    }

    /// A Social card's name leaves its size to the card's size line, so a long translation is not cut. Presets that
    /// only their sizes tell apart keep them in their names.
    #[test]
    fn social_cards_draw_their_names_whole_in_german() {
        use crate::i18n::LangExt as _;
        let lang = crate::i18n::Lang::from_code("de").unwrap();
        let mut app = app();
        app.session.prefs.interface_language = "de".into();
        crate::i18n::set_current(lang);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1440.0, 900.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        panel.click(crate::i18n::tr(lang, "Social"));
        panel.frame();
        let cut = panel.cut_texts();
        let shown = panel.texts();
        let post = crate::i18n::tr(lang, "Social Square Post 1080×1080").strip_suffix(" 1080×1080").unwrap();
        assert_eq!(panel.painted(post).len(), 1, "the name without its size: {shown:?}");
        assert!(!cut.iter().any(|t| t == post), "the name is whole: {cut:?}");
        let size = |t: &str| t.starts_with("1080 × 1080 ");
        assert_eq!(shown.iter().filter(|(t, _)| size(t)).count(), 1, "the size is on its own line: {shown:?}");
        assert!(!cut.iter().any(|t| size(t)), "the size is whole: {cut:?}");
        panel.click(crate::i18n::tr(lang, "Mobile"));
        panel.frame();
        let phone = crate::i18n::tr(lang, "Phone 390×844");
        assert!(phone.ends_with("390×844"));
        assert_eq!(panel.painted(phone).len(), 1, "one phone of several keeps its size: {:?}", panel.texts());
    }
}
