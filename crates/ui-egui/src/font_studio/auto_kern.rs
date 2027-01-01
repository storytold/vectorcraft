//! Auto Space and Kern in the Create Font window: its controls, and the job that spaces and kerns the whole font.

use std::sync::Arc;

use craft::ui::display::Progress as ProgressBar;
use serde_json::Value;
use vectorcraft_engine::EngineError;
use vectorcraft_engine::cmd::fileio::progress::{self, Progress};
use vectorcraft_engine::font_auto_kern::{AutoKerning, auto_space_and_kern};

use super::*;

const LABEL: &str = tl_later!("Auto Space and Kern");
const CHANGED: &str = tl_later!("The drawing or the font changed before the kerning was ready. Choose Auto Space and Kern again.");
/// The settings that the spacing and the kerning do not depend on.
const FREE: [&str; 3] = ["family", "sample", "characterSets"];

/// A job whose result is not saved yet.
#[derive(Clone, Debug)]
struct Running {
    /// The identity of the job.
    ticket: Arc<()>,
    /// The drawing the job reads, and its revision.
    doc: Arc<vectorcraft_doc::Document>,
    revision: u64,
    /// The font settings the job reads.
    settings: Value,
    progress: Arc<Progress>,
    /// What the job made, once it reported.
    result: Option<Result<AutoKerning, String>>,
}

/// What Auto Space and Kern keeps for the font of one drawing.
#[derive(Clone, Debug, Default)]
pub(super) struct AutoKern {
    /// Whether the next run also changes the pairs set by hand.
    replace: bool,
    running: Option<Running>,
    /// The result of the last run, until the settings change.
    made: Option<AutoKerning>,
}

impl AutoKern {
    /// Stops the job. Its result is dropped.
    pub(super) fn cancel(&mut self) {
        if let Some(running) = self.running.take() {
            running.progress.cancel();
        }
    }

    /// Drops the result shown, which describes other settings.
    pub(super) fn settings_changed(&mut self) {
        self.made = None;
    }
}

/// Opens the Kerning tab of Create Font and asks for a run for the active drawing, as the command does without
/// parameters.
pub(crate) fn open(app: &mut VectorcraftApp) {
    open_at(app, window::Tab::Kerning);
    app.ui.font_studio_view.auto_kern.extend(app.session.active().map(|state| state.uid));
}

