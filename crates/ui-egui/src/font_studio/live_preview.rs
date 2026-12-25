//! The Create Font preview, drawn on request or shortly after the settings change.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use vectorcraft_engine::font_export::{Letters, collect_for_preview};
use vectorcraft_engine::font_sample::SampleArt;

use super::{Studio, letter_grid};
use crate::VectorcraftApp;

/// The seconds without a change before the preview is drawn again.
const DELAY: f64 = 0.3;

/// The family name the preview is built with while the Family field is empty.
const UNNAMED: &str = "Preview";

/// The sample set in the font of some settings.
#[derive(Clone, Debug)]
pub(super) struct Picture {
    /// The outlines of the sample.
    pub(super) art: Arc<SampleArt>,
    /// The text of each line.
    pub(super) lines: Vec<String>,
    /// The letters it shows no drawing of, if any.
    pub(super) undrawn: Option<Undrawn>,
    /// A number no other picture has.
    pub(super) serial: u64,
}

impl Picture {
    /// The picture of `art`, set in the font of `letters`.
    pub(super) fn new(art: SampleArt, letters: &Letters) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let lines: Vec<String> = art.texts().map(str::to_owned).collect();
        let undrawn = Undrawn::of(letters, &art);
        Self { art: Arc::new(art), lines, undrawn, serial: SERIAL.fetch_add(1, Ordering::Relaxed) }
    }
}

/// The letters of a font that are not drawn yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Undrawn {
    /// The one to draw first: the first the sample needs, or else the first that has an artboard.
    first: String,
    /// How many others the letter grid shows as not drawn or the sample needs.
    more: usize,
}

impl Undrawn {
    /// The missing letters of the font of `letters`, set in the sample `art`; `None` while the sample needs none and no
    /// artboard waits for its letter.
    fn of(letters: &Letters, art: &SampleArt) -> Option<Self> {
        let drawn: BTreeSet<char> = letters.drawn().collect();
        let missing = |ch: &char| !drawn.contains(ch);
        let shown = |ch: &char| !ch.is_whitespace() && !ch.is_control() && !vectorcraft_text::is_format_control(*ch);
        let boxes = art.missing();
        // The boxes in the order of the text, then those of letters that shape differently from how they are typed.
        let sample = || art.texts().flat_map(str::chars).filter(|ch| boxes.contains(ch)).chain(boxes.iter().copied()).filter(shown);
        let mapped = || letters.keys().copied().filter(missing);
        let first = sample().chain(mapped()).next().map(String::from).or_else(|| letters.undrawn_names().next().map(str::to_owned))?;
        let characters: BTreeSet<char> = letter_grid::basic().filter(missing).chain(sample()).chain(mapped()).collect();
        Some(Self { first, more: (characters.len() + letters.undrawn_names().count()).saturating_sub(1) })
    }

    /// The note under the preview.
    pub(super) fn text(&self, lang: crate::i18n::Lang) -> String {
        let text = match self.more {
            0 => tl_later!("{letter} is not drawn yet"),
            1 => tl_later!("{letter} and 1 more letter are not drawn yet"),
            _ => tl_later!("{letter} and {count} more letters are not drawn yet"),
        };
        crate::i18n::fmt(crate::i18n::tr(lang, text), &[("letter", &self.first), ("count", &self.more.to_string())])
    }
}

/// A preview job that has not reported.
#[derive(Clone, Debug)]
struct Running {
    /// The identity of the job.
    ticket: Arc<()>,
    /// The revision of the drawing the job reads.
    revision: u64,
    /// The settings changed or the drawing was left after the job started, so its result is dropped.
    stale: bool,
}

/// The state of the live preview of one drawing's font.
#[derive(Clone, Debug, Default)]
pub(super) struct LivePreview {
    /// The settings shown were drawn, or could not be.
    pub(super) settled: bool,
    /// An inline preview requested but not yet started.
    requested: bool,
    /// When the next job starts, on the clock of egui's input.
    due: Option<f64>,
    /// The job still to report, if any.
    running: Option<Running>,
    /// The color settings and the state of the color profiles the picture was last asked for with.
    colors: Option<(vectorcraft_color::cms::ColorSettings, u64)>,
    /// Why the settings shown could not be drawn, in English.
    pub(super) error: Option<String>,
    /// The last picture that could be drawn. It stays while the settings change and when they cannot be drawn.
    pub(super) shown: Option<Picture>,
}

