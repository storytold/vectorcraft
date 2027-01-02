//! The Properties panel's Character and Paragraph sections for the selected text.

use craft::text::ui::character::{CharacterRows, CharacterValues};
use craft::ui::contract::{LabelScheme, MemoKey, MemoProps, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use egui::Ui;
use vectorcraft_doc::NodeKind;

use super::document_sections::memoized;
use super::selection_sections::previewing;
use super::{dynamic_text, more_options, vertical_align};
use crate::VectorcraftApp;
use crate::dock::inputs::generation;
use crate::panels::{character, first_selected, paragraph};

/// The Character and Paragraph sections of the selected text; a note while no text is selected.
///
/// Each section shows in a `MemoView` keyed on what it shows ([`SectionInputs`]), so a pass that changes nothing in a
/// section replays it. A character typed at the Type tool's caret runs the Character section, whose fields edit the text
/// at the caret, and runs the Paragraph section only when it changes a value that section shows. A drag on the canvas runs
/// a section when it changes a value the section shows: one that moves the text runs neither.
pub fn type_sections(app: &mut VectorcraftApp, ui: &mut Ui) {
    if !matches!(first_selected(app).as_deref().map(|n| &n.kind), Some(NodeKind::Text(_))) {
        Text::new(tl!("Select a text object")).shade(Shade::Muted).show(ui);
        return;
    }
    // The style of the Type tool's selection (or caret) when it edits text, else of the selected text's first run,
    // as the Character panel shows it (#8189).
    if character::text_style(app).is_none() {
        return;
    }
    let (inputs, values) = SectionInputs::character(app, ui.ctx());
    memoized("properties-character", SectionProps { app: &mut *app, inputs, values, paragraph: None }, character_section, ui);
    let (inputs, paragraph) = SectionInputs::paragraph(app, ui.ctx());
    memoized("properties-paragraph", SectionProps { app: &mut *app, inputs, values: None, paragraph }, paragraph_section, ui);
}

/// The Character section: the Character panel's controls as that panel lays them out, the font pickers and the metrics
/// filling the row.
fn character_section(p: &mut SectionProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run(&tests::CHARACTER_RUNS);
    let app = &mut *p.app;
    // The values the key was read from, else (while the section runs in every pass) the values now.
    let values = p.values.clone().unwrap_or_else(|| character::shown_values(app));
    let section = super::section(tl!("Character")).controls(|ui, _| more_options(ui, "character", tl!("More Character options")));
    section.show(ui, |ui, _| {
        Stack::new()
            .fill_width()
            .labels(LabelScheme::Inspector)
            .show(ui, |ui, _| character::controls_showing(app, ui, CharacterRows::PROPERTIES, values.clone()));
    });
}

/// The Paragraph section.
fn paragraph_section(p: &mut SectionProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run(&tests::PARAGRAPH_RUNS);
    let app = &mut *p.app;
    // What the key was read from, else (while the section runs in every pass) what the section shows now.
    let (justify, hyphenate, vertical, dynamic) = p.paragraph.clone().unwrap_or_else(|| paragraph_reading(app));
    super::section(tl!("Paragraph")).show(ui, |ui, _| {
        // As in the Paragraph panel: the seven alignments and Hyphenate (#775), and area type's vertical alignment
        // (#3759); the rest is there.
        Row::new().show(ui, |ui, _| {
            paragraph::alignment_toggles_showing(app, ui, 7, justify);
            more_options(ui, "paragraph", tl!("More Paragraph options"));
        });
        if let Some(vertical) = vertical {
            Row::new().show(ui, |ui, _| {
                vertical_align::buttons_showing(app, ui, vertical);
            });
        }
        paragraph::hyphenate_check(app, ui, hyphenate);
        // Area type: Dynamic Text's Block and its gaps.
        dynamic_text::rows(app, ui, dynamic.clone());
    });
}

/// What a type section shows: the app, read through [`SectionInputs`].
#[derive(MemoProps)]
struct SectionProps<'a> {
    #[memo_props(covered_by = "inputs", reason = "the sections read the app only where SectionInputs follows it")]
    app: &'a mut VectorcraftApp,
    inputs: SectionInputs,
    /// The Character section's values, read from the app for [`SectionInputs`]; `None` for the Paragraph section and
    /// while the Character section runs in every pass.
    #[memo_props(covered_by = "inputs", reason = "SectionInputs holds a generation of these values")]
    values: Option<CharacterValues>,
    /// What the Paragraph section shows, read from the app for [`SectionInputs`]; `None` for the Character section and
    /// while the Paragraph section runs in every pass.
    #[memo_props(covered_by = "inputs", reason = "SectionInputs holds a generation of this reading")]
    paragraph: Option<ParagraphReading>,
}

