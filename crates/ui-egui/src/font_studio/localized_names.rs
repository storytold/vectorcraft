//! Localized names in the Create Font window: the font's names and links in languages other than US English.

use vectorcraft_engine::font_export::{LocalizedField, LocalizedName};

use super::*;

/// The field values and the last error from Set localized name.
#[derive(Clone, Debug, Default)]
pub(super) struct State {
    language: String,
    field: LocalizedField,
    text: String,
    pub(super) set_error: Option<String>,
}

fn field_label(field: LocalizedField) -> &'static str {
    match field {
        LocalizedField::Family => tl_later!("Family"),
        LocalizedField::Style => tl_later!("Family style"),
        LocalizedField::FullName => tl_later!("Full name"),
        LocalizedField::Copyright => tl_later!("Copyright"),
        LocalizedField::Trademark => tl_later!("Trademark"),
        LocalizedField::Manufacturer => tl_later!("Manufacturer"),
        LocalizedField::Designer => tl_later!("Designer"),
        LocalizedField::Description => tl_later!("Description"),
        LocalizedField::VendorUrl => tl_later!("Manufacturer website"),
        LocalizedField::DesignerUrl => tl_later!("Designer website"),
        LocalizedField::License => tl_later!("License text"),
        LocalizedField::LicenseUrl => tl_later!("License website"),
    }
}

/// The language and the field of `name`, which tell it from the other names.
fn name_label(name: &LocalizedName, lang: crate::i18n::Lang) -> String {
    format!("{} {}", name.language, crate::i18n::tr(lang, field_label(name.field)))
}

