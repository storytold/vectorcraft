//! Vertical writing in the Create Font window: the metrics of lines that run from top to bottom, and the vertical forms.

use vectorcraft_doc::Document;
use vectorcraft_engine::font_export::{VerticalWriting, collect_for_preview, has_component_recipe};

use super::*;

/// What the fields of the section hold before their button uses them.
#[derive(Clone, Debug, Default)]
pub(super) struct State {
    /// The character that Set vertical metrics takes.
    character: String,
}

/// Shows the section of the Spacing tab. → whether a setting changed.
pub(super) fn show(ui: &mut egui::Ui, studio: &mut Studio, doc: &Document, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut changed = false;
    section(ui, tr("Vertical writing"), |ui| {
        changed |= captioned_check(ui, tr("Add vertical metrics to the font"), true, &mut studio.features.vertical_writing.enabled);
        if studio.features.vertical_writing.enabled {
            changed |= font_fields(ui, studio, lang);
            changed |= glyph_fields(ui, studio, doc, lang);
        }
    });
    changed
}

/// The fields for the whole font.
fn font_fields(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let baseline = studio.baseline.unwrap_or(800) as i16;
    let vertical = &mut studio.features.vertical_writing;
    let mut changed = captioned_check(ui, tr("Preview vertical lines"), true, &mut vertical.preview);
    field_pair(ui, "vertical-metrics", |ui| {
        list_row(ui, "advance", |ui| changed |= captioned_number(ui, tr("Vertical advance"), &mut vertical.advance, 1..=16000));
        list_row(ui, "origin", |ui| changed |= optional_number(ui, tr("Vertical origin"), &mut vertical.origin, baseline, -16000..=16000));
        list_row(ui, "line-gap", |ui| {
            changed |= captioned_number(ui, tr("Vertical line gap"), &mut vertical.line_gap, VerticalWriting::MIN_LINE_GAP..=16000);
        });
        let advance = vertical.advance;
        list_row(ui, "space-advance", |ui| {
            changed |= optional_number(ui, tr("Vertical space advance"), &mut vertical.space_advance, advance, 0..=16000);
        });
    });
    changed | wide_text(ui, tr("Vertical forms (A=B)"), 1, &mut vertical.substitutes).1
}

/// A check box named `caption` that sets `value`, and its number while it is set. A new number is `initial`.
/// → whether the value changed.
fn optional_number<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    caption: &str,
    value: &mut Option<N>,
    initial: N,
    range: std::ops::RangeInclusive<N>,
) -> bool {
    let mut set = value.is_some();
    let mut changed = captioned_check(ui, caption, true, &mut set);
    if changed {
        *value = set.then_some(initial);
    }
    if let Some(value) = value {
        changed |= number_field(ui, caption, value, range).1;
    }
    changed
}

/// The field that gives a character vertical metrics of its own, and the list of these characters.
fn glyph_fields(ui: &mut egui::Ui, studio: &mut Studio, doc: &Document, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut changed = false;
    let caption = tr("Character for vertical metrics");
    Text::new(caption).show(ui);
    let (mut character, mut set) = (egui::Id::NULL, false);
    list_row(ui, "vertical-character", |ui| {
        let field = TextField::new(caption, Bind::bound(&mut studio.vertical_writing.character)).limit(None).escape_keeps();
        character = field.show(ui).response.id;
        set |= Button::new(tr("Set vertical metrics")).show(ui).clicked();
    });
    if set {
        match set_metrics(studio, doc) {
            Ok(()) => changed = true,
            Err(error) => studio.fail(error),
        }
    }
    let metrics = &mut studio.features.vertical_writing.glyph_metrics;
    if metrics.is_empty() {
        return changed;
    }
    let mut remove = None;
    control_list(ui, "vertical-glyph-metrics", 170., |ui, view| {
        for (ch, metric) in metrics.iter_mut() {
            list_row(ui, *ch, |ui| {
                Text::new(ch.to_string()).show(ui);
                let label = format!("{} {ch}", tr("Vertical advance"));
                changed |= listed_number(ui, view, [&label; 2], &mut metric.advance, 0..=16000);
                let label = format!("{} {ch}", tr("Top bearing"));
                changed |= listed_number(ui, view, [&label; 2], &mut metric.top_bearing, -16000..=16000);
                let reset = Button::new(format!("{} {ch}", tr("Reset vertical metrics"))).show(ui);
                reveal_in_list(&reset, view);
                if reset.clicked() {
                    remove = Some((*ch, reset.has_focus()));
                }
            });
        }
    });
    if let Some((ch, had_focus)) = remove {
        metrics.remove(&ch);
        if had_focus {
            focus::request(ui.ctx(), FocusTarget::Id(character));
        }
        changed = true;
    }
    changed
}