/// What the Paragraph section shows: the alignment ([`paragraph::shown_justify`]), Hyphenate
/// ([`paragraph::shared_hyphenate`]), area type's vertical alignment ([`vertical_align::shown`]) and Dynamic Text
/// ([`dynamic_text::shown_with_target`]).
type ParagraphReading = (Option<vectorcraft_doc::Justify>, Option<bool>, Option<vertical_align::Shown>, dynamic_text::Reading);

/// The [`ParagraphReading`] of `app` now.
fn paragraph_reading(app: &VectorcraftApp) -> ParagraphReading {
    (paragraph::shown_justify(app), paragraph::shared_hyphenate(app), vertical_align::shown(app), dynamic_text::shown_with_target(app))
}

/// What can change a type section from outside it.
#[derive(MemoProps)]
struct SectionInputs {
    /// A generation of the values the section shows ([`generation`]): it changes only when one of them does. 0 while
    /// [`Live`] runs the section in every pass.
    shown: u64,
    /// Whether the section runs in every pass ([`Live`]).
    live: Live,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

impl SectionInputs {
    /// The Character section's inputs: the values its controls show ([`character::shown_values`], which do not lay the
    /// text out), the style they are read from, the families an empty story mixes, which decide the styles offered, the
    /// fields' edit target ([`character::character_target`], with the caret), the font picker's settings, filters and family sets (and its sample text while a control outside the
    /// canvas has the keyboard focus), the type units and the fonts. While the section
    /// runs in every pass ([`Live`]), none of them is read. With the inputs, the values, for the section to show.
    fn character(app: &mut VectorcraftApp, ctx: &egui::Context) -> (Self, Option<CharacterValues>) {
        let live = Live::character(app);
        if live.0 {
            return (Self { shown: 0, live, lang: crate::i18n::current() }, None);
        }
        let values = character::shown_values(app);
        let hold = crate::font_menu::hold(app);
        let session = &app.session;
        let prefs = &session.prefs;
        let shown = (
            values.clone(),
            character::text_style(app),
            character::empty_story_families(app),
            // The fields' edit target, caret included: a field drops a value typed into it, or sent to it by a screen
            // reader or a script, when its target changed since the section last ran, and the Kerning field sets the
            // pair at the caret.
            character::character_target(app, true),
            // The font picker's sample text, which only an open picker shows, while a control outside the canvas has
            // the keyboard focus; an open picker has the focus. Typing on the canvas leaves the focus on the canvas.
            focus_off_canvas(app, ctx).then(|| crate::font_menu::sample_text(app)),
            (hold.settings, hold.filters, hold.document, hold.recently_added, hold.library),
            (session.type_unit(), session.east_asian_type_unit(), prefs.numbers_without_units_are_points, prefs.font_preview),
            vectorcraft_text::layout_inputs(),
        );
        (Self { shown: generation(ctx, "properties-character", shown), live, lang: crate::i18n::current() }, Some(values))
    }