/// Shows the controls. → whether a setting changed.
pub(super) fn show(ui: &mut egui::Ui, studio: &mut Studio, action: &mut Option<&'static str>, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut changed = false;
    FieldGroup::new(tr("Whole font")).show(ui, |ui, _| {
        changed |= captioned_slider(ui, &mut studio.margin, 0..=500, tr("Margin on each side"));
        let mut keep = !studio.auto_kern.replace;
        let tip = tr("Pairs that you added or changed stay, and pairs that you deleted do not come back.");
        Checkbox::new(Bind::bound(&mut keep)).label(tr("Keep pairs set by hand")).tooltip(tip).show(ui);
        studio.auto_kern.replace = !keep;
        let Some(running) = &studio.auto_kern.running else {
            let tip = tr("Fits the margin on each side of every glyph and kerns all characters by their shapes. Custom glyph metrics stay.");
            if Button::new(tr(LABEL)).tooltip(tip).show(ui).clicked() {
                *action = Some("auto-kern");
            }
            return;
        };
        let done = running.progress.fraction().unwrap_or(0.) as f32;
        let cancel = Button::new(tr("Cancel")).show(ui).clicked();
        ProgressBar::new(done).label(tr("Spacing and kerning the font")).show(ui);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        if cancel {
            studio.auto_kern.cancel();
        }
    });
    if let Some(made) = &studio.auto_kern.made {
        let count = |template: &'static str, count: usize| crate::i18n::fmt(tr(template), &[("count", &count.to_string())]);
        let mut parts = vec![count(tl_later!("Kerning pairs: {count}."), made.pairs)];
        if made.by_hand > 0 {
            parts.push(count(tl_later!("Pairs set by hand: {count}."), made.by_hand));
        }
        if made.left_out > 0 {
            parts.push(count(tl_later!("A font holds up to 10,920 pairs. Pairs left out: {count}."), made.left_out));
        }
        let tone = if made.left_out > 0 { Tone::Warn } else { Tone::Good };
        Notice::new(tone, parts.join(" ")).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
    changed
}

/// Saves the settings shown, so undo takes back the spacing and the kerning alone, and starts the job. Settings that the
/// run can put right, such as the pairs of a lost artboard, do not save yet; the result then saves them too. Saved
/// settings that cannot be read stay as they are: only Save Settings replaces them, and the run needs it first.
pub(super) fn start(studio: &mut Studio, app: &mut VectorcraftApp) -> Result<(), String> {
    if studio.auto_kern.running.is_some() {
        return Ok(());
    }
    if app.session.tool_editing() {
        return Err("Finish the current tool edit before working with the font.".into());
    }
    if studio.unread.is_some() {
        return Err("Save the settings before you space and kern the font.".into());
    }
    studio.auto_kern.made = None;
    let replace = studio.auto_kern.replace;
    let settings = studio.settings_value()?;
    // The job checks the settings again and reports what stays wrong.
    let _ = studio.store(&mut app.session);
    let job = settings.clone();
    let state = app.session.active().ok_or("Open a document first.")?;
    let (uid, doc) = (state.uid, state.doc.clone());
    let running = Running { ticket: Arc::new(()), doc: doc.clone(), revision: state.revision, settings, progress: Progress::new(), result: None };
    let (ticket, lost_ticket, shown) = (running.ticket.clone(), running.ticket.clone(), running.progress.clone());
    studio.auto_kern.running = Some(running);
    let lost = Box::new(move |app: &mut VectorcraftApp| {
        finish(app, uid, &lost_ticket, Err(tl_later!("The font could not be kerned.").into()));
    });
    crate::background::look_up(app, "vectorcraft-font-kerning", lost, move || {
        let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
        let made = progress::scope(&shown, || auto_space_and_kern(&doc, &job, None, replace));
        let made = made.map_err(|error| match error {
            EngineError::BadParams { msg, .. } => msg,
            other => other.to_string(),
        });
        Box::new(move |app: &mut VectorcraftApp| finish(app, uid, &ticket, made))
    });
    Ok(())
}

/// Whether two settings of a font give the same spacing and kerning.
fn same_font(a: &Value, b: &Value) -> bool {
    let used = |settings: &Value| {
        let mut settings = settings.clone();
        if let Some(settings) = settings.as_object_mut() {
            settings.retain(|key, _| !FREE.contains(&key.as_str()));
        }
        settings
    };
    used(a) == used(b)
}

/// Hands the result of the job `ticket` to the font of the drawing `uid`, which saves it in the next frame.
fn finish(app: &mut VectorcraftApp, uid: u64, ticket: &Arc<()>, result: Result<AutoKerning, String>) {
    let in_window = app.ui.font_studio.as_mut().filter(|studio| studio.uid == Some(uid));
    let studio = in_window.or_else(|| app.ui.font_drafts.get_mut(&uid));
    let running = studio.and_then(|studio| studio.auto_kern.running.as_mut());
    if let Some(running) = running.filter(|running| Arc::ptr_eq(&running.ticket, ticket)) {
        running.result = Some(result);
    }
}

/// Whether `state` still has the drawing that the job reads. [`vectorcraft_engine::DocState::same_content`] treats
/// laying type out in other fonts and updating dates on save as unchanged. The job kerns the paths on the glyph
/// artboards, which neither changes. Type that a new layout moves onto one of them leaves its kerning as it is, and the
/// export of the font reports it, like any type there.
fn same_drawing(state: &vectorcraft_engine::DocState, running: &Running) -> bool {
    state.revision == running.revision || state.same_content(&running.doc)
}

/// Saves the result of a finished job as one undo step, unless the drawing or the font changed since it started. The
/// result waits while a tool, a drag or the preview of a dialog edits the drawing. `studio` is the one of the active
/// drawing.
pub(super) fn save_result(studio: &mut Studio, app: &mut VectorcraftApp, ctx: &egui::Context) {
    if studio.auto_kern.running.as_ref().is_none_or(|running| running.result.is_none()) {
        return;
    }
    let previewing = app.session.active().is_some_and(|state| state.interaction.is_some());
    if previewing || app.session.tool_editing() || crate::canvas::in_gesture(app, ctx) {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    let Some(mut running) = studio.auto_kern.running.take() else { return };
    let Some(result) = running.result.take() else { return };
    let saved = result.and_then(|made| {
        let mut settings = studio.settings_value()?;
        let unchanged = app.session.active().is_some_and(|state| same_drawing(state, &running));
        if !unchanged || !same_font(&settings, &running.settings) {
            return Err(CHANGED.into());
        }
        let text = |key: &str| made.settings[key].as_str().unwrap_or_default().to_owned();
        let (pairs, automatic) = (text("pairs"), text("autoKerning"));
        settings["autoSpace"] = true.into();
        settings["pairs"] = pairs.as_str().into();
        settings["autoKerning"] = automatic.as_str().into();
        studio.save(&mut app.session, &settings)?;
        studio.settings_changed();
        (studio.auto_space, studio.pairs, studio.auto_kerning) = (true, pairs, automatic);
        studio.auto_kern.made = Some(made);
        Ok(())
    });
    if let Err(error) = saved {
        studio.fail(error);
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use craft::host::ManualJobs;
    use craft_geom::{BezPath, PathData, Rect};
    use vectorcraft_doc::{Appearance, Document, Node};

    use super::super::tests::{canvas_point_beside_create_font, clean_glyph_panel, font_action, open_tab};
    use super::*;
    use crate::tests::panel_harness::Panel;

    const CHANGED_PAIR: &str = "AV -7";

    /// An app with a drawing of the letters A, V and H, whose background work waits in `jobs`.
    fn app_with_letters(jobs: &Arc<ManualJobs>) -> VectorcraftApp {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut doc = Document::new(600., 1000.);
        let template = doc.artboards[0].clone();
        doc.artboards.clear();
        let layer = doc.layers[0].id;
        let letters: [(&str, &[(f64, f64)]); 3] = [
            ("A", &[(0., 800.), (300., 100.), (600., 800.)]),
            ("H", &[(700., 100.), (1000., 100.), (1000., 800.), (700., 800.)]),
            ("V", &[(1400., 100.), (2000., 100.), (1700., 800.)]),
        ];
        for (index, (name, points)) in letters.into_iter().enumerate() {
            let mut board = template.clone();
            board.id = index as u32 + 1;
            board.name = name.into();
            board.rect = Rect::new(index as f64 * 700., 0., index as f64 * 700. + 600., 1000.);
            doc.artboards.push(board);
            let mut path = BezPath::new();
            path.move_to(points[0]);
            points[1..].iter().for_each(|&point| path.line_to(point));
            path.close_path();
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
            doc.insert(Some(layer), 0, node).unwrap();
        }
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
        app
    }

    /// The Kerning tab of Create Font.
    fn kerning_tab(jobs: &Arc<ManualJobs>) -> Panel {
        kerning_tab_of(app_with_letters(jobs))
    }

    fn kerning_tab_of(mut app: VectorcraftApp) -> Panel {
        let uid = app.session.active().map(|state| state.uid);
        app.ui.font_studio = Some(Studio { open: true, uid, family: "Proof".into(), margin: 50, ..Default::default() });
        let mut panel = clean_glyph_panel(app);
        open_tab(&mut panel, "Kerning");
        panel
    }

    fn finish_jobs(panel: &mut Panel, jobs: &ManualJobs) {
        jobs.run_all();
        crate::background::wait_lookups(&mut panel.app());
        // One frame saves the result and the next one shows it.
        panel.frame();
        panel.frame();
    }

    fn studio(panel: &Panel) -> Studio {
        panel.app().ui.font_studio.clone().expect("Create Font is open")
    }

    fn saved_pairs(panel: &Panel) -> String {
        let app = panel.app();
        let settings = app.session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned().unwrap_or_default();
        settings["pairs"].as_str().unwrap_or_default().into()
    }

    #[test]
    fn a_run_shows_its_progress_and_saves_one_undo_step() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        panel.frame();
        assert!(panel.shows("Cancel") && panel.shows("Spacing and kerning the font"));
        assert!(!panel.shows(LABEL));
        finish_jobs(&mut panel, &jobs);

        let pairs = saved_pairs(&panel);
        assert!(pairs.contains("AV -") && pairs.contains("VA -"), "{pairs}");
        assert_eq!(studio(&panel).pairs, pairs);
        assert!(panel.shows("Kerning pairs: 2."));
        assert!(panel.shows(LABEL) && !panel.shows("Cancel"));

        panel.app().run("edit.undo", serde_json::json!({})).unwrap();
        panel.frame();
        assert_eq!(saved_pairs(&panel), "");
        assert_eq!(studio(&panel).family, "Proof", "the settings shown before the run stay saved");
    }

    /// A run does not replace saved settings that cannot be read. Save Settings does, and the run works after it.
    #[test]
    fn a_run_waits_for_a_save_when_the_saved_settings_cannot_be_read() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        let unreadable = serde_json::json!({"family": "Kept", "margin": "wide"});
        if let Some(state) = panel.app().session.active_mut() {
            Arc::make_mut(&mut state.doc).unknown.insert(KEY.into(), unreadable.clone());
        }
        panel.frame();
        panel.frame();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            assert!(studio.unread.is_some());
            studio.family = "Proof".into();
        }
        panel.frame();
        let saved = |panel: &Panel| panel.app().session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned();

        panel.click(LABEL);
        panel.frame();
        assert_eq!(saved(&panel), Some(unreadable));
        assert!(studio(&panel).auto_kern.running.is_none());
        assert_eq!(studio(&panel).error, "Save the settings before you space and kern the font.");

        font_action(&mut panel, "Save Settings");
        panel.frame();
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        assert!(saved_pairs(&panel).contains("AV -"));
    }

    #[test]
    fn a_pair_changed_in_the_field_stays_until_the_option_is_off() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        panel.set_text("Kerning (AV -60, To -30)", CHANGED_PAIR);
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        // VA was deleted in the field.
        assert_eq!(saved_pairs(&panel), CHANGED_PAIR);
        assert!(panel.shows("Kerning pairs: 1. Pairs set by hand: 1."));

        panel.click("Keep pairs set by hand");
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        let pairs = saved_pairs(&panel);
        assert!(!pairs.contains(CHANGED_PAIR) && pairs.contains("VA -"), "{pairs}");
    }

    #[test]
    fn a_canceled_run_keeps_the_kerning() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        panel.frame();
        panel.click("Cancel");
        panel.frame();
        assert!(panel.shows(LABEL));
        finish_jobs(&mut panel, &jobs);
        assert_eq!(saved_pairs(&panel), "");
        assert_eq!(studio(&panel).error, "");
    }

    #[test]
    fn a_result_for_other_settings_is_dropped() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        panel.frame();
        panel.set_text("Kerning (AV -60, To -30)", CHANGED_PAIR);
        finish_jobs(&mut panel, &jobs);
        assert_eq!(studio(&panel).pairs, CHANGED_PAIR);
        assert_eq!(saved_pairs(&panel), "");
        assert!(panel.shows(CHANGED));
    }

    #[test]
    fn a_deleted_pair_stays_away_when_the_other_pairs_lost_their_artboard() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        let made = saved_pairs(&panel);
        let kept = made.split(", ").find(|pair| pair.starts_with("AV")).unwrap();
        panel.set_text("Kerning (AV -60, To -30)", kept);
        for name in ["X", "V"] {
            panel.app().run("artboard.rename", serde_json::json!({"index": 2, "name": name})).unwrap();
            panel.frame();
            // A canceled run changes neither the pairs nor their record.
            let before = studio(&panel);
            panel.click(LABEL);
            panel.frame();
            panel.click("Cancel");
            panel.frame();
            assert_eq!((studio(&panel).pairs, studio(&panel).auto_kerning), (before.pairs, before.auto_kerning));
            panel.click(LABEL);
            finish_jobs(&mut panel, &jobs);
            assert!(saved_pairs(&panel).contains(&format!("A{name} -")), "{}", studio(&panel).error);
        }
        assert!(!saved_pairs(&panel).contains("VA -"));
    }

    #[test]
    fn a_run_fits_an_artboard_that_is_wider_than_a_glyph_can_be() {
        let jobs = Arc::new(ManualJobs::new());
        let mut app = app_with_letters(&jobs);
        Arc::make_mut(&mut app.session.active_mut().unwrap().doc).artboards[2].rect = Rect::new(1400., 0., 18400., 1000.);
        let mut panel = kerning_tab_of(app);
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        assert!(saved_pairs(&panel).contains("AV -"), "{}", studio(&panel).error);
        assert!(studio(&panel).auto_space);
        panel.app().run("edit.undo", serde_json::json!({})).unwrap();
        panel.frame();
        assert!(!studio(&panel).auto_space, "one undo step takes the fitted spacing back too");
    }

    #[test]
    fn closing_the_window_stops_the_runs_of_other_drawings() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        panel.frame();
        let running = studio(&panel);
        let progress = running.auto_kern.running.as_ref().unwrap().progress.clone();
        let uid = running.uid.unwrap();
        {
            let mut app = panel.app();
            app.ui.font_drafts.insert(uid, running);
            app.ui.font_studio = None;
        }
        panel.frame();
        assert!(progress.cancelled());
        assert!(panel.app().ui.font_drafts[&uid].auto_kern.running.is_none());
    }

    /// A result that is ready in the frame that closes the window is dropped, and that frame ends the run.
    #[test]
    fn closing_the_window_drops_a_result_that_is_ready() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        panel.frame();
        panel.hover("Close");
        let close = panel.rect("Close").center();
        panel.press_at_next_frame(close);
        assert!(studio(&panel).open);
        jobs.run_all();
        crate::background::wait_lookups(&mut panel.app());
        assert!(studio(&panel).auto_kern.running.is_some_and(|running| running.result.is_some()));

        panel.release();
        let closed = studio(&panel);
        assert!(!closed.open && closed.auto_kern.running.is_none());
        assert_eq!(saved_pairs(&panel), "");
    }

    #[test]
    fn a_font_scan_during_a_run_keeps_its_result() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        crate::testing::add_stand_in_type(&mut panel.app(), 2000., 2000.);
        panel.click(LABEL);
        panel.frame();
        // Laying out the type beside the glyph artboards changes its bounds.
        crate::testing::lay_type_out_again(&mut panel.app());
        finish_jobs(&mut panel, &jobs);
        assert!(saved_pairs(&panel).contains("AV -"), "{}", studio(&panel).error);
    }

    #[test]
    fn a_result_waits_until_a_drag_on_the_canvas_ends() {
        let jobs = Arc::new(ManualJobs::new());
        let mut app = app_with_letters(&jobs);
        app.run("document.setFontSettings", serde_json::json!({"family": "Proof"})).unwrap();
        app.select_tool("selection");
        crate::menus::invoke(&mut app, vectorcraft_engine::font_auto_kern::COMMAND, serde_json::json!({}));
        let mut panel = Panel::new(app, |app, ui| app.ui(ui));
        panel.exact_window(egui::vec2(1200., 640.)).frame();
        panel.frame();
        assert!(studio(&panel).auto_kern.running.is_some());

        let start = canvas_point_beside_create_font(&panel);
        let center = panel.app().canvas_view().unwrap().rect.center();
        panel.frame_with(vec![egui::Event::PointerMoved(start)]);
        panel.press_at_next_frame(start);
        panel.frame_with(vec![egui::Event::PointerMoved(start + egui::vec2((center.x - start.x).signum() * 24., 0.))]);
        finish_jobs(&mut panel, &jobs);
        assert!(crate::canvas::in_gesture(&panel.app(), panel.ctx()));
        assert!(studio(&panel).auto_kern.running.is_some_and(|running| running.result.is_some()));
        assert_eq!(saved_pairs(&panel), "");

        panel.release();
        panel.frame();
        panel.frame();
        assert!(saved_pairs(&panel).contains("AV -"), "{}", studio(&panel).error);
    }

    #[test]
    fn a_result_waits_for_its_drawing() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        panel.frame();
        let font = panel.app().session.active_index().unwrap();
        panel.app().session.add_document(Document::new(300., 300.), None);
        panel.frame();
        finish_jobs(&mut panel, &jobs);
        panel.app().session.set_active(font);
        panel.frame();
        panel.frame();
        assert!(saved_pairs(&panel).contains("AV -"), "{}", studio(&panel).error);
    }

    /// Closing the drawing stops its run, whether the window shows that drawing or another one.
    #[test]
    fn closing_the_drawing_stops_its_run() {
        for shown in [true, false] {
            let jobs = Arc::new(ManualJobs::new());
            let mut panel = kerning_tab(&jobs);
            panel.click(LABEL);
            panel.frame();
            let progress = studio(&panel).auto_kern.running.unwrap().progress;
            let font = panel.app().session.active_index().unwrap();
            panel.app().session.add_document(Document::new(300., 300.), None);
            panel.frame();
            if shown {
                panel.app().session.set_active(font);
                panel.frame();
            }
            assert!(!progress.cancelled(), "another active drawing leaves the run alone");

            assert!(panel.app().session.close_document(font));
            panel.frame();
            assert!(progress.cancelled(), "the closed drawing was shown: {shown}");
            finish_jobs(&mut panel, &jobs);
            assert!(studio(&panel).auto_kern.running.is_none());
            assert_eq!((saved_pairs(&panel), studio(&panel).error), (String::new(), String::new()));
        }
    }

    /// Create Font after the command was chosen in the first of two drawings, with the second one active. The second has the
    /// same letters and font settings, so a run could start on it. → the panel and the tab of the first drawing.
    fn command_before_another_drawing(jobs: &Arc<ManualJobs>) -> (Panel, usize) {
        let mut app = app_with_letters(jobs);
        app.run("document.setFontSettings", serde_json::json!({"family": "Proof"})).unwrap();
        let mut panel = clean_glyph_panel(app);
        crate::menus::invoke(&mut panel.app(), vectorcraft_engine::font_auto_kern::COMMAND, serde_json::json!({}));
        let first = panel.app().session.active_index().unwrap();
        let copy = panel.app().session.active().unwrap().doc.as_ref().clone();
        panel.app().session.add_document(copy, None);
        panel.frame();
        panel.frame();
        assert!(studio(&panel).auto_kern.running.is_none(), "the run is not for the second drawing");
        (panel, first)
    }

    #[test]
    fn a_run_waits_for_the_drawing_the_command_was_chosen_in() {
        let jobs = Arc::new(ManualJobs::new());
        let (mut panel, first) = command_before_another_drawing(&jobs);
        finish_jobs(&mut panel, &jobs);
        assert_eq!(saved_pairs(&panel), "");

        panel.app().session.set_active(first);
        panel.frame();
        assert!(studio(&panel).auto_kern.running.is_some());
        finish_jobs(&mut panel, &jobs);
        assert!(saved_pairs(&panel).contains("AV -"), "{}", studio(&panel).error);
    }

    #[test]
    fn closing_the_window_or_the_drawing_drops_a_run_that_waits() {
        let jobs = Arc::new(ManualJobs::new());
        let (mut panel, first) = command_before_another_drawing(&jobs);
        panel.app().ui.font_studio.as_mut().unwrap().open = false;
        panel.frame();
        panel.app().ui.font_studio.as_mut().unwrap().open = true;
        panel.app().session.set_active(first);
        panel.frame();
        panel.frame();
        assert!(studio(&panel).auto_kern.running.is_none());

        let (mut panel, first) = command_before_another_drawing(&jobs);
        assert!(!panel.app().ui.font_studio_view.auto_kern.is_empty());
        assert!(panel.app().session.close_document(first));
        panel.frame();
        assert!(panel.app().ui.font_studio_view.auto_kern.is_empty());
        assert!(studio(&panel).auto_kern.running.is_none());
    }

    #[test]
    fn a_run_drops_the_pairs_of_a_glyph_that_lost_its_artboard() {
        let jobs = Arc::new(ManualJobs::new());
        let mut panel = kerning_tab(&jobs);
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        panel.app().run("artboard.rename", serde_json::json!({"index": 2, "name": "W"})).unwrap();
        panel.frame();
        panel.click(LABEL);
        finish_jobs(&mut panel, &jobs);
        let pairs = saved_pairs(&panel);
        assert!(pairs.contains("AW -") && !pairs.contains('V'), "{pairs}: {}", studio(&panel).error);
    }

    #[test]
    fn the_command_opens_the_kerning_tab_and_starts_a_run() {
        let jobs = Arc::new(ManualJobs::new());
        let mut app = app_with_letters(&jobs);
        app.run("document.setFontSettings", serde_json::json!({"family": "Proof"})).unwrap();
        let mut panel = clean_glyph_panel(app);
        crate::menus::invoke(&mut panel.app(), vectorcraft_engine::font_auto_kern::COMMAND, serde_json::json!({}));
        panel.frame();
        panel.frame();
        assert!(panel.shows("Spacing and kerning the font"));
        finish_jobs(&mut panel, &jobs);
        assert!(panel.shows("Kerning pairs: 2."));
    }
}
