//! Kerning classes in the Create Font window: the characters of each class, and the kerning between two classes.

use vectorcraft_doc::Document;
use vectorcraft_engine::font_export::{KerningClass, KerningClasses, PairAdjustment};

use super::*;

/// What the fields of the section hold before their buttons use them.
#[derive(Clone, Debug, Default)]
pub(super) struct State {
    /// Whether the class fields are for a class of second characters.
    right: bool,
    name: String,
    characters: String,
    /// The class that Edit class put in the fields: whether it is for second characters, and its name.
    edited: Option<(bool, String)>,
    /// The two classes of the pair fields.
    pair: [Option<String>; 2],
    amount: i16,
    /// Why the last class could not be set.
    pub(super) refused: String,
}

/// Shows the section of the Kerning tab. → whether a setting changed.
pub(super) fn show(ui: &mut egui::Ui, studio: &mut Studio, doc: &Document, lang: crate::i18n::Lang) -> bool {
    let mut changed = false;
    section(ui, crate::i18n::tr(lang, "Kerning classes"), |ui| {
        changed |= class_fields(ui, studio, doc, lang);
        changed |= pair_fields(ui, studio, lang);
    });
    changed
}

fn side_label(right: bool) -> &'static str {
    if right { tl_later!("Second character") } else { tl_later!("First character") }
}

/// The fields that set a class, and the list of the classes.
fn class_fields(ui: &mut egui::Ui, studio: &mut Studio, doc: &Document, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut changed = false;
    Text::new(tr("Characters of a class share their kerning. A pair in the kerning list replaces the kerning of its classes.")).show(ui);
    let state = &mut studio.kerning_classes;
    let sides = [false, true].map(|right| Entry::new(right, tr(side_label(right))));
    field_pair(ui, "kerning-class", |ui| {
        if let Some(right) = wide_select(ui, tr("Class side"), &state.right, &sides) {
            state.right = right;
        }
        wide_text(ui, tr("Class name"), 1, &mut state.name);
    });
    let (characters, _) = wide_text(ui, tr("Class characters"), 1, &mut state.characters);
    let classes = &mut studio.features.kerning_classes;
    // Adding a class after removal or a change of side requires a unique name.
    let edited = state.edited.as_ref().filter(|(right, name)| {
        let side = if *right { &classes.right } else { &classes.left };
        *right == state.right && side.iter().any(|class| class.name == *name)
    });
    let set = Button::new(if edited.is_some() { tr("Update class") } else { tr("Set class") }).id_salt("set-class").show(ui);
    if set.clicked() {
        let result = glyph_artboards(doc, &studio.sequence).and_then(|mapped| {
            let mut characters = state.characters.chars().filter(|ch| !ch.is_whitespace());
            if let Some(ch) = characters.find(|ch| mapped.binary_search_by_key(ch, |&(key, _)| key).is_err()) {
                return Err(KerningClasses::unmapped_character_message(ch));
            }
            let before = classes.clone();
            match edited {
                Some((_, old)) => classes.edit_class(!state.right, old, &state.name, &state.characters),
                None => classes.add_class(!state.right, &state.name, &state.characters),
            }?;
            Ok(before != *classes)
        });
        match result {
            Ok(class_changed) => {
                changed = class_changed;
                // The pair fields keep a class that gets a new name.
                let mut pair = state.pair.clone();
                if let Some((_, old)) = edited
                    && let Some(picked) = pair[usize::from(state.right)].as_mut().filter(|picked| *picked == old)
                {
                    *picked = state.name.trim().to_owned();
                }
                // The caller clears the error only when a setting changed.
                if studio.error == state.refused {
                    studio.error.clear();
                }
                *state = State { right: state.right, pair, amount: state.amount, ..State::default() };
            }
            Err(error) => {
                studio.fail(error.clone());
                studio.kerning_classes.refused = error;
            }
        }
    } else if edited.is_some() && Button::new(tr("Cancel edit")).show(ui).clicked() {
        (state.name, state.characters, state.edited) = Default::default();
        focus::request(ui.ctx(), FocusTarget::Id(characters));
    }

    let classes = &studio.features.kerning_classes;
    let (mut edit, mut remove) = (None, None);
    if !(classes.left.is_empty() && classes.right.is_empty()) {
        control_list(ui, "kerning-classes", 170., |ui, view| {
            for (right, class) in classes.left.iter().map(|class| (false, class)).chain(classes.right.iter().map(|class| (true, class))) {
                let name = format!("{}: {}", tr(side_label(right)), class.name);
                button_row(ui, (right, class.name.as_str()), &format!("{name} = {}", class.glyphs.concat()), |ui| {
                    let button = Button::new(format!("{} {name}", tr("Edit class"))).painted(tr("Edit class")).show(ui);
                    reveal_in_list(&button, view);
                    if button.clicked() {
                        edit = Some((right, class.clone()));
                    }
                    let button = Button::new(format!("{} {name}", tr("Remove class"))).painted(tr("Remove class")).show(ui);
                    reveal_in_list(&button, view);
                    if button.clicked() {
                        remove = Some((right, class.name.clone(), button.has_focus()));
                    }
                });
            }
        });
    }
    if let Some((right, KerningClass { name, glyphs })) = edit {
        let state = &mut studio.kerning_classes;
        (state.right, state.characters, state.edited) = (right, glyphs.concat(), Some((right, name.clone())));
        state.name = name;
        focus::request(ui.ctx(), FocusTarget::Id(characters));
    }
    if let Some((right, name, had_focus)) = remove {
        studio.features.kerning_classes.remove_class(!right, &name);
        if had_focus {
            focus::request(ui.ctx(), FocusTarget::Id(characters));
        }
        changed = true;
    }
    changed
}