    /// The Paragraph section's inputs: the alignment, Hyphenate, area type's vertical alignment and Dynamic Text it
    /// shows, the frames Dynamic Text's fields edit, and the length unit of those fields. While the section runs in
    /// every pass ([`Live`]), none of them is read. With the inputs, the reading, for the section to show.
    fn paragraph(app: &VectorcraftApp, ctx: &egui::Context) -> (Self, Option<ParagraphReading>) {
        let live = Live::paragraph(app);
        if live.0 {
            return (Self { shown: 0, live, lang: crate::i18n::current() }, None);
        }
        let reading = paragraph_reading(app);
        let shown = (reading.clone(), crate::canvas::general_lengths(app));
        (Self { shown: generation(ctx, "properties-paragraph", shown), live, lang: crate::i18n::current() }, Some(reading))
    }
}

/// Whether a control other than the current window's canvas has the keyboard focus.
pub(crate) fn focus_off_canvas(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    ctx.memory(|m| m.focused()).is_some_and(|focused| Some(focused) != canvas)
}

/// Whether a type section runs in every pass: while a scrubbed field or a dialog previews its edit ([`previewing`]), and
/// for the Character section also while the font menu previews a font. The active tool's own gesture (a drag on the
/// canvas, the Type tool's typing) is not such a preview: [`SectionInputs`] follows the values it changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Live(bool);

impl Live {
    /// Whether the Character section, which shows the font menu, runs in every pass now.
    fn character(app: &VectorcraftApp) -> Self {
        Live(previewing(app) || crate::font_menu::owns_preview(app))
    }