/// Shows the section of the Info tab. → whether a setting changed.
pub(super) fn show(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> bool {
    let mut changed = false;
    section(ui, crate::i18n::tr(lang, "Localized names"), |ui| {
        let (set, text) = name_fields(ui, studio, lang);
        changed |= set;
        changed |= name_list(ui, studio, text, lang);
    });
    changed
}

/// The fields that set a name. → whether a name changed, and the text field.
fn name_fields(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> (bool, egui::Id) {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    Text::new(tr("The names above are in US English. Add the names that the font has in other languages.")).show(ui);
    let state = &mut studio.localized_names;
    let fields = LocalizedField::ALL.map(|field| Entry::new(field, tr(field_label(field))));
    field_pair(ui, "localized-name", |ui| {
        wide_text(ui, tr("Language tag (for example fr-FR)"), 1, &mut state.language);
        Stack::new().fill_width().show(ui, |ui, _| {
            let caption = tr("Name to localize");
            Text::new(caption).show(ui);
            let select = Select::new(caption, Bind::given(state.field), &fields).sizing(Sizing::FillWidth);
            if let Some(&field) = select.show(ui).events.committed() {
                state.field = field;
            }
        });
    });
    let lines = if state.field.has_lines() { 2 } else { 1 };
    let (text, _) = wide_text(ui, tr("Localized text"), lines, &mut state.text);
    if !Button::new(tr("Set localized name")).show(ui).clicked() {
        return (false, text);
    }
    let name = LocalizedName { language: state.language.trim().to_owned(), field: state.field, text: state.text.clone() };
    let label = name_label(&name, lang);
    match studio.features.metadata.set_localized_name(name) {
        Ok(changed) => {
            announce(ui.ctx(), format!("{} {label}", tr("Localized name set:")), Politeness::Polite);
            // The language stays for the next name in it.
            state.text.clear();
            if state.set_error.take().is_some_and(|error| error == studio.error) && !changed {
                studio.error.clear();
            }
            (changed, text)
        }
        Err(error) => {
            studio.fail(error.clone());
            studio.localized_names.set_error = Some(error);
            (false, text)
        }
    }
}

/// The list of the names. Edit puts a name in the fields above and focuses `text`. → whether a name was removed.
fn name_list(ui: &mut egui::Ui, studio: &mut Studio, text: egui::Id, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let names = &mut studio.features.metadata.localized_names;
    if names.is_empty() {
        return false;
    }
    let (mut edit, mut remove) = (None, None);
    control_list(ui, "localized-names", 170., |ui, view| {
        for (index, name) in names.iter().enumerate() {
            // The buttons stand in one column at the end of the rows.
            let row = Grid::new(&import_fonts::LINE).fill_width().id_salt((name.language.as_str(), name.field.name_id()));
            row.show(ui, |ui, _| {
                let label = name_label(name, lang);
                Text::new(format!("{label}: {}", name.text)).show(ui);
                Row::new().show(ui, |ui, _| {
                    let button = Button::new(format!("{} {label}", tr("Edit"))).painted(tr("Edit")).show(ui);
                    reveal_in_list(&button, view);
                    if button.clicked() {
                        edit = Some(name.clone());
                    }
                    let button = Button::new(format!("{} {label}", tr("Remove"))).painted(tr("Remove")).show(ui);
                    reveal_in_list(&button, view);
                    if button.clicked() {
                        remove = Some((index, button.has_focus()));
                    }
                });
            });
        }
    });
    if let Some(LocalizedName { language, field, text: value }) = edit {
        let state = &mut studio.localized_names;
        state.language = language;
        state.field = field;
        state.text = value;
        focus::request(ui.ctx(), FocusTarget::Id(text));
    }
    let Some((index, had_focus)) = remove else { return false };
    let removed = names.remove(index);
    announce(ui.ctx(), format!("{} {}", tr("Localized name removed:"), name_label(&removed, lang)), Politeness::Polite);
    if had_focus {
        focus::request(ui.ctx(), FocusTarget::Id(text));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::tests::{open_section, open_tab, studio_with_a_clean_glyph};
    use super::*;
    use crate::tests::panel_harness::Panel;

    fn studio(panel: &Panel) -> Studio {
        panel.app().ui.font_studio.clone().unwrap()
    }

    fn set(panel: &mut Panel, language: &str, text: &str) {
        panel.set_text("Language tag (for example fr-FR)", language);
        panel.set_text("Localized text", text);
        panel.click("Set localized name");
        panel.frame();
    }

    fn with_family() -> Panel {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Info");
        open_section(&mut panel, "Localized names");
        set(&mut panel, "FR-fr", "Affiche");
        panel
    }

    fn family(text: &str) -> LocalizedName {
        LocalizedName { language: "fr-FR".into(), field: LocalizedField::Family, text: text.into() }
    }

    #[test]
    fn the_section_sets_edits_and_removes_names() {
        let mut panel = with_family();
        assert_eq!(studio(&panel).features.metadata.localized_names, [family("Affiche")]);
        assert_eq!(studio(&panel).localized_names.text, "", "the text field is ready for the next name");

        panel.click("Edit fr-FR Family");
        panel.frame();
        panel.frame();
        assert!(panel.focused("Localized text"));
        assert_eq!(studio(&panel).localized_names.text, "Affiche");
        set(&mut panel, "fr-FR", "Placard");
        assert_eq!(studio(&panel).features.metadata.localized_names, [family("Placard")]);

        panel.click("Name to localize");
        panel.frame();
        panel.click_menu_item("Family style");
        panel.frame();
        set(&mut panel, "fr-FR", "Gras");
        assert!(panel.take_said().iter().any(|said| said == "Localized name set: fr-FR Family style"));
        panel.click("Remove fr-FR Family");
        panel.frame();
        assert!(panel.take_said().iter().any(|said| said == "Localized name removed: fr-FR Family"));
        let style = LocalizedName { language: "fr-FR".into(), field: LocalizedField::Style, text: "Gras".into() };
        assert_eq!(studio(&panel).features.metadata.localized_names, [style]);
    }

    #[test]
    fn a_name_that_cannot_be_set_shows_why_and_keeps_the_fields() {
        let mut panel = with_family();
        set(&mut panel, "not a language", "Plakat");
        let after = studio(&panel);
        assert!(after.error.ends_with("\nnot a language"), "{}", after.error);
        assert_eq!((after.localized_names.language.as_str(), after.localized_names.text.as_str()), ("not a language", "Plakat"));
        assert_eq!(after.features.metadata.localized_names, [family("Affiche")]);

        set(&mut panel, "fr-FR", "Affiche");
        let after = studio(&panel);
        assert_eq!(after.error, "", "setting the same name clears its earlier error");
        assert_eq!(after.features.metadata.localized_names, [family("Affiche")]);

        set(&mut panel, "not a language", "Plakat");
        let unrelated = "The font could not be exported.";
        panel.app().ui.font_studio.as_mut().unwrap().error = unrelated.into();
        set(&mut panel, "fr-FR", "Affiche");
        assert_eq!(studio(&panel).error, unrelated);

        // The same error of another action stays.
        set(&mut panel, "not a language", "Plakat");
        let error = studio(&panel).error;
        assert!(error.ends_with("\nnot a language"), "{error}");
        panel.app().ui.font_studio.as_mut().unwrap().fail(error.clone());
        set(&mut panel, "fr-FR", "Affiche");
        assert_eq!(studio(&panel).error, error);
    }

    #[test]
    fn removing_a_name_from_the_keyboard_focuses_the_text_field() {
        let mut panel = with_family();
        panel.focus("Remove fr-FR Family");
        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(studio(&panel).features.metadata.localized_names.is_empty());
        assert!(panel.focused("Localized text"));
    }
}