/// The fields that set the kerning of two classes, and the list of the pairs of the chosen first class. They need a class on each side.
fn pair_fields(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut changed = false;
    let classes = &mut studio.features.kerning_classes;
    let state = &mut studio.kerning_classes;
    let (Some(first), Some(second)) = (classes.left.first(), classes.right.first()) else { return false };
    let firsts = [first.name.clone(), second.name.clone()];
    let captions = [tr("First class"), tr("Second class")];
    field_pair(ui, "kerning-class-pair", |ui| {
        for (((picked, side), first), caption) in state.pair.iter_mut().zip([&classes.left, &classes.right]).zip(&firsts).zip(captions) {
            // A class that was removed leaves the choice.
            let current = picked.take().filter(|name| side.iter().any(|class| class.name == *name)).unwrap_or_else(|| first.clone());
            let entries: Vec<_> = side.iter().map(|class| Entry::new(class.name.clone(), class.name.clone())).collect();
            *picked = Some(wide_select(ui, caption, &current, &entries).unwrap_or(current));
        }
    });
    let caption = tr("Class kerning in font units");
    Text::new(caption).show(ui);
    let (mut set_id, mut set) = (egui::Id::NULL, false);
    list_row(ui, "class-kerning-amount", |ui| {
        number_field(ui, caption, &mut state.amount, i16::MIN..=i16::MAX);
        let button = Button::new(tr("Set class kerning")).show(ui);
        set_id = button.id;
        set |= button.clicked();
    });
    if set && let [Some(left), Some(right)] = &state.pair {
        match classes.pairs.iter_mut().find(|pair| pair.left == *left && pair.right == *right) {
            Some(pair) => {
                changed |= pair.amount != state.amount;
                pair.amount = state.amount;
            }
            None => {
                classes.pairs.push(PairAdjustment { left: left.clone(), right: right.clone(), amount: state.amount });
                changed = true;
            }
        }
    }

    // The pairs of one first class are at most as many as the second classes, where a font can have thousands of pairs.
    let is_shown = |pair: &PairAdjustment| state.pair[0].as_ref() == Some(&pair.left);
    if !classes.pairs.iter().any(is_shown) {
        return changed;
    }
    let mut remove = None;
    control_list(ui, "class-kerning", 170., |ui, view| {
        for (index, pair) in classes.pairs.iter_mut().enumerate().filter(|(_, pair)| is_shown(pair)) {
            let name = format!("{}, {}", pair.left, pair.right);
            list_row(ui, (pair.left.clone(), pair.right.clone()), |ui| {
                let label = format!("{} {name}", tr("Kerning"));
                changed |= listed_number(ui, view, [&label; 2], &mut pair.amount, i16::MIN..=i16::MAX);
                let button = Button::new(format!("{} {name}", tr("Remove class kerning"))).painted(tr("Remove")).show(ui);
                reveal_in_list(&button, view);
                if button.clicked() {
                    remove = Some((index, button.has_focus()));
                }
            });
        }
    });
    if let Some((index, had_focus)) = remove {
        classes.pairs.remove(index);
        if had_focus {
            focus::request(ui.ctx(), FocusTarget::Id(set_id));
        }
        changed = true;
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

    fn choose_side(panel: &mut Panel, right: bool) {
        panel.click("Class side");
        panel.frame();
        panel.click_menu_item(side_label(right));
        panel.frame();
    }

    fn add_class(panel: &mut Panel, right: bool, name: &str, characters: &str) {
        if studio(panel).kerning_classes.right != right {
            choose_side(panel, right);
        }
        panel.set_text("Class name", name);
        panel.set_text("Class characters", characters);
        panel.click("Set class");
        panel.frame();
    }

    fn with_classes() -> Panel {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Kerning");
        open_section(&mut panel, "Kerning classes");
        assert!(!panel.shows("Set class kerning"), "kerning needs a class on each side");
        add_class(&mut panel, false, "Round", "A");
        add_class(&mut panel, true, "Flat", "A");
        panel
    }

    #[test]
    fn the_section_sets_and_removes_classes_and_their_kerning() {
        let mut panel = with_classes();
        panel.set_text("Class kerning in font units", "-40");
        panel.click("Set class kerning");
        panel.frame();
        let classes = studio(&panel).features.kerning_classes;
        assert_eq!(classes.pairs, [PairAdjustment { left: "Round".into(), right: "Flat".into(), amount: -40 }]);

        panel.set_text("Kerning Round, Flat", "-55");
        panel.frame();
        assert_eq!(studio(&panel).features.kerning_classes.pairs[0].amount, -55, "the list edits a pair in place");
        panel.focus("Remove class kerning Round, Flat");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(studio(&panel).features.kerning_classes.pairs.is_empty());
        assert!(panel.focused("Set class kerning"));
        panel.click("Set class kerning");
        panel.frame();

        panel.click("Remove class First character: Round");
        panel.frame();
        let classes = studio(&panel).features.kerning_classes;
        assert!(classes.left.is_empty() && classes.pairs.is_empty(), "the kerning of a removed class goes too");
        assert_eq!(classes.right.len(), 1);
    }

    /// The buttons of the classes start at the same place in every line, whatever the length of the class's name.
    #[test]
    fn the_buttons_of_the_class_list_stand_in_columns() {
        let panel = with_classes();
        for action in ["Edit class", "Remove class"] {
            let [first, second] = ["First character: Round", "Second character: Flat"].map(|class| panel.rect(&format!("{action} {class}")));
            assert!((first.left() - second.left()).abs() < 0.5 && first.bottom() < second.top(), "{action}: {first:?} {second:?}");
        }
    }

    #[test]
    fn the_buttons_of_a_long_class_name_fit_in_a_narrow_dialog() {
        let mut panel = studio_with_a_clean_glyph();
        panel.exact_window(egui::vec2(320., 1600.)).frame();
        open_tab(&mut panel, "Kerning");
        open_section(&mut panel, "Kerning classes");
        let name = "W".repeat(60);
        add_class(&mut panel, false, &name, "A");
        panel.advance(1.);
        panel.frame();

        let edge = panel.rect("Sample").right();
        for action in ["Edit class", "Remove class"] {
            let button = panel.rect(&format!("{action} First character: {name}"));
            assert!(button.right() < edge + 0.5, "{action}: {button:?}, the dialog ends at {edge}");
        }
    }

    #[test]
    fn a_class_that_cannot_be_set_shows_why_and_keeps_the_fields() {
        let mut panel = with_classes();
        let before = studio(&panel).features.kerning_classes;
        let assert_unchanged = |panel: &Panel, name, characters| {
            let studio = studio(panel);
            assert_eq!(studio.features.kerning_classes, before);
            assert_eq!((studio.kerning_classes.name.as_str(), studio.kerning_classes.characters.as_str()), (name, characters));
        };
        add_class(&mut panel, false, "Other", "A");
        assert!(studio(&panel).error.ends_with("\nA"));
        assert_unchanged(&panel, "Other", "A");

        add_class(&mut panel, false, "Other", "A B");
        let error = KerningClasses::unmapped_character_message('B');
        assert_eq!(studio(&panel).error, error);
        assert_unchanged(&panel, "Other", "A B");

        panel.click("Edit class First character: Round");
        panel.frame();
        panel.set_text("Class name", "Renamed");
        panel.set_text("Class characters", "A C");
        panel.click("Update class");
        panel.frame();
        assert_eq!(studio(&panel).error, KerningClasses::unmapped_character_message('C'));
        assert_unchanged(&panel, "Renamed", "A C");
        assert!(panel.shows("Update class"));

        // The class as it was is valid again, and nothing changes.
        panel.set_text("Class name", "Round");
        panel.set_text("Class characters", "A");
        panel.click("Update class");
        panel.frame();
        assert_eq!(studio(&panel).error, "");
        assert_unchanged(&panel, "", "");

        // An error of another action stays.
        panel.app().ui.font_studio.as_mut().unwrap().error = "Other".into();
        panel.click("Edit class First character: Round");
        panel.frame();
        panel.click("Update class");
        panel.frame();
        assert_eq!(studio(&panel).error, "Other");
    }

    #[test]
    fn a_renamed_class_stays_in_the_pair_fields() -> Result<(), String> {
        let mut panel = studio_with_a_clean_glyph();
        add_glyph_artboard(&mut panel.app(), 'B', false)?;
        open_tab(&mut panel, "Kerning");
        open_section(&mut panel, "Kerning classes");
        for (right, first, second) in [(false, "Round", "Tall"), (true, "Flat", "Wide")] {
            add_class(&mut panel, right, first, "A");
            add_class(&mut panel, right, second, "B");
        }
        panel.app().ui.font_studio.as_mut().ok_or("Missing Create Font")?.kerning_classes.pair = [Some("Tall".into()), Some("Wide".into())];
        for (side, old, name) in [("First character", "Tall", "High"), ("Second character", "Wide", "Broad")] {
            panel.click(&format!("Edit class {side}: {old}"));
            panel.frame();
            panel.set_text("Class name", name);
            panel.click("Update class");
            panel.frame();
        }
        assert_eq!(studio(&panel).kerning_classes.pair, [Some("High".into()), Some("Broad".into())]);
        Ok(())
    }

    #[test]
    fn switching_sides_while_editing_refuses_an_existing_class_name() -> Result<(), String> {
        let mut panel = studio_with_a_clean_glyph();
        add_glyph_artboard(&mut panel.app(), 'B', false)?;
        open_tab(&mut panel, "Kerning");
        open_section(&mut panel, "Kerning classes");
        add_class(&mut panel, false, "Round", "A");
        add_class(&mut panel, true, "Round", "B");
        let before = studio(&panel).features.kerning_classes;
        assert_eq!(before.right[0].glyphs, ["B"]);

        panel.click("Edit class First character: Round");
        panel.frame();
        choose_side(&mut panel, true);
        panel.click("Set class");
        panel.frame();

        let after = studio(&panel);
        assert_eq!(after.error, "Use a different name for each kerning class on a side.\nRound");
        assert_eq!(after.features.kerning_classes, before);
        let state = after.kerning_classes;
        assert_eq!((state.right, state.name.as_str(), state.characters.as_str()), (true, "Round", "A"));
        Ok(())
    }

    #[test]
    fn editing_a_class_fills_the_fields_and_can_rename_it() {
        let mut panel = with_classes();
        let pair = |right: &str| PairAdjustment { left: "Round".into(), right: right.into(), amount: -40 };
        panel.app().ui.font_studio.as_mut().unwrap().features.kerning_classes.pairs.push(pair("Flat"));
        panel.click("Edit class Second character: Flat");
        panel.frame();
        panel.frame();
        let state = studio(&panel).kerning_classes;
        assert_eq!((state.right, state.name.as_str(), state.characters.as_str()), (true, "Flat", "A"));
        assert!(panel.focused("Class characters"));

        panel.set_text("Class name", "Straight");
        panel.click("Update class");
        panel.frame();
        let after = studio(&panel);
        assert_eq!(after.features.kerning_classes.right.iter().map(|class| class.name.as_str()).collect::<Vec<_>>(), ["Straight"]);
        assert_eq!(after.features.kerning_classes.pairs, [pair("Straight")]);
        assert!(after.kerning_classes.name.is_empty() && panel.shows("Set class"), "the fields are ready for a new class");

        panel.click("Edit class Second character: Straight");
        panel.frame();
        panel.click("Cancel edit");
        panel.frame();
        assert!(studio(&panel).kerning_classes.characters.is_empty() && !panel.shows("Update class"));
        assert_eq!(studio(&panel).features.kerning_classes, after.features.kerning_classes);
    }

    #[test]
    fn the_pair_editor_starts_from_the_kerning_of_the_classes() {
        let mut panel = with_classes();
        {
            let mut app = panel.app();
            let studio = app.ui.font_studio.as_mut().unwrap();
            studio.sample = "AA".into();
            studio.features.kerning_classes.pairs.push(PairAdjustment { left: "Round".into(), right: "Flat".into(), amount: -40 });
        }
        open_section(&mut panel, "Edit kerning pairs");
        let caption = "Kerning adjustment in font units";
        assert_eq!(panel.numeric_role(caption, craft::ui::contract::Role::SPIN_BUTTON).and_then(|number| number.value), Some(-40.));
        // Zero takes the place of the class adjustment.
        panel.set_text(caption, "0");
        panel.frame();
        assert_eq!(studio(&panel).pairs, "AA 0");
    }
}