    /// Whether the Paragraph section runs in every pass now.
    fn paragraph(app: &VectorcraftApp) -> Self {
        Live(previewing(app))
    }
}

impl MemoProps for Live {
    fn key(&self, key: &mut MemoKey) {
        if self.0 {
            key.changes_every_pass();
        } else {
            key.feed_hash(&0u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::selection_sections::tests::{Section, pointer, runs_during, start_drag};
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_tools::PointerKind;

    thread_local! {
        /// How many times this thread ran the memoized Character section.
        pub(super) static CHARACTER_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// How many times this thread ran the memoized Paragraph section.
        pub(super) static PARAGRAPH_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn count_run(runs: &'static std::thread::LocalKey<std::cell::Cell<u64>>) {
        runs.with(|n| n.set(n.get() + 1));
    }

    /// The runs of the Character and Paragraph sections so far.
    fn runs() -> (u64, u64) {
        (CHARACTER_RUNS.with(std::cell::Cell::get), PARAGRAPH_RUNS.with(std::cell::Cell::get))
    }

    /// How many times the Character and Paragraph sections ran in the next `frames` frames.
    fn runs_in(panel: &mut Panel, frames: usize) -> (u64, u64) {
        let before = runs();
        for _ in 0..frames {
            panel.frame();
        }
        let after = runs();
        (after.0 - before.0, after.1 - before.1)
    }

    /// The whole Properties panel over point type "HHHHHHHHHHHH" at 36 pt whose first six characters are 12 pt, selected
    /// and edited by the Type tool with the caret at its end, after the frames that settle it.
    fn typing_panel() -> Panel {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let text = app.run("text.create", json!({"x": 40, "y": 140, "text": "HHHHHHHHHHHH", "size": 36})).unwrap();
        let text = text["id"].as_u64().expect("text.create answers the new type's id");
        app.run("text.setStyle", json!({"id": text, "start": 0, "end": 6, "size": 12})).unwrap();
        app.run("select.set", json!({"ids": [text]})).unwrap();
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 12, "caret": 12}));
        let mut panel = Panel::new(app, super::super::show);
        panel.room(egui::vec2(400.0, 2000.0));
        runs_in(&mut panel, 4);
        panel
    }

    /// Types `text` with the Type tool, as a key typed on the canvas does.
    fn type_into_canvas(panel: &mut Panel, text: &str) {
        let mut app = panel.app();
        let view = app.view_info();
        app.session.tool_text(text, view).unwrap();
    }

    /// Moves the Type tool's selection in the edited text to `anchor`..`caret`, as an arrow key or a click does.
    fn select_in_text(panel: &mut Panel, anchor: usize, caret: usize) {
        let mut app = panel.app();
        let editing = app.session.tool_options()["editing"].clone();
        app.session.set_tool_option("textSelection", &json!({"editing": editing, "anchor": anchor, "caret": caret}));
    }

    /// Characters typed at the caret in text of one style change nothing the Paragraph section shows: the frames that
    /// show each character replay it, and run the Character section once, for the caret the character moved; the
    /// Transform section still shows the type's new width. That holds for characters typed among the first twelve of
    /// the text too, which change the closed font picker's sample. Before the sections had `MemoView`s of their own, both
    /// ran in every frame. Reading what the sections show does not lay the text out for the kerning at the caret
    /// either, in the first frames or while the characters are typed. It runs in a process of its own
    /// ([`crate::testing::in_own_process`]): the sections' inputs hold the fonts' and hyphenation exceptions'
    /// generation, which are the whole process's.
    #[test]
    fn typing_at_a_caret_replays_the_paragraph_section() {
        if !crate::testing::in_own_process("panels::properties::type_sections::tests::typing_at_a_caret_replays_the_paragraph_section") {
            return;
        }
        let mut panel = typing_panel();
        let width = panel.value("Width");
        assert!(width.is_some(), "the Transform section shows the width");
        assert!(panel.app().canvas.caret_kerning.is_none(), "the first frames do not lay the text out for the kerning at the caret");
        let mut runs = (0, 0);
        for _ in 0..20 {
            type_into_canvas(&mut panel, "H");
            let (character, paragraph) = runs_in(&mut panel, 2);
            runs = (runs.0 + character, runs.1 + paragraph);
        }
        assert_eq!(
            panel.app().session.active().and_then(|d| d.interaction.as_ref()).map(|it| it.label.clone()).as_deref(),
            Some("Typing"),
            "the characters were typed in one typing session"
        );
        // Characters typed among the first twelve change the closed font picker's sample text, which it does not show.
        // The first typing ends before the caret moves, so the second one starts from the text with all of it.
        panel.app().session.commit_interaction().unwrap();
        select_in_text(&mut panel, 7, 7);
        runs_in(&mut panel, 2);
        for _ in 0..5 {
            type_into_canvas(&mut panel, "x");
            let (character, paragraph) = runs_in(&mut panel, 2);
            runs = (runs.0 + character, runs.1 + paragraph);
        }
        let text = character::first_selected_text(&panel.app()).map(|t| t.plain_text());
        assert_eq!(text.as_deref(), Some(format!("{}xxxxx{}", "H".repeat(7), "H".repeat(25)).as_str()), "the text holds every typed character");
        eprintln!("perf typed=25 character_runs={} paragraph_runs={}", runs.0, runs.1);
        assert_eq!(runs, (25, 0), "each typed character runs the Character section once and the Paragraph section never");
        assert_ne!(panel.value("Width"), width, "the Transform section shows the wider type");
        assert!(panel.app().canvas.caret_kerning.is_none(), "the typed text is not laid out for the kerning at the caret");
    }

    /// The Character section's inputs change with the family of a frame of an empty story selected whole that the edited
    /// frame does not have, though the shown values stay the same: the styles the section offers depend on it. It runs in
    /// a process of its own, as the test above does.
    #[test]
    fn a_family_in_another_empty_frame_changes_the_character_inputs() {
        if !crate::testing::in_own_process("panels::properties::type_sections::tests::a_family_in_another_empty_frame_changes_the_character_inputs") {
            return;
        }
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "", "font": "Source Sans 3", "area": {"width": 150, "height": 60}});
        let first = app.run("text.create", area).unwrap()["id"].as_u64().expect("text.create answers the new type's id");
        let second = app.run("text.thread.add", json!({"from": first, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64();
        let second = vectorcraft_doc::NodeId(second.expect("text.thread.add answers the new frame's id"));
        app.run("select.set", json!({"ids": [first]})).unwrap();
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": first, "anchor": 0, "caret": 0}));
        app.run("select.all", json!({})).unwrap();
        let ctx = crate::testing::ui_context();
        let mut inputs = |family: &str| {
            let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            let vectorcraft_doc::NodeKind::Text(text) = &mut doc.node_mut(second).unwrap().kind else { panic!("not text") };
            for run in &mut text.runs {
                run.style.font_family = family.into();
            }
            let (inputs, values) = SectionInputs::character(&mut app, &ctx);
            let values = values.expect("the section does not run in every pass");
            assert_eq!(values.family, None, "{family} differs from the edited frame's family");
            inputs.shown
        };
        let serif = inputs("Source Serif 4");
        assert_eq!(inputs("Source Serif 4"), serif, "the same story keeps the inputs");
        assert_ne!(inputs("JetBrains Mono"), serif, "another family changes them");
    }

    /// A caret moved to another pair runs the Character section once, though both pairs show the same values, with or
    /// without the keyboard focus in the Kerning field: the fields' edit target holds the caret, and the Kerning field
    /// sets the pair at the caret. It runs in a process of its own, as the test above does.
    #[test]
    fn a_caret_move_runs_the_character_section() {
        if !crate::testing::in_own_process("panels::properties::type_sections::tests::a_caret_move_runs_the_character_section") {
            return;
        }
        let mut panel = typing_panel();
        select_in_text(&mut panel, 10, 10);
        assert_eq!(runs_in(&mut panel, 3), (1, 0), "a caret move between like pairs runs the Character section once");
        panel.focus("Kerning");
        runs_in(&mut panel, 3);
        select_in_text(&mut panel, 8, 8);
        assert_eq!(runs_in(&mut panel, 3).0, 1, "with the focus in the Kerning field, the caret move runs the section once");
    }

    /// Sends `text` to the Kerning field, which does not have the keyboard focus, and checks that the pair at `caret` in
    /// the edited text takes it as its kerning and no other character has a kerning of its own.
    fn set_kerning_without_focus(panel: &mut Panel, caret: usize, text: &str, what: &str) {
        panel.set_text("Kerning", text);
        runs_in(panel, 2);
        let app = panel.app();
        let typed = character::first_selected_text(&app).expect("the Type tool edits the text");
        let (pair, before) = vectorcraft_text::edit::caret_kerning_target(&typed.plain_text(), caret).expect("the caret has a pair");
        assert!(!before, "the caret is inside a line");
        let value: f64 = text.parse().expect("a number");
        let kernings: Vec<Option<f64>> = typed.runs.iter().flat_map(|r| r.text.chars().map(|_| r.style.kerning)).collect();
        let wanted: Vec<Option<f64>> = (0..kernings.len()).map(|i| pair.contains(&i).then_some(value)).collect();
        assert_eq!(kernings, wanted, "{what}: only the pair at the caret takes the kerning");
    }

    /// A value a screen reader or a script sends to a Character field that does not have the keyboard focus (AccessKit
    /// `SetValue` with text) reaches the pair at the caret after characters typed at the caret, and after a caret moved
    /// between pairs that show the same values. It runs in a process of its own, as the tests above do.
    #[test]
    fn a_value_set_without_the_focus_is_applied_after_typing_and_a_caret_move() {
        if !crate::testing::in_own_process(
            "panels::properties::type_sections::tests::a_value_set_without_the_focus_is_applied_after_typing_and_a_caret_move",
        ) {
            return;
        }
        let mut panel = typing_panel();
        type_into_canvas(&mut panel, "HH");
        runs_in(&mut panel, 3);
        set_kerning_without_focus(&mut panel, 14, "50", "after typing");
        let mut panel = typing_panel();
        select_in_text(&mut panel, 10, 10);
        runs_in(&mut panel, 3);
        set_kerning_without_focus(&mut panel, 10, "75", "after a caret move");
    }

    /// A selection made at the caret (Shift+Arrow) and a caret moved into characters of another size change what the
    /// Character section shows: each runs it once, and it shows the new size. A new paragraph alignment runs the Paragraph
    /// section, and the frames after it replay both sections. It runs in a process of its own, as the test above does.
    #[test]
    fn a_range_or_another_style_at_the_caret_runs_the_sections() {
        if !crate::testing::in_own_process("panels::properties::type_sections::tests::a_range_or_another_style_at_the_caret_runs_the_sections") {
            return;
        }
        let mut panel = typing_panel();
        type_into_canvas(&mut panel, "HH");
        runs_in(&mut panel, 2);
        let size = panel.value("Font size");
        assert!(size.as_deref().is_some_and(|s| s.starts_with("36")), "the caret's size is 36 pt: {size:?}");
        select_in_text(&mut panel, 14, 13);
        assert_eq!(runs_in(&mut panel, 3).0, 1, "a selection at the caret runs the Character section once");
        select_in_text(&mut panel, 3, 3);
        assert_eq!(runs_in(&mut panel, 3).0, 1, "a caret moved into 12 pt characters runs the Character section once");
        let size = panel.value("Font size");
        assert!(size.as_deref().is_some_and(|s| s.starts_with("12")), "the section shows the characters' 12 pt: {size:?}");
        let id = panel.app().session.tool_options()["editing"].as_u64().unwrap();
        panel.app().run("text.setStyle", json!({"id": id, "justify": "center"})).unwrap();
        assert!(runs_in(&mut panel, 1).1 > 0, "a new alignment runs the Paragraph section");
        assert_eq!(panel.toggled("Align center"), Some(craft::behavior::Mixed::Same(true)), "the section shows the new alignment");
        // The toggles run the section while their pressed look animates.
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 3), (0, 0), "the frames after it replay both sections");
    }