/// Gives the character in the field the vertical metrics it has now, to edit in the list.
fn set_metrics(studio: &mut Studio, doc: &Document) -> Result<(), String> {
    let mut chars = studio.vertical_writing.character.chars();
    let ch = chars.next().filter(|_| chars.next().is_none()).ok_or("Enter one mapped character.")?;
    if studio.features.vertical_writing.glyph_metrics.contains_key(&ch) {
        return Err("Vertical metrics are already set for this character. Edit or reset them below.".into());
    }
    let baseline = studio.baseline.unwrap_or(800);
    let undrawn = "Draw the glyph before setting vertical metrics.";
    let glyphs = if has_component_recipe(&studio.features.components, ch) {
        let mut glyphs = collect_for_preview(doc, &studio.sequence, baseline, studio.auto_space, studio.margin, &studio.features)?;
        if glyphs.stands_in(ch) {
            return Err(undrawn.into());
        }
        studio.features.apply(&mut glyphs)?;
        glyphs
    } else {
        // A directly drawn glyph can be measured while component recipes are still being edited.
        let drawn = Features { components: String::new(), ..studio.features.clone() };
        collect_for_metric_defaults(doc, &studio.sequence, baseline, studio.auto_space, studio.margin, &drawn, ch)?
    };
    if glyphs.get(&ch).is_some_and(|(outline, _)| outline.is_empty()) {
        return Err(undrawn.into());
    }
    let metrics = studio.features.default_vertical_metrics(&glyphs, ch, baseline as i16)?;
    studio.features.vertical_writing.glyph_metrics.insert(ch, metrics);
    studio.vertical_writing.character.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{open_section, open_tab, settle_preview, studio_with_a_clean_glyph};
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::font_export::VerticalGlyphMetrics;

    fn vertical(panel: &Panel) -> VerticalWriting {
        panel.app().ui.font_studio.clone().unwrap().features.vertical_writing
    }

    fn opened() -> Panel {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Spacing");
        open_section(&mut panel, "Vertical writing");
        panel
    }

    fn turned_on() -> Panel {
        let mut panel = opened();
        panel.click("Add vertical metrics to the font");
        panel.frame();
        panel
    }

    #[test]
    fn the_section_edits_the_metrics_of_the_font() {
        let mut panel = opened();
        assert!(!panel.shows("Vertical advance"), "a font without vertical metrics has no fields for them");
        panel.click("Add vertical metrics to the font");
        panel.frame();
        panel.set_text("Vertical advance", "1200");
        panel.set_text("Vertical line gap", "90");
        panel.set_text("Vertical forms (A=B)", "A=B");
        // Each check box shares its name with the number it turns on.
        panel.click_role("Vertical origin", Role::CHECK_BOX);
        panel.frame();
        panel.click_role("Vertical space advance", Role::CHECK_BOX);
        panel.frame();
        let set = vertical(&panel);
        assert_eq!((set.enabled, set.advance, set.line_gap, set.substitutes.as_str()), (true, 1200, 90, "A=B"));
        assert_eq!((set.origin, set.space_advance), (Some(800), Some(1200)), "a value of its own starts at the one in use");
        panel.click_role("Vertical origin", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(vertical(&panel).origin, None);
    }

    #[test]
    fn the_vertical_metrics_stand_in_pairs_where_they_fit() {
        let mut panel = turned_on();
        panel.click_role("Vertical origin", Role::CHECK_BOX);
        panel.frame();
        panel.click_role("Vertical space advance", Role::CHECK_BOX);
        panel.frame();

        let fields = |panel: &Panel| {
            ["Vertical advance", "Vertical origin", "Vertical line gap", "Vertical space advance"]
                .map(|name| panel.rect_role(name, Role::SPIN_BUTTON))
        };
        let [advance, origin, gap, space] = fields(&panel);
        for (left, right) in [(advance, origin), (gap, space)] {
            assert!((left.center().y - right.center().y).abs() < 1. && left.right() < right.left(), "{left:?} {right:?}");
        }
        assert!(advance.bottom().max(origin.bottom()) < gap.top().min(space.top()), "{advance:?} {origin:?} {gap:?} {space:?}");

        panel.exact_window(egui::vec2(360., 1600.)).frame();
        panel.advance(1.);
        panel.frame();
        let stacked = fields(&panel);
        for pair in stacked.windows(2) {
            assert!(pair[0].bottom() < pair[1].top(), "{pair:?}");
        }
        let edge = panel.rect("Sample").right();
        for field in stacked {
            assert!(field.right() < edge + 0.5, "{field:?}, the dialog ends at {edge}");
        }
    }

    #[test]
    fn a_character_gets_metrics_to_edit_and_reset() {
        let mut panel = turned_on();
        panel.set_text("Character for vertical metrics", "A");
        panel.click("Set vertical metrics");
        panel.frame();
        // The rectangle of A starts 60 of 500 points below the top of its artboard, less half its stroke.
        let metric = vertical(&panel).glyph_metrics[&'A'];
        assert!(metric.advance == 1000 && (118..=120).contains(&metric.top_bearing), "the glyph keeps its place: {metric:?}");
        panel.set_text("Top bearing A", "-30");
        panel.set_text("Vertical advance A", "700");
        panel.frame();
        assert_eq!(vertical(&panel).glyph_metrics[&'A'], VerticalGlyphMetrics { advance: 700, top_bearing: -30 });

        panel.focus("Reset vertical metrics A");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(vertical(&panel).glyph_metrics.is_empty());
        assert!(panel.focused("Character for vertical metrics"), "the focus stays on a control that shows");
    }

    #[test]
    fn a_component_glyph_gets_its_assembled_metrics() -> Result<(), String> {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        for (name, x) in [("U+0301", 340.), ("B", 680.)] {
            let mut board = doc.artboards[0].clone();
            board.id = doc.next_artboard_id();
            board.name = name.into();
            board.rect = Rect::new(x, 0., x + 300., 500.);
            doc.artboards.push(board);
        }
        let mut appearance = Appearance::default_art();
        appearance.items.truncate(1);
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(40., 60., 200., 300.)), appearance.clone());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        // The same drawing with outlines of the mark's own, which start 300 units below the origin.
        let mut outlined = doc.clone();
        let node = Node::path(outlined.alloc_id(), shapes::rectangle(Rect::new(380., 150., 540., 300.)), appearance);
        outlined.insert(Some(layer), 1, node).map_err(|error| error.to_string())?;

        let mut studio = Studio { margin: 50, ..Default::default() };
        studio.features.vertical_writing.enabled = true;
        studio.features.components = "\u{301}=A@0:100".into();
        studio.features.glyph_metrics.insert('A', GlyphMetrics { advance: 0, left_bearing: 80 });
        studio.vertical_writing.character = "\u{301}".into();
        let refused = set_metrics(&mut studio, &outlined).err();
        assert_eq!(refused.as_deref(), Some("Remove drawn outlines from the artboard that uses components.\n\u{301}"), "as an export says");
        assert!(studio.features.vertical_writing.glyph_metrics.is_empty());
        set_metrics(&mut studio, &doc)?;
        // The recipe moves A's outline up 100 units, leaving a bearing of 20.
        assert_eq!(studio.features.vertical_writing.glyph_metrics[&'\u{301}'], VerticalGlyphMetrics { advance: 0, top_bearing: 20 });
        studio.vertical_writing.character = "B".into();
        assert_eq!(set_metrics(&mut studio, &doc).err().as_deref(), Some("Draw the glyph before setting vertical metrics."));

        studio.features.components = "B=".into();
        studio.vertical_writing.character = "A".into();
        set_metrics(&mut studio, &doc)?;
        assert_eq!(studio.features.vertical_writing.glyph_metrics[&'A'], VerticalGlyphMetrics { advance: 0, top_bearing: 120 });
        Ok(())
    }

    #[test]
    fn a_character_that_cannot_have_metrics_shows_why_and_stays_in_the_field() {
        let mut panel = turned_on();
        panel.set_text("Character for vertical metrics", "Z");
        panel.click("Set vertical metrics");
        panel.frame();
        let studio = panel.app().ui.font_studio.clone().unwrap();
        assert!(!studio.error.is_empty());
        assert_eq!(studio.vertical_writing.character, "Z");
        assert!(studio.features.vertical_writing.glyph_metrics.is_empty());
    }

    #[test]
    fn multiple_characters_and_existing_metrics_show_errors_without_changes() {
        let mut panel = turned_on();
        panel.set_text("Character for vertical metrics", "A");
        panel.click("Set vertical metrics");
        panel.frame();
        let before = vertical(&panel).glyph_metrics;
        assert!(before.contains_key(&'A'));
        for (text, error) in
            [("AB", "Enter one mapped character."), ("A", "Vertical metrics are already set for this character. Edit or reset them below.")]
        {
            panel.set_text("Character for vertical metrics", text);
            panel.click("Set vertical metrics");
            panel.frame();
            assert!(panel.shows_role(error, Role::ALERT), "{error}");
            let studio = panel.app().ui.font_studio.clone().unwrap();
            assert_eq!(studio.error, error);
            assert_eq!(studio.vertical_writing.character, text);
            assert_eq!(studio.features.vertical_writing.glyph_metrics, before);
        }
    }

    #[test]
    fn the_preview_shows_vertical_lines_and_saved_settings_return_after_undo() -> Result<(), String> {
        let mut panel = turned_on();
        // The preview of the settings before may still run, and the next one starts after it.
        settle_preview(&mut panel);
        panel.set_text("Sample", "AA");
        panel.click("Preview vertical lines");
        panel.frame();
        settle_preview(&mut panel);
        let studio = panel.app().ui.font_studio.clone().ok_or("Create Font is closed")?;
        assert_eq!((studio.error.as_str(), studio.live.error.as_deref()), ("", None));
        assert!(studio.features.vertical_writing.previews());
        let preview = studio.live.shown.as_ref().ok_or("The preview is missing")?;
        let art = preview.art.fit(400., 400., 80., vectorcraft_color::Color::BLACK)?;
        let mut bounds = Vec::new();
        art.walk(|node| {
            if node.path_data().is_some()
                && node.appearance.has_drawn_fill()
                && let Some(rect) = node.geometric_bounds()
            {
                bounds.push(rect);
            }
        });
        assert_eq!(bounds.len(), 2);
        assert!(bounds[1].y0 > bounds[0].y1, "the second letter is below the first: {bounds:?}");

        let settings = serde_json::json!({"family": "Proof", "features": {"verticalWriting": studio.features.vertical_writing}});
        let mut app = panel.app();
        let saved = |app: &VectorcraftApp| app.session.active().and_then(|state| state.doc.unknown.get(KEY).cloned());
        let before = saved(&app);
        app.session.execute("document.setFontSettings", &settings).map_err(|error| error.to_string())?;
        assert_eq!(saved(&app).map(|saved| saved["features"]["verticalWriting"]["preview"].clone()), Some(true.into()));
        app.session.execute("edit.undo", &serde_json::json!({})).map_err(|error| error.to_string())?;
        assert_eq!(saved(&app), before);
        app.session.execute("edit.redo", &serde_json::json!({})).map_err(|error| error.to_string())?;
        assert_eq!(saved(&app).map(|saved| saved["features"]["verticalWriting"]["enabled"].clone()), Some(true.into()));
        Ok(())
    }
}
