pub(crate) use vectorcraft_ui_egui::theme::*;

mod tests {
    use super::*;

    /// Preferences saves a brightness by its id, and old settings files hold its label, in any
    /// case; any other text is not a brightness.
    #[test]
    fn brightness_reads_saved_ids_and_old_labels() {
        assert_eq!(Brightness::MediumDark.id(), "mediumDark", "the id Preferences saves");
        assert_eq!(Brightness::parse("mediumDark"), Some(Brightness::MediumDark));
        assert_eq!(Brightness::parse("Medium Light"), Some(Brightness::MediumLight));
        assert_eq!(Brightness::parse("LIGHT"), Some(Brightness::Light));
        assert_eq!(Brightness::parse("medium"), None);
        assert_eq!(Brightness::parse(""), None);
    }

    /// Home keeps the framework's page gaps for each density even as the app widens the general gaps. Compact
    /// Home's margin gives its content two more points to fit the template grid's wider inset.
    #[test]
    fn home_keeps_its_page_gaps_with_the_larger_form_gaps() {
        use craft::theme::Size;
        use craft::ui::runtime::env::{Env, RootEnv};
        use craft::ui::testing::Fixture;
        use std::cell::Cell;
        use std::rc::Rc;
        for density in [Size::Compact, Size::Comfortable] {
            let seen = Rc::new(Cell::new(None));
            let seen_in = Rc::clone(&seen);
            let mut fixture = Fixture::new(move |ui| seen_in.set(Some(Env::of(ui).tokens.size.page)));
            let mut root = RootEnv::new().density(density);
            root.sizes = app_sizes();
            fixture.root(root);
            fixture.frame(vec![]);
            let page = seen.get().expect("the fixture drew a frame");
            let framework = &craft::theme::sizes::builtin(density).base;
            assert_eq!(page.gap, framework.size.page.gap, "{density:?} page gaps");
            let wider_inset = craft::theme::sizes::builtin(Size::Comfortable).base.space.gap.inline - framework.space.gap.inline;
            let margin = framework.size.page.margin - wider_inset;
            assert_eq!(page.margin, margin, "{density:?} page margin");
        }
    }
}