    /// The More options buttons of the Character and Paragraph sections open their closed panel, and leave it in view while it
    /// floats.
    #[test]
    fn more_options_never_hides_its_panel() {
        let mut panel = selected_type(json!({"x": 40, "y": 140, "text": "Type"}), false);
        for (button, id) in [("More Character options", "character"), ("More Paragraph options", "paragraph")] {
            super::super::tests::assert_button_shows(&mut panel, button, id);
        }
    }

    /// The tooltip of More Character options names the shortcut of the Character panel, also one that changes while the
    /// section shows.
    #[test]
    fn more_options_names_the_shortcut_of_its_panel() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let button = "More Character options";
        let shortcuts = ["Cmd+T", "Shift+F11"];
        let tooltips = shortcuts.map(|keys| crate::keymap::with_keys(button, &[craft::keymap::Chord::parse(keys).unwrap()]));
        let mut panel = selected_type(json!({"x": 40, "y": 140, "text": "Type"}), false);
        for (keys, expected) in shortcuts.into_iter().zip(&tooltips) {
            panel.app().run("shortcuts.set", json!({"id": "panel:character", "shortcut": keys, "force": true})).unwrap();
            panel.frame_with(vec![egui::Event::PointerGone]);
            panel.hover(button);
            panel.advance(2.0);
            panel.frame();
            panel.frame();
            let painted: Vec<_> = tooltips.iter().filter(|text| !panel.painted(text).is_empty()).collect();
            assert_eq!(painted, [expected], "{keys}: {:?}", panel.texts());
        }
    }

