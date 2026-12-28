//! The optical size section of the Create Font window: the drawings for other point sizes, and the named instances there.

use vectorcraft_engine::font_export::{LocationInstance, LocationMaster, OPTICAL_SIZES};

use super::*;

/// What the fields of the section hold before their buttons use them.
#[derive(Clone, Debug)]
pub(super) struct State {
    pub(super) master: LocationMaster,
    pub(super) instance: LocationInstance,
    /// The last error of the two buttons, which their next success takes away.
    pub(super) refused: String,
}

impl Default for State {
    fn default() -> Self {
        let (weight, optical_size) = (400, 72);
        Self {
            master: LocationMaster { weight, optical_size, rules: String::new() },
            instance: LocationInstance { weight, optical_size, name: String::new() },
            refused: String::new(),
        }
    }
}

impl Studio {
    /// Shows why a master or an instance was refused.
    fn refuse_location(&mut self, error: String) {
        self.fail(error.clone());
        self.optical_masters.refused = error;
    }

    /// Takes the error of [`Studio::refuse_location`] away, also where the settings stay as they are.
    fn accept_location(&mut self) {
        let refused = std::mem::take(&mut self.optical_masters.refused);
        if self.error == refused {
            self.error.clear();
        }
    }
}

/// Shows the section of the Style tab. → whether a setting changed.
pub(super) fn show(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> bool {
    let mut changed = false;
    section(ui, crate::i18n::tr(lang, "Optical size"), |ui| {
        let (masters_changed, rules) = master_fields(ui, studio, lang);
        changed |= masters_changed;
        changed |= instance_fields(ui, studio, rules, lang);
        changed |= preview_field(ui, studio, lang);
    });
    changed
}

/// How the lists name a place on the two axes.
fn place(weight: u16, optical_size: u16) -> String {
    format!("{weight}, {optical_size} pt")
}

/// The fields that set the masters at a weight and size, and the list of the masters. → whether a setting changed, and
/// the field of the rules.
fn master_fields(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> (bool, egui::Id) {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut changed = false;
    Text::new(tr("Draw glyphs for other point sizes. The font gets an optical size axis from the smallest to the largest size.")).show(ui);
    changed |= captioned_number(ui, tr("Size of the regular drawings (pt)"), &mut studio.features.optical_size, OPTICAL_SIZES);
    let fields = &mut studio.optical_masters.master;
    field_pair(ui, "optical-master", |ui| {
        field_cell(ui, "weight", |ui| {
            captioned_number(ui, tr("Master weight"), &mut fields.weight, 400..=900);
        });
        field_cell(ui, "size", |ui| {
            captioned_number(ui, tr("Master size (pt)"), &mut fields.optical_size, OPTICAL_SIZES);
        });
    });
    let (rules, _) = wide_text(ui, tr("Master rules at this weight and size (A=B)"), 1, &mut fields.rules);
    if Button::new(tr("Set master")).enabled(!fields.rules.trim().is_empty()).show(ui).clicked() {
        let master = LocationMaster { rules: fields.rules.trim().to_owned(), ..fields.clone() };
        let before = studio.features.location_masters.clone();
        match studio.features.set_location_master(master) {
            Ok(()) => {
                changed |= before != studio.features.location_masters;
                studio.optical_masters.master.rules.clear();
                studio.accept_location();
            }
            Err(error) => studio.refuse_location(error),
        }
    }

    let masters = &mut studio.features.location_masters;
    if masters.is_empty() {
        return (changed, rules);
    }
    let (mut edit, mut remove) = (None, None);
    control_list(ui, "optical-masters", 170., |ui, view| {
        for (index, master) in masters.iter().enumerate() {
            let place = place(master.weight, master.optical_size);
            button_row(ui, (master.weight, master.optical_size), &format!("{place} · {}", master.rules), |ui| {
                let button = Button::new(format!("{} {place}", tr("Edit master"))).painted(tr("Edit master")).show(ui);
                reveal_in_list(&button, view);
                if button.clicked() {
                    edit = Some(master.clone());
                }
                let button = Button::new(format!("{} {place}", tr("Remove master"))).painted(tr("Remove master")).show(ui);
                reveal_in_list(&button, view);
                if button.clicked() {
                    remove = Some((index, button.has_focus()));
                }
            });
        }
    });
    if let Some(master) = edit {
        studio.optical_masters.master = master;
        focus::request(ui.ctx(), FocusTarget::Id(rules));
    }
    if let Some((index, had_focus)) = remove {
        masters.remove(index);
        if had_focus {
            focus::request(ui.ctx(), FocusTarget::Id(rules));
        }
        changed = true;
    }
    (changed, rules)
}

/// The fields that name an instance at a weight and size, and the list of the instances. They need a master. `rules` is
/// the field that takes the focus when these fields go away.
fn instance_fields(ui: &mut egui::Ui, studio: &mut Studio, rules: egui::Id, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    if studio.features.location_masters.is_empty() && studio.features.location_instances.is_empty() {
        return false;
    }
    let mut changed = false;
    Text::new(tr("Named instances at a size")).show(ui);
    let fields = &mut studio.optical_masters.instance;
    field_pair(ui, "optical-instance", |ui| {
        field_cell(ui, "weight", |ui| {
            captioned_number(ui, tr("Instance weight"), &mut fields.weight, 400..=900);
        });
        field_cell(ui, "size", |ui| {
            captioned_number(ui, tr("Instance size (pt)"), &mut fields.optical_size, OPTICAL_SIZES);
        });
    });
    let (name, _) = wide_text(ui, tr("Instance name"), 1, &mut fields.name);
    if Button::new(tr("Set named instance")).enabled(!fields.name.trim().is_empty()).show(ui).clicked() {
        let instance = LocationInstance { name: fields.name.trim().to_owned(), ..fields.clone() };
        let before = studio.features.location_instances.clone();
        match studio.features.set_location_instance(instance) {
            Ok(()) => {
                changed |= before != studio.features.location_instances;
                studio.optical_masters.instance.name.clear();
                studio.accept_location();
            }
            Err(error) => studio.refuse_location(error),
        }
    }

    let instances = &mut studio.features.location_instances;
    if instances.is_empty() {
        return changed;
    }
    let mut remove = None;
    control_list(ui, "optical-instances", 170., |ui, view| {
        for (index, instance) in instances.iter().enumerate() {
            let label = format!("{} {}", place(instance.weight, instance.optical_size), instance.name);
            button_row(ui, (instance.weight, instance.optical_size), &label, |ui| {
                let button = Button::new(format!("{} {label}", tr("Remove instance"))).painted(tr("Remove instance")).show(ui);
                reveal_in_list(&button, view);
                if button.clicked() {
                    remove = Some((index, button.has_focus()));
                }
            });
        }
    });
    if let Some((index, had_focus)) = remove {
        instances.remove(index);
        if had_focus {
            let stays = !(instances.is_empty() && studio.features.location_masters.is_empty());
            focus::request(ui.ctx(), FocusTarget::Id(if stays { name } else { rules }));
        }
        changed = true;
    }
    changed
}

/// The slider for the size the preview shows, along the axis that the masters give the font.
fn preview_field(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> bool {
    let features = &mut studio.features;
    let Some(range) = features.optical_range().filter(|range| range.min < range.max) else { return false };
    let mut size = features.preview_optical_size.unwrap_or(range.default).clamp(range.min, range.max);
    let changed = captioned_slider(ui, &mut size, range.min..=range.max, crate::i18n::tr(lang, "Preview size (pt)"));
    if changed {
        features.preview_optical_size = (size != range.default).then_some(size);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::super::tests::{open_section, open_tab, studio_with_a_clean_glyph};
    use super::*;
    use crate::tests::panel_harness::Panel;

    fn studio(panel: &Panel) -> Studio {
        panel.app().ui.font_studio.clone().unwrap()
    }

    fn master(weight: u16, optical_size: u16, rules: &str) -> LocationMaster {
        LocationMaster { weight, optical_size, rules: rules.into() }
    }

    fn opened() -> Panel {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Style");
        open_section(&mut panel, "Optical size");
        panel
    }

    fn set_master(panel: &mut Panel, size: &str, rules: &str) {
        panel.set_text("Master size (pt)", size);
        panel.set_text("Master rules at this weight and size (A=B)", rules);
        panel.click("Set master");
        panel.frame();
    }

    #[test]
    fn the_section_sets_edits_and_removes_masters() {
        let mut panel = opened();
        assert!(!panel.shows("Set named instance") && !panel.shows("Preview size (pt)"), "a font without masters has no axis");
        set_master(&mut panel, "72", "A=B");
        set_master(&mut panel, "8", "A=C");
        assert_eq!(studio(&panel).features.location_masters, [master(400, 8, "A=C"), master(400, 72, "A=B")]);
        assert!(panel.shows("Set named instance") && panel.shows("Compare masters"));

        panel.click("Edit master 400, 72 pt");
        panel.frame();
        panel.frame();
        assert!(panel.focused("Master rules at this weight and size (A=B)"));
        assert_eq!(studio(&panel).optical_masters.master, master(400, 72, "A=B"));
        set_master(&mut panel, "72", "A=D");
        assert_eq!(studio(&panel).features.location_masters[1], master(400, 72, "A=D"), "the same place replaces its rules");

        panel.click("Remove master 400, 8 pt");
        panel.frame();
        assert_eq!(studio(&panel).features.location_masters, [master(400, 72, "A=D")]);
    }

    #[test]
    fn a_place_that_cannot_be_used_shows_why_and_keeps_the_fields() {
        let mut panel = opened();
        set_master(&mut panel, "12", "A=B");
        let after = studio(&panel);
        assert!(after.error.starts_with("Use a different optical size"), "{}", after.error);
        assert!(after.features.location_masters.is_empty());
        assert_eq!(after.optical_masters.master, master(400, 12, "A=B"));

        set_master(&mut panel, "72", "A=B");
        panel.set_text("Instance size (pt)", "100");
        panel.set_text("Instance name", "Poster");
        panel.click("Set named instance");
        panel.frame();
        let after = studio(&panel);
        assert!(after.error.ends_with("\nPoster"), "{}", after.error);
        assert!(after.features.location_instances.is_empty());
        assert_eq!(after.optical_masters.instance.name, "Poster");
    }

    #[test]
    fn a_master_or_an_instance_set_again_unchanged_takes_the_error_away() {
        let mut panel = opened();
        set_master(&mut panel, "72", "A=B");
        set_master(&mut panel, "12", "A=B");
        assert!(!studio(&panel).error.is_empty());
        set_master(&mut panel, "72", "A=B");
        assert_eq!(studio(&panel).error, "");
        assert_eq!(studio(&panel).features.location_masters, [master(400, 72, "A=B")]);

        let set_instance = |panel: &mut Panel, size: &str| {
            panel.set_text("Instance size (pt)", size);
            panel.set_text("Instance name", "Display");
            panel.click("Set named instance");
            panel.frame();
        };
        set_instance(&mut panel, "72");
        set_instance(&mut panel, "100");
        assert!(!studio(&panel).error.is_empty());
        set_instance(&mut panel, "72");
        assert_eq!(studio(&panel).error, "");
        assert_eq!(studio(&panel).features.location_instances.len(), 1);

        // The same error of another action stays.
        set_instance(&mut panel, "100");
        let error = studio(&panel).error;
        panel.app().ui.font_studio.as_mut().unwrap().fail(error.clone());
        set_instance(&mut panel, "72");
        assert_eq!(studio(&panel).error, error);
    }

    #[test]
    fn instances_and_the_preview_follow_the_axis() {
        let mut panel = opened();
        set_master(&mut panel, "72", "A=B");
        panel.set_text("Instance name", "Display");
        panel.click("Set named instance");
        panel.frame();
        let display = LocationInstance { weight: 400, optical_size: 72, name: "Display".into() };
        assert_eq!(studio(&panel).features.location_instances, [display]);

        let slider = craft::ui::contract::Role::SLIDER;
        panel.focus_role("Preview size (pt)", slider);
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.frame();
        assert_eq!(studio(&panel).features.preview_optical_size, Some(72));
        panel.focus_role("Preview size (pt)", slider);
        panel.key(egui::Key::Home, egui::Modifiers::NONE);
        panel.frame();
        assert_eq!(studio(&panel).features.preview_optical_size, None, "the size of the regular drawings is the default");

        // The instances stay in reach after the last master is gone, so they can be removed.
        panel.click("Remove master 400, 72 pt");
        panel.frame();
        assert!(!panel.shows("Preview size (pt)"));
        panel.focus("Remove instance 400, 72 pt Display");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(studio(&panel).features.location_instances.is_empty() && !panel.shows("Set named instance"));
        assert!(panel.focused("Master rules at this weight and size (A=B)"), "the focus stays on a control that shows");
    }
}