impl LivePreview {
    /// Marks the settings for another preview.
    pub(super) fn restart(&mut self) {
        self.requested = false;
        self.drawing_changed();
    }

    /// Invalidates the preview while keeping a request waiting for the drawing.
    pub(super) fn drawing_changed(&mut self) {
        self.settled = false;
        self.due = None;
        if let Some(running) = &mut self.running {
            running.stale = true;
        }
    }

    /// Takes what the settings shown gave: the picture, or why there is none. Any pending job is now stale.
    pub(super) fn settle(&mut self, drawn: Result<Picture, String>) {
        self.settled = true;
        self.due = None;
        if let Some(running) = &mut self.running {
            running.stale = true;
        }
        match drawn {
            Ok(picture) => {
                self.shown = Some(picture);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Drops the picture and error and marks the job stale when the drawing is no longer active.
    pub(super) fn leave(&mut self) {
        self.restart();
        self.shown = None;
        self.error = None;
    }
}

impl Studio {
    /// The settings the preview reads, for a job.
    fn preview_settings(&self) -> Studio {
        let family = if self.family.trim().is_empty() { UNNAMED.to_owned() } else { self.family.clone() };
        Studio { family, sample: self.sample.clone(), ..self.font_settings() }
    }

    /// The preview and the first drawn characters of these settings for `doc`.
    fn draw_preview(mut self, doc: &vectorcraft_doc::Document) -> Result<(Picture, String), String> {
        let baseline = self.baseline.unwrap_or(800);
        let mut letters = collect_for_preview(doc, &self.sequence, baseline, self.auto_space, self.margin, &self.features)?;
        self.features.apply(&mut letters)?;
        vectorcraft_engine::font_export::validate(&letters, &self.family, &self.pairs)?;
        self.mapped = letters.drawn().take(80).collect();
        Ok((self.proof_picture(&letters)?.1, self.mapped))
    }
}

/// Starts one preview job at a time, on request for inline jobs or after [`DELAY`] for background jobs.
pub(super) fn update(studio: &mut Studio, app: &mut VectorcraftApp, ctx: &egui::Context, requested: bool) {
    // Color layers and gradients show in the color settings of the last drawing.
    let colors = Some((vectorcraft_color::cms::working_settings(), vectorcraft_color::cms::profiles_generation()));
    if studio.live.colors != colors {
        studio.live.colors = colors;
        studio.live.restart();
    }
    let inline = app.jobs().runs_inline();
    studio.live.requested |= inline && requested;
    if studio.live.running.is_some() || (inline && !studio.live.requested) || (!inline && studio.live.settled) {
        return;
    }
    let Some(state) = app.session.active().filter(|state| studio.uid == Some(state.uid)) else { return };
    // Wait for tool edits and gestures to end before reading the drawing.
    if app.session.tool_editing() || crate::canvas::in_gesture(app, ctx) {
        studio.live.due = None;
        ctx.request_repaint_after_secs(DELAY as f32);
        return;
    }
    if !inline {
        let now = ctx.input(|input| input.time);
        let due = *studio.live.due.get_or_insert(now + DELAY);
        if now < due {
            ctx.request_repaint_after_secs((due - now) as f32);
            return;
        }
    }
    let (uid, revision, doc) = (state.uid, state.revision, state.doc.clone());
    let ticket = Arc::new(());
    studio.live.requested = false;
    studio.live.running = Some(Running { ticket: ticket.clone(), revision, stale: false });
    let colors = vectorcraft_color::cms::active();
    let settings = studio.preview_settings();
    let lost_ticket = ticket.clone();
    let lost = Box::new(move |app: &mut VectorcraftApp| {
        finish(app, uid, &lost_ticket, Err(tl_later!("The font preview could not be drawn.").into()));
    });
    crate::background::look_up(app, "vectorcraft-font-preview", lost, move || {
        let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
        let drawn = vectorcraft_color::cms::with_active(colors, || settings.draw_preview(&doc));
        Box::new(move |app: &mut VectorcraftApp| finish(app, uid, &ticket, drawn))
    });
    ctx.request_repaint();
}

/// Takes the reported job from the active Studio or its draft. Shows the result only if the drawing is active
/// and its revision and settings still match.
fn finish(app: &mut VectorcraftApp, uid: u64, ticket: &Arc<()>, drawn: Result<(Picture, String), String>) {
    let revision = app.session.active().filter(|state| state.uid == uid).map(|state| state.revision);
    let Some(studio) = super::studio_of(app, Some(uid)) else { return };
    let Some(running) = studio.live.running.take_if(|running| Arc::ptr_eq(&running.ticket, ticket)) else { return };
    // Results arrive before the window's next frame, so it may not have seen the drawing's last change.
    if running.stale || revision != Some(running.revision) {
        return;
    }
    let drawn = drawn.map(|(picture, mapped)| {
        studio.preview = Some(picture.art.clone());
        studio.mapped = mapped;
        picture
    });
    studio.live.settle(drawn);
}

#[cfg(test)]
mod tests {
    use super::super::tests::{canvas_point_beside_create_font, settle_preview as draw, studio_with_a_clean_glyph};
    use crate::tests::panel_harness::Panel;

    const PICTURE: &str = "Font preview A";

    fn edit(panel: &mut Panel, edit: impl FnOnce(&mut super::Studio)) {
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            edit(studio);
            studio.drop_preview();
        }
    }

    fn error(panel: &Panel) -> Option<String> {
        panel.app().ui.font_studio.as_ref().and_then(|studio| studio.live.error.clone())
    }

    /// The preview shows without a button, also while the font has no family name.
    #[test]
    fn the_preview_is_drawn_after_the_window_opens() {
        let mut panel = studio_with_a_clean_glyph();
        edit(&mut panel, |studio| studio.family.clear());
        assert!(!panel.shows(PICTURE), "nothing is drawn before the job ends");
        draw(&mut panel);
        assert_eq!(error(&panel), None);
        assert!(panel.shows(PICTURE));
        assert!(!panel.shows_role("Preview", craft::ui::contract::Role::BUTTON));
    }

    /// The note counts the other letters, and reads as a sentence for none, one and more of them.
    #[test]
    fn the_note_names_a_letter_and_counts_the_rest() {
        let note = |more| super::Undrawn { first: "B".into(), more }.text(crate::i18n::Lang::EN);
        assert_eq!(note(0), "B is not drawn yet");
        assert_eq!(note(1), "B and 1 more letter are not drawn yet");
        assert_eq!(note(58), "B and 58 more letters are not drawn yet");
    }

    /// Inline jobs draw only when Preview is pressed.
    #[test]
    fn inline_preview_waits_for_the_button() {
        let mut panel = studio_with_a_clean_glyph();
        {
            let mut app = panel.app();
            let host = craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared());
            app.host = std::sync::Arc::new(host.jobs(std::sync::Arc::new(craft::host::InlineJobs)).build());
        }
        draw(&mut panel);
        assert!(!panel.shows(PICTURE));
        assert!(panel.shows_role("Preview", craft::ui::contract::Role::BUTTON));

        panel.click("Preview");
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(panel.shows(PICTURE));

        panel.set_text("Sample", "AA");
        draw(&mut panel);
        assert!(panel.shows(PICTURE));
        assert!(!panel.shows("Font preview AA"));

        panel.click("Preview");
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(panel.shows("Font preview AA"));
        assert!(!panel.shows(PICTURE));

        edit(&mut panel, |studio| studio.pairs = "AV".into());
        panel.click("Preview");
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        let why = error(&panel).unwrap();
        assert!(!panel.painted_runs(&why).is_empty(), "{why}");
        edit(&mut panel, |studio| studio.pairs.clear());
        panel.frame();
        assert!(panel.painted_runs(&why).is_empty(), "the corrected settings show no old error");
    }

    #[test]
    fn inline_preview_waits_for_a_pending_tool_edit() {
        use serde_json::json;
        use vectorcraft_tools::{PointerEvent, PointerKind};

        let mut panel = studio_with_a_clean_glyph();
        {
            let mut app = panel.app();
            let host = craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared());
            app.host = std::sync::Arc::new(host.jobs(std::sync::Arc::new(craft::host::InlineJobs)).build());
            // Keep the merge shapes outside the glyph artboard.
            let ids: Vec<_> = (0..40)
                .map(|k| app.run("shape.rectangle", json!({"x": 400 + k * 10, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone())
                .collect();
            app.run("select.set", json!({"ids": ids})).unwrap();
        }
        draw(&mut panel);
        {
            let mut app = panel.app();
            let view = app.view_info();
            app.session.select_tool("shapeBuilder", view).unwrap();
            app.session.pointer(&PointerEvent::new(PointerKind::Move, 415., 10.), view).unwrap();
            app.session.tool_poll(view, true).unwrap();
            for kind in [PointerKind::Down, PointerKind::Up] {
                app.session.pointer(&PointerEvent::new(kind, 415., 10.), view).unwrap();
            }
            assert!(app.session.tool_editing());
        }

        panel.click("Preview");
        panel.frame();
        assert!(panel.app().session.tool_editing());
        assert!(!panel.app().background.looking_up());
        assert!(!panel.shows(PICTURE));

        let revision = panel.app().session.active().unwrap().revision;
        panel.app().session.finish_tool_edit().unwrap();
        assert!(!panel.app().session.tool_editing());
        assert_ne!(panel.app().session.active().unwrap().revision, revision);
        draw(&mut panel);
        assert!(panel.shows(PICTURE));
    }

    /// The mapped characters return when the changed settings are drawn.
    #[test]
    fn the_preview_shows_the_mapped_characters() {
        let mut panel = studio_with_a_clean_glyph();
        draw(&mut panel);
        {
            let mut app = panel.app();
            let studio = app.ui.font_studio.as_mut().unwrap();
            assert_eq!(studio.mapped, "A");
            studio.family = "Changed".into();
            studio.settings_changed();
            assert!(studio.mapped.is_empty());
        }
        draw(&mut panel);
        assert_eq!(panel.app().ui.font_studio.as_ref().unwrap().mapped, "A");
    }

    /// A change starts no job until the wait after it ends.
    #[test]
    fn a_change_waits_before_starting_a_job() {
        let mut panel = studio_with_a_clean_glyph();
        draw(&mut panel);
        edit(&mut panel, |studio| studio.sample = "AA".into());
        panel.frame();
        panel.advance(super::DELAY / 2.);
        panel.frame();
        assert!(!panel.app().background.looking_up());
        panel.advance(super::DELAY);
        panel.frame();
        assert!(panel.app().background.looking_up());
    }

    /// A changed sample waits for a canvas drag to end before it is drawn.
    #[test]
    fn a_change_waits_for_a_canvas_drag() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Document, Node};

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(40., 60., 200., 300.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).unwrap();
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        let mut app = crate::VectorcraftApp::new(session, Default::default());
        let uid = app.session.active().map(|state| state.uid);
        app.ui.font_studio = Some(super::Studio { open: true, uid, family: "Proof".into(), margin: 50, ..Default::default() });
        app.select_tool("selection");
        let mut panel = Panel::new(app, |app, ui| app.ui(ui));
        panel.exact_window(egui::vec2(1200., 640.)).frame();
        draw(&mut panel);
        assert_eq!(panel.app().ui.font_studio.as_ref().unwrap().live.shown.as_ref().unwrap().lines, ["A"]);

        edit(&mut panel, |studio| studio.sample = "AA".into());
        panel.frame();
        let start = canvas_point_beside_create_font(&panel);
        let center = panel.app().canvas_view().unwrap().rect.center();
        let end = start + egui::vec2((center.x - start.x).signum() * 24., 0.);
        panel.frame_with(vec![egui::Event::PointerMoved(start)]);
        panel.press_at_next_frame(start);
        panel.frame_with(vec![egui::Event::PointerMoved(end)]);
        assert!(crate::canvas::in_gesture(&panel.app(), panel.ctx()));
        for _ in 0..2 {
            panel.advance(super::DELAY * 2.);
            panel.frame();
            let app = panel.app();
            assert!(crate::canvas::in_gesture(&app, panel.ctx()));
            assert!(!app.session.tool_editing());
            let live = &app.ui.font_studio.as_ref().unwrap().live;
            assert!(live.running.is_none());
            assert_eq!(live.shown.as_ref().unwrap().lines, ["A"]);
        }

        panel.release();
        assert!(!crate::canvas::in_gesture(&panel.app(), panel.ctx()));
        draw(&mut panel);
        assert_eq!(panel.app().ui.font_studio.as_ref().unwrap().live.shown.as_ref().unwrap().lines, ["AA"]);
    }

    /// A Studio starts no job for another drawing.
    #[test]
    fn an_inactive_studio_starts_no_job() {
        let panel = studio_with_a_clean_glyph();
        let mut app = panel.app();
        let mut studio = app.ui.font_studio.take().unwrap();
        app.session.add_document(vectorcraft_doc::Document::new(300., 500.), None);
        assert_ne!(studio.uid, app.session.active().map(|state| state.uid));
        studio.live.colors = Some((vectorcraft_color::cms::working_settings(), vectorcraft_color::cms::profiles_generation()));
        studio.live.due = Some(0.);
        super::update(&mut studio, &mut app, panel.ctx(), false);
        assert!(studio.live.running.is_none());
    }

    /// Switching drawings while a job runs drops its result, and the first drawing is drawn again on return.
    #[test]
    fn switching_drawings_drops_the_running_jobs_result() {
        let mut panel = studio_with_a_clean_glyph();
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        assert!(panel.app().background.looking_up(), "the job started");
        let uid = panel.app().session.active().unwrap().uid;
        panel.app().session.add_document(vectorcraft_doc::Document::new(300., 500.), None);
        panel.frame();
        panel.frame();
        assert!(panel.app().ui.font_drafts.get(&uid).unwrap().live.running.is_some());
        crate::background::wait_lookups(&mut panel.app());
        assert!(panel.app().ui.font_drafts.get(&uid).unwrap().live.running.is_none());
        assert!(panel.app().ui.font_drafts.get(&uid).unwrap().live.shown.is_none());
        assert!(panel.app().ui.font_studio.as_ref().unwrap().live.shown.is_none());
        assert!(panel.app().session.set_active(0));
        panel.frame();
        assert!(!panel.shows(PICTURE));
        draw(&mut panel);
        assert!(panel.shows(PICTURE));
    }

    /// Returning before a job reports waits for it before drawing again.
    #[test]
    fn returning_to_a_drawing_waits_for_its_running_job() {
        let mut panel = studio_with_a_clean_glyph();
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        let ticket = panel.app().ui.font_studio.as_ref().unwrap().live.running.as_ref().unwrap().ticket.clone();
        panel.app().session.add_document(vectorcraft_doc::Document::new(300., 500.), None);
        panel.frame();
        assert!(panel.app().session.set_active(0));
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        let running = panel.app().ui.font_studio.as_ref().unwrap().live.running.clone().unwrap();
        assert!(running.stale);
        assert!(std::sync::Arc::ptr_eq(&running.ticket, &ticket));
        crate::background::wait_lookups(&mut panel.app());
        assert!(panel.app().ui.font_studio.as_ref().unwrap().live.running.is_none());
        assert!(!panel.shows(PICTURE));
        draw(&mut panel);
        assert!(panel.shows(PICTURE));
    }

    /// Editing the Sample field draws the new text.
    #[test]
    fn typing_in_the_sample_draws_the_new_text() {
        let mut panel = studio_with_a_clean_glyph();
        draw(&mut panel);
        assert!(panel.shows(PICTURE));
        panel.set_text("Sample", "AA");
        draw(&mut panel);
        assert!(panel.shows("Font preview AA"));
        assert!(!panel.shows(PICTURE));
    }

    /// The picture is dropped when another drawing becomes active and drawn again on return.
    #[test]
    fn an_inactive_drawing_keeps_no_picture() {
        let mut panel = studio_with_a_clean_glyph();
        draw(&mut panel);
        assert!(panel.shows(PICTURE));
        let uid = panel.app().session.active().unwrap().uid;
        panel.app().session.add_document(vectorcraft_doc::Document::new(300., 500.), None);
        panel.frame();
        panel.frame();
        assert!(panel.app().ui.font_drafts.get(&uid).unwrap().live.shown.is_none());
        assert!(panel.app().session.set_active(0));
        panel.frame();
        assert!(!panel.shows(PICTURE));
        draw(&mut panel);
        assert!(panel.shows(PICTURE));
    }

    /// Settings that build no font keep the last picture and say what is wrong. Correct settings clear the message.
    #[test]
    fn an_error_shows_beside_the_last_picture() {
        let mut panel = studio_with_a_clean_glyph();
        draw(&mut panel);
        edit(&mut panel, |studio| studio.pairs = "AV".into());
        draw(&mut panel);
        let message = error(&panel);
        assert!(message.is_some(), "the unfinished pair is reported");
        let shown = super::super::error_text(crate::i18n::Lang::EN, &message.unwrap_or_default());
        assert!(panel.shows(&shown), "{shown}");
        assert!(panel.is_live(&shown), "the error is a live region: {shown}");
        assert!(panel.shows(PICTURE), "the last picture stays");
        edit(&mut panel, |studio| studio.pairs.clear());
        draw(&mut panel);
        assert_eq!(error(&panel), None);
        assert!(panel.shows(PICTURE));
    }

    /// A change made while a job runs drops the job's result, and the changed settings are drawn next.
    #[test]
    fn a_change_during_a_job_drops_its_result() {
        let mut panel = studio_with_a_clean_glyph();
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        assert!(panel.app().background.looking_up(), "the job started");
        edit(&mut panel, |studio| studio.sample = "AA".into());
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(!panel.shows(PICTURE), "the result for the earlier sample is dropped");
        draw(&mut panel);
        assert!(panel.shows("Font preview AA"));
    }

    /// A change to the drawing while a job runs drops the job's result, though no frame has shown the change yet.
    #[test]
    fn a_changed_drawing_drops_the_running_jobs_result() {
        let mut panel = studio_with_a_clean_glyph();
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        assert!(panel.app().background.looking_up(), "the job started");
        panel.app().run("shape.rectangle", serde_json::json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap();
        crate::background::wait_lookups(&mut panel.app());
        assert!(panel.app().ui.font_studio.as_ref().is_some_and(|studio| studio.live.shown.is_none()));
        draw(&mut panel);
        assert!(panel.shows(PICTURE), "the changed drawing is drawn next");
    }

    /// Changed color settings have the preview drawn again.
    #[test]
    fn changed_color_settings_draw_the_preview_again() {
        use vectorcraft_color::cms;

        let mut panel = studio_with_a_clean_glyph();
        draw(&mut panel);
        assert!(!panel.app().background.looking_up());
        let changed = cms::ColorSettings { bpc: !cms::working_settings().bpc, ..cms::working_settings() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&changed).unwrap()), || {
            for _ in 0..3 {
                panel.advance(1.);
                panel.frame();
            }
        });
        assert!(panel.app().background.looking_up());
    }

    /// A closed window draws no preview.
    #[test]
    fn a_closed_window_starts_no_job() {
        let mut panel = studio_with_a_clean_glyph();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.open = false;
        }
        // The letters were asked for while the window was open.
        crate::background::wait_lookups(&mut panel.app());
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        assert!(!panel.app().background.looking_up());
    }

    /// Unchanged settings are drawn once.
    #[test]
    fn a_drawn_preview_starts_no_other_job() {
        let mut panel = studio_with_a_clean_glyph();
        draw(&mut panel);
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
        assert!(!panel.app().background.looking_up());
    }
}