    /// The whole Properties panel over the type that `text.create` makes from `create`, selected, after the frames that
    /// settle it. With `block`, Dynamic Text is on.
    fn selected_type(create: serde_json::Value, block: bool) -> Panel {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let text = app.run("text.create", create).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [text]})).unwrap();
        if block {
            app.run("type.dynamicText", json!({"on": true})).unwrap();
        }
        let mut panel = Panel::new(app, super::super::show);
        panel.room(egui::vec2(400.0, 2000.0));
        runs_in(&mut panel, 10);
        panel
    }

    /// The point `reference` (0 to 8, row by row) of the selection's bounding box.
    fn box_point(panel: &mut Panel, reference: usize) -> (f64, f64) {
        let at = panel.app().selection_box().unwrap().reference_point(reference);
        (at.x, at.y)
    }

    /// Drags the bottom right handle of the selected type's bounding box in six steps of one frame each, and checks after
    /// each step that the Character section shows the size and leading the type has in the document and the Paragraph
    /// section shows its Line Gap, if it has one. Undo after the drag shows the first size again. Returns the runs of the
    /// sections in the steps.
    fn runs_of_a_corner_drag(panel: &mut Panel) -> (u64, u64) {
        let size = |panel: &Panel| panel.value("Font size");
        let number = |text: Option<String>| text.and_then(|t| t.trim_matches(|c: char| !c.is_ascii_digit()).parse::<f64>().ok());
        let first = size(panel);
        let (x, y) = box_point(panel, 8);
        start_drag(panel, "selection", x, y);
        let mut shown = vec![first.clone(), size(panel)];
        let mut runs = (0, 0);
        for step in 1..=6 {
            let d = 12.0 + 15.0 * f64::from(step);
            pointer(panel, PointerKind::Drag, x + d, y + d);
            let (character, paragraph) = runs_in(panel, 1);
            runs = (runs.0 + character, runs.1 + paragraph);
            let values = character::shown_values(&mut panel.app());
            let in_field = number(size(panel)).unwrap();
            let in_document = f64::from(values.size.unwrap());
            assert!((in_field - in_document).abs() < 0.01, "step {step}: the field shows {in_field} for a size of {in_document}");
            if let Some(craft::text::ui::character::Leading::Fixed(leading)) = values.leading {
                let in_field = number(panel.value("Leading")).unwrap();
                assert!((in_field - f64::from(leading)).abs() < 0.01, "step {step}: the field shows {in_field} for a leading of {leading}");
            }
            let line_gap = dynamic_text::shown(&panel.app()).filter(|s| s.on == Some(true)).and_then(|s| s.line_gap);
            assert_eq!(line_gap.is_some(), panel.shows("Line Gap"), "step {step}: the Line Gap row shows with Dynamic Text on");
            shown.push(size(panel));
        }
        let steps = shown.len();
        shown.dedup();
        assert_eq!(shown.len(), steps, "every step shows another size: {shown:?}");
        pointer(panel, PointerKind::Up, x + 102.0, y + 102.0);
        runs_in(panel, 10);
        assert_eq!(runs_in(panel, 3), (0, 0), "after the drag, idle frames replay both sections");
        panel.app().run("edit.undo", json!({})).unwrap();
        runs_in(panel, 2);
        assert_eq!(size(panel), first, "Undo shows the first size");
        runs
    }

    /// A Selection tool drag that moves selected type changes nothing the type sections show: every move replays both,
    /// while the Transform section shows the type's new place. It runs in a process of its own, as the tests above do.
    #[test]
    fn moving_the_type_replays_both_sections() {
        if !crate::testing::in_own_process("panels::properties::type_sections::tests::moving_the_type_replays_both_sections") {
            return;
        }
        let mut panel = selected_type(json!({"x": 40, "y": 140, "text": "HHHHHHHH", "size": 36}), false);
        let (x, y) = box_point(&mut panel, 4);
        start_drag(&mut panel, "selection", x, y);
        let mut place = panel.value("X position");
        let mut runs = (0, 0);
        for step in 1..=10 {
            let d = 12.0 + 3.0 * f64::from(step);
            pointer(&mut panel, PointerKind::Drag, x + d, y + d * 0.5);
            let (character, paragraph) = runs_in(&mut panel, 2);
            runs = (runs.0 + character, runs.1 + paragraph);
            let now = panel.value("X position");
            assert_ne!(now, place, "move {step}: the Transform section shows where the type moved");
            place = now;
        }
        eprintln!("perf moves=10 character_runs={} paragraph_runs={}", runs.0, runs.1);
        assert_eq!(runs, (0, 0), "no move runs the Character or the Paragraph section");
    }

    /// A scale of point type by a handle of its bounding box changes its size: each step runs the Character section, which
    /// shows the new size, and replays the Paragraph section. It runs in a process of its own, as the tests above do.
    #[test]
    fn a_scale_of_point_type_shows_its_size_at_each_step() {
        if !crate::testing::in_own_process("panels::properties::type_sections::tests::a_scale_of_point_type_shows_its_size_at_each_step") {
            return;
        }
        let mut panel = selected_type(json!({"x": 40, "y": 140, "text": "HHHH", "size": 36}), false);
        let runs = runs_of_a_corner_drag(&mut panel);
        eprintln!("perf steps=6 character_runs={} paragraph_runs={}", runs.0, runs.1);
        assert_eq!(runs, (6, 0), "each step runs the Character section once and the Paragraph section never");
    }

    /// A drag of an area type frame's handle with Dynamic Text on fits the type to the frame again at each step: the
    /// Character section shows the new size and leading, and the Paragraph section, whose gaps stay, replays. It runs in
    /// a process of its own, as the tests above do.
    #[test]
    fn a_frame_drag_with_dynamic_text_shows_the_fitted_size_at_each_step() {
        if !crate::testing::in_own_process(
            "panels::properties::type_sections::tests::a_frame_drag_with_dynamic_text_shows_the_fitted_size_at_each_step",
        ) {
            return;
        }
        let mut panel = selected_type(json!({"x": 40, "y": 40, "text": "Panel", "size": 12, "area": {"width": 100, "height": 120}}), true);
        let runs = runs_of_a_corner_drag(&mut panel);
        eprintln!("perf steps=6 character_runs={} paragraph_runs={}", runs.0, runs.1);
        assert_eq!(runs, (6, 0), "each step runs the Character section once and the Paragraph section never");
    }

    /// The font family of the selected type in the document, with the font menu's preview.
    fn family(panel: &Panel) -> Option<String> {
        character::first_selected_text(&panel.app()).map(|text| text.first_style().font_family)
    }

    /// While the font menu of selected type is open, the sections that do not show it run only when the row under the
    /// pointer changes the font: a scroll that keeps the row runs none of them, and the Transform section shows the width
    /// of each hovered font. Escape, a pick and Undo leave the sections with the type's own width. It runs in a process of
    /// its own, as the tests above do.
    #[test]
    fn scrolling_the_font_menu_runs_no_section_that_does_not_show_it() {
        if !crate::testing::in_own_process("panels::properties::type_sections::tests::scrolling_the_font_menu_runs_no_section_that_does_not_show_it")
        {
            return;
        }
        let _faces = crate::testing::add_menu_faces();
        let open = |panel: &mut Panel| {
            panel.focus("Font family");
            panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
            runs_in(panel, 10);
            // Three rows down, which brings the rows after the type's font into view.
            for _ in 0..3 {
                panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
                runs_in(panel, 3);
            }
            assert_eq!(family(panel).as_deref(), Some("Menu Face 13"), "the row the keys reach previews its font");
        };
        let idle = |panel: &mut Panel| {
            runs_in(panel, 10);
            let mut type_runs = (0, 0);
            let others = runs_during(|| type_runs = runs_in(panel, 5));
            (type_runs.1, others)
        };
        let mut panel = selected_type(json!({"x": 40, "y": 140, "text": "HHHHHHHH", "size": 36, "font": "Menu Face 10"}), false);
        let width = panel.value("Width");
        open(&mut panel);
        let hovered = runs_during(|| {
            panel.hover("Menu Face 11");
            runs_in(&mut panel, 10);
        });
        assert_eq!(family(&panel).as_deref(), Some("Menu Face 11"), "the row under the pointer previews its font");
        assert!(hovered[Section::Transform as usize] > 0, "the hovered font runs the Transform section: {hovered:?}");
        let wider = panel.value("Width");
        assert_ne!(wider, width, "the Transform section shows the width in the hovered font");

        let row = panel.rect("Menu Face 11");
        let mut paragraph = 0;
        let others = runs_during(|| {
            for _ in 0..10 {
                let before = runs();
                panel.frame_with(vec![craft::ui::testing::pointer::wheel(-0.5)]);
                paragraph += runs().1 - before.1;
            }
        });
        assert_ne!(panel.rect("Menu Face 11").top(), row.top(), "the wheel scrolls the list");
        assert_eq!(family(&panel).as_deref(), Some("Menu Face 11"), "the pointer stays on the row");
        eprintln!("perf scrolled=10 paragraph_runs={paragraph} others={others:?}");
        assert_eq!((paragraph, others), (0, [0; 5]), "no scrolled frame runs the Paragraph section or a section of the selection");

        panel.hover("Menu Face 12");
        runs_in(&mut panel, 10);
        assert!(![&width, &wider].contains(&&panel.value("Width")), "another row shows its font's width");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(idle(&mut panel), (0, [0; 5]), "the closed menu leaves the sections to replay");
        assert_eq!((family(&panel).as_deref(), panel.value("Width")), (Some("Menu Face 10"), width.clone()), "Escape shows the first font's width");

        let undo_steps = |panel: &Panel| panel.app().session.doc().unwrap().history.undo.len();
        let steps = undo_steps(&panel);
        open(&mut panel);
        panel.hover("Menu Face 11");
        panel.click("Menu Face 11");
        assert_eq!(idle(&mut panel), (0, [0; 5]), "the pick leaves the sections to replay");
        assert_eq!(undo_steps(&panel), steps + 1, "the pick is one undo step");
        assert_eq!((family(&panel).as_deref(), panel.value("Width")), (Some("Menu Face 11"), wider), "the pick shows its font's width");
        panel.app().run("edit.undo", json!({})).unwrap();
        runs_in(&mut panel, 2);
        assert_eq!((family(&panel).as_deref(), panel.value("Width")), (Some("Menu Face 10"), width), "Undo shows the first font's width");
    }
}
