//! Create Font's Install, Update and Remove Installed Font, and the updates that follow the drawing.
//!
//! The font is built and written to the font store on another thread, one job at a time. An update that nobody asked
//! for waits until the edits settle, and a newer edit cancels it before it writes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _};
use vectorcraft_engine::font_export::Style;
use vectorcraft_engine::font_install::{Build, Cancel, Installed, OwnFonts, format_of, lists_are_behind};

use super::{Message, Studio};
use crate::VectorcraftApp;
use crate::font_downloads::Caller;

/// The seconds without a change before the installed font is updated.
const DELAY: f64 = 1.;

/// Said when the updates that follow the drawing would replace a build that this drawing is not known to have installed.
const NOT_THIS_DRAWING: &str = tl_later!("Another drawing or app may have installed this font. To replace it with this drawing, click Update first.");

/// What the user asked for in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    /// Install the font, or update the installed one.
    Install,
    /// Remove the installed font.
    Remove,
    /// Turn the updates that follow the drawing on or off.
    Keep(bool),
}

/// What the controls show.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shown {
    installed: bool,
    keep: bool,
    /// An install or removal that was asked for has not ended.
    busy: bool,
}

/// Whether the font of these settings is installed, as last read from the store.
#[derive(Clone, Debug, PartialEq)]
struct Known {
    family: String,
    style: Style,
    generation: u64,
    /// The font scans before the read: another app's change of the store starts one.
    scans: u64,
    installed: bool,
}

/// A job that has not reported.
#[derive(Clone, Debug)]
struct Running {
    /// The identity of the job; true once it is canceled.
    ticket: Arc<AtomicBool>,
    /// The job follows an edit. Only such a job is canceled.
    automatic: bool,
}

/// The font that the updates that follow the drawing replace. Settings of another family or style are not installed over
/// it, nor over the font another drawing installed.
#[derive(Clone, Debug)]
struct Keep {
    /// Who turned the updates on.
    caller: Caller,
    family: String,
    style: Style,
}

/// A build this drawing installed.
#[derive(Clone, Debug)]
struct Recorded {
    /// The [`Build::fingerprint`].
    build: String,
    /// The [`Install::records`] when it was recorded, which tells it from an earlier record of the same build.
    number: u64,
}

/// The installed font of one drawing.
#[derive(Clone, Debug, Default)]
pub(super) struct Install {
    /// `None` while the updates that follow the drawing are off.
    keep: Option<Keep>,
    known: Option<Known>,
    /// What this drawing installed last under each family name and style: an update that nobody asked for leaves any
    /// other build alone.
    last: HashMap<(String, Style), Recorded>,
    /// How many builds were recorded in `last`.
    records: u64,
    running: Option<Running>,
    /// The color settings and the state of the color profiles at the last look: color layers are built in them.
    colors: Option<(vectorcraft_color::cms::ColorSettings, u64)>,
    /// The drawing or the settings changed since the last build read them.
    changed: bool,
    /// When the next update starts, on the clock of egui's input.
    due: Option<f64>,
    /// The drawing's revision after the fonts were scanned for a job of this drawing: that change is no edit.
    scanned: Option<u64>,
    /// What the last job that was asked for did, in English.
    pub(super) done: Option<&'static str>,
    /// Why the last job failed, in English.
    pub(super) error: Option<String>,
}

impl Install {
    /// The drawing or the font settings changed: an update that has not written yet is out of date.
    pub(super) fn changed(&mut self) {
        self.changed = true;
        self.due = None;
        self.done = None;
        self.error = None;
        self.cancel_update();
    }

    /// The drawing has another `revision`.
    pub(super) fn drawing_changed(&mut self, revision: u64) {
        if self.scanned.take() != Some(revision) {
            self.changed();
        }
    }

    /// Cancels an update that follows the drawing, which starts again when the window shows the drawing. A font that
    /// the user asked to install is still installed.
    pub(super) fn cancel_update(&mut self) {
        if let Some(running) = self.running.as_ref().filter(|running| running.automatic) {
            running.ticket.store(true, Ordering::Release);
            self.changed = true;
        }
    }

    /// Stops the updates while the window is closed. The store is read again when the window opens.
    pub(super) fn window_closed(&mut self) {
        self.cancel_update();
        self.known = None;
    }

    /// The store has `build` as this drawing's `font`.
    fn record(&mut self, font: (String, Style), build: String) {
        self.records += 1;
        self.last.insert(font, Recorded { build, number: self.records });
    }

    /// Who turned the updates of `style` of `family` on.
    fn kept(&self, family: &str, style: Style) -> Option<Caller> {
        self.keep.as_ref().filter(|keep| keep.family == family.trim() && keep.style == style).map(|keep| keep.caller)
    }

    /// An install or removal that was asked for has not ended.
    fn busy(&self) -> bool {
        self.running.as_ref().is_some_and(|running| !running.automatic)
    }

    fn installed(&mut self, fonts: &OwnFonts, family: &str, style: Style) -> bool {
        let (family, generation) = (family.trim(), fonts.generation());
        let scans = vectorcraft_text::FontDb::global().catalog().completed_scans();
        let current = |known: &&Known| known.family == family && known.style == style && (known.generation, known.scans) == (generation, scans);
        if let Some(known) = self.known.as_ref().filter(current) {
            return known.installed;
        }
        let installed = !family.is_empty() && fonts.installed(family, style);
        self.known = Some(Known { family: family.to_owned(), style, generation, scans, installed });
        installed
    }
}

fn own_fonts(app: &VectorcraftApp) -> Option<Arc<OwnFonts>> {
    app.session.own_fonts.clone().filter(|fonts| fonts.available())
}

/// [`Install::window_closed`] for the drawing of the closed window.
pub(super) fn window_closed(app: &mut VectorcraftApp) {
    if let Some(studio) = app.ui.font_studio.as_mut() {
        studio.install.window_closed();
    }
}

/// What the controls show for `studio`; `None` hides them, without a drawing or a font store.
pub(super) fn shown(studio: &mut Studio, app: &VectorcraftApp) -> Option<Shown> {
    studio.uid?;
    let fonts = own_fonts(app)?;
    let installed = studio.install.installed(&fonts, &studio.family, studio.features.style);
    let keep = studio.install.kept(&studio.family, studio.features.style).is_some();
    Some(Shown { installed, keep, busy: studio.install.busy() })
}

/// The controls beside Export. → what the user asked for.
pub(super) fn controls(ui: &mut egui::Ui, shown: Shown, lang: crate::i18n::Lang) -> Option<Asked> {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut asked = None;
    let (label, tooltip) = if shown.installed {
        (tr("Update"), tr("Replace the installed font with the drawing as it is now."))
    } else {
        (tr("Install"), tr("Install the font for this app and the other apps that share its fonts."))
    };
    if Button::new(label).tooltip(tooltip).enabled(!shown.busy).show(ui).clicked() {
        asked = Some(Asked::Install);
    }
    if shown.installed {
        let keep = Checkbox::new(Bind::given(shown.keep))
            .label(tr("Keep installed font up to date"))
            .tooltip(tr("Update the installed font after each edit while Create Font is open."));
        if let Some(on) = keep.show(ui).value().copied() {
            asked = Some(Asked::Keep(on));
        }
        if Button::new(tr("Remove Installed Font")).enabled(!shown.busy).show(ui).clicked() {
            asked = Some(Asked::Remove);
        }
    }
    asked
}

/// Takes what the user `asked` for and starts the next job: an install or removal at once, and an update [`DELAY`]
/// after the last change.
pub(super) fn update(studio: &mut Studio, app: &mut VectorcraftApp, ctx: &egui::Context, asked: Option<(Asked, Caller)>) {
    let Some(fonts) = own_fonts(app) else { return };
    if let Some((asked, caller)) = asked {
        if caller == Caller::Agent && app.automation_roots.is_some() && asked != Asked::Keep(false) {
            studio.install.error =
                Some(tl_later!("The font store is outside the automation roots, so an agent can't change the fonts in it.").into());
            studio.show_message = Some(Message::Installed);
            return;
        }
        if studio.install.busy() && matches!(asked, Asked::Install | Asked::Remove) {
            return;
        }
        studio.install.done = None;
        studio.install.error = None;
        studio.install.cancel_update();
        ctx.request_repaint();
        match asked {
            Asked::Install | Asked::Remove => {
                if asked == Asked::Remove {
                    studio.install.keep = None;
                }
                // The edit the active tool still computes belongs to the drawing, as for an export.
                app.wait_for_tool_edit(vectorcraft_engine::font_install::INSTALL);
                start(studio, app, fonts, asked, caller, false);
                return;
            }
            Asked::Keep(on) => {
                let font = studio.font();
                // An install that still runs settles whose font it is.
                if on && !studio.install.busy() && !studio.install.last.contains_key(&font) {
                    studio.install.keep = None;
                    studio.install.error = Some(NOT_THIS_DRAWING.into());
                    studio.show_message = Some(Message::Installed);
                    return;
                }
                let (family, style) = font;
                studio.install.keep = on.then_some(Keep { caller, family, style });
                studio.install.changed = true;
                studio.install.due = None;
            }
        }
    }
    // Color layers are built in the color settings.
    let colors = Some((vectorcraft_color::cms::working_settings(), vectorcraft_color::cms::profiles_generation()));
    if studio.install.colors != colors {
        let first = std::mem::replace(&mut studio.install.colors, colors).is_none();
        if !first {
            studio.install.changed();
        }
    }
    let Some(caller) = studio.install.kept(&studio.family, studio.features.style) else {
        // Another family or style is another font.
        studio.install.keep = None;
        return;
    };
    if !studio.install.installed(&fonts, &studio.family, studio.features.style) {
        // Removed by a command or from another drawing.
        studio.install.keep = None;
        return;
    }
    // Without worker threads an update would stop the window.
    if studio.install.running.is_some() || !studio.install.changed || app.jobs().runs_inline() {
        return;
    }
    // A dialog's preview may still be canceled.
    let previewing = app.session.active().is_some_and(|state| state.interaction.is_some());
    if previewing || app.session.tool_editing() || crate::canvas::in_gesture(app, ctx) {
        studio.install.due = None;
        ctx.request_repaint_after_secs(DELAY as f32);
        return;
    }
    let now = ctx.input(|input| input.time);
    let due = *studio.install.due.get_or_insert(now + DELAY);
    if now < due {
        ctx.request_repaint_after_secs((due - now) as f32);
        return;
    }
    start(studio, app, fonts, Asked::Install, caller, true);
    ctx.request_repaint();
}

/// Starts the `job`, an install or a removal, for the active drawing. Quit waits for one that the user asked for.
fn start(studio: &mut Studio, app: &mut VectorcraftApp, fonts: Arc<OwnFonts>, job: Asked, caller: Caller, automatic: bool) {
    let Some(state) = app.session.active().filter(|state| studio.uid == Some(state.uid)) else { return };
    // Not what a dialog previews: the preview may still be canceled.
    let (uid, doc) = (state.uid, state.history_document().clone());
    // Type in the drawing keeps the fonts next to its file until the build is done, also when the drawing closes.
    let document_fonts = state.document_fonts();
    let updated = studio.install.installed(&fonts, &studio.family, studio.features.style);
    let ticket = Arc::new(AtomicBool::new(false));
    let font = studio.font();
    let last = studio.install.last.get(&font).cloned();
    let (generation, store) = (fonts.generation(), fonts.clone());
    let recorded = last.as_ref().map(|last| last.number);
    let report = Report { uid, ticket: Arc::downgrade(&ticket), automatic, font, recorded, updated, generation, fonts: store };
    studio.install.due = None;
    studio.install.running = Some(Running { ticket, automatic });
    if job == Asked::Install {
        studio.install.changed = false;
    }
    let colors = vectorcraft_color::cms::active();
    let mut settings = studio.font_settings();
    let lost = report.clone();
    let lost = Box::new(move |app: &mut VectorcraftApp| {
        lost.finish(app, Err(tl_later!("The font could not be installed or removed.").into()), None);
    });
    // Quit Without Waiting stops the job until it writes the font store.
    let stop = Cancel::with_commit_notification(|| {});
    let quits = stop.clone();
    let work = move || -> crate::background::Lookup {
        let _document_fonts = document_fonts;
        // The fingerprint of the build, once the store has it.
        let mut stored = None;
        let result = if job == Asked::Remove {
            match fonts.remove_with_cancel(caller, &settings.family, settings.features.style, &stop) {
                Ok(true) => Ok(Done::Removed),
                // The app quits without waiting, and nothing shows a result any more.
                Ok(false) => return Box::new(|_: &mut VectorcraftApp| {}),
                Err(error) => Err(error),
            }
        } else {
            let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
            let built = vectorcraft_color::cms::with_active(colors, || settings.build_font(&doc));
            built.and_then(|build| {
                let canceled = || report.canceled();
                let installed = match (automatic, &last) {
                    (false, _) => fonts.install_with_cancel(caller, &build, &stop),
                    (true, Some(last)) => fonts.update(caller, &build, &last.build, &canceled),
                    (true, None) => Ok(Installed::Gone),
                };
                let in_store = match &installed {
                    Ok(installed) => matches!(installed, Installed::Changed | Installed::Unchanged),
                    // The copies for other programs can fail after the store has the font.
                    Err(_) => fonts.holds(&build),
                };
                if in_store {
                    stored = build.fingerprint();
                }
                let installed = installed?;
                let lists_behind = !automatic && installed == Installed::Unchanged && lists_are_behind(&build);
                let copies_behind = caller == Caller::Agent && fonts.copies_are_behind(&settings.family);
                Ok(Done::Installed { installed, lists_behind, copies_behind })
            })
        };
        if !automatic && matches!(result, Ok(Done::Installed { installed: Installed::Canceled, .. })) {
            // As for a removal that was stopped.
            return Box::new(|_: &mut VectorcraftApp| {});
        }
        Box::new(move |app: &mut VectorcraftApp| report.finish(app, result, stored))
    };
    if automatic {
        crate::background::look_up(app, "vectorcraft-font-install", lost, work);
    } else {
        crate::background::look_up_to_the_end(app, "vectorcraft-font-install", lost, quits, work);
    }
}

/// What a job did.
enum Done {
    Installed {
        installed: Installed,
        /// The font is in the store, and the font lists may lack it ([`lists_are_behind`]).
        lists_behind: bool,
        /// Other programs still have an earlier copy, which only the person's own click updates.
        copies_behind: bool,
    },
    Removed,
}

/// The way back of a job.
#[derive(Clone)]
struct Report {
    uid: u64,
    /// The identity of the job. It is gone once the drawing is closed.
    ticket: Weak<AtomicBool>,
    automatic: bool,
    /// The family name and style of the job.
    font: (String, Style),
    /// The [`Recorded::number`] of the font's [`Install::last`] before the job.
    recorded: Option<u64>,
    /// The font was installed before the job.
    updated: bool,
    /// The store's generation before the job.
    generation: u64,
    fonts: Arc<OwnFonts>,
}

impl Report {
    fn canceled(&self) -> bool {
        self.automatic && self.ticket.upgrade().is_none_or(|canceled| canceled.load(Ordering::Acquire))
    }

    /// Takes up the changed fonts, and shows what the job did in its drawing's window, or in the status bar when the
    /// window is closed or shows another drawing. `stored` is the fingerprint of the build when the store has it.
    fn finish(self, app: &mut VectorcraftApp, result: Result<Done, String>, stored: Option<String>) {
        let revision = |app: &VectorcraftApp| app.session.documents().iter().find(|doc| doc.uid == self.uid).map(|doc| doc.revision);
        let before = revision(app);
        // An error can still have changed the store, when only the copy for other programs failed.
        if matches!(result, Ok(Done::Installed { lists_behind: true, .. })) || self.fonts.generation() != self.generation {
            let journaled = app.session.journal.len();
            app.fonts_changed.store(true, Ordering::Release);
            app.follow_fonts();
            // A recorded action holds no font install, so it holds no scan for one either.
            app.session.take_back_journaled(journaled, "text.rescanFonts");
        }
        let after = revision(app);
        let canceled = self.canceled();
        let gone = matches!(result, Ok(Done::Installed { installed: Installed::Gone, .. }));
        let mut notable = !self.automatic;
        let message = match result {
            Err(error) => Err(error),
            Ok(Done::Removed) => Ok(tl_later!("The installed font was removed.")),
            Ok(Done::Installed { copies_behind: true, .. }) => {
                notable = true;
                Ok(vectorcraft_engine::font_install::COPIES_BEHIND)
            }
            Ok(Done::Installed { installed: Installed::Unchanged, .. }) => Ok(tl_later!("The installed font is already up to date.")),
            Ok(Done::Installed { .. }) if self.updated => Ok(tl_later!("The installed font was updated.")),
            Ok(Done::Installed { .. }) => Ok(tl_later!("The font was installed.")),
        };
        let uid = Some(self.uid);
        let shown = app.ui.font_studio.as_ref().is_some_and(|studio| studio.open && studio.uid == uid);
        if !self.automatic && !shown {
            app.status(message.as_ref().map_or_else(|error| error.replace('\n', " "), |done| (*done).to_owned()));
        }
        let studio = app.ui.font_studio.as_mut().filter(|studio| studio.uid == uid).or_else(|| app.ui.font_drafts.get_mut(&self.uid));
        let running = |running: &mut Running| Weak::ptr_eq(&Arc::downgrade(&running.ticket), &self.ticket);
        let Some(studio) = studio else { return };
        let current = studio.install.running.take_if(running).is_some();
        // A click on Update can take over from an update that still writes. A build recorded since is newer, also when it
        // is the same build as the one before the job.
        if let Some(stored) = stored
            && (current || studio.install.last.get(&self.font).map(|last| last.number) == self.recorded)
        {
            studio.install.record(self.font.clone(), stored);
        }
        if !current {
            return;
        }
        if before == Some(studio.revision) && after != before {
            studio.install.scanned = after;
        }
        // Another process may have changed the store as well.
        studio.install.known = None;
        // An install that failed leaves the font as another drawing's or app's, and its error says why.
        let unknown = !self.automatic && !studio.install.last.contains_key(&self.font);
        let kept = studio.install.kept(&self.font.0, self.font.1).is_some();
        if kept && (gone || unknown) {
            studio.install.keep = None;
        }
        if canceled && !(gone && kept) {
            return;
        }
        if gone {
            // The font of another drawing or app is still there. A removed one needs no message: the button reads Install.
            if kept && studio.install.installed(&self.fonts, &self.font.0, self.font.1) {
                studio.install.error = Some(NOT_THIS_DRAWING.into());
                studio.show_message = Some(Message::Installed);
            }
            return;
        }
        // A failed update that nobody asked for leaves the view on the edit.
        if notable {
            studio.show_message = Some(Message::Installed);
        }
        match message {
            Ok(done) if notable => studio.install.done = Some(done),
            Ok(_) => {}
            Err(error) => studio.install.error = Some(error),
        }
    }
}

impl Studio {
    /// The family name and style of these settings.
    fn font(&self) -> (String, Style) {
        (self.family.trim().to_owned(), self.features.style)
    }

    /// The font of these settings in `doc`, built and checked as an export is.
    fn build_font(&mut self, doc: &vectorcraft_doc::Document) -> Result<Build, String> {
        let bearings = self.features.true_type_bearings;
        let letters = self.compile_letters(doc, format_of(bearings))?;
        Build::new(&letters, &self.family, &self.pairs, self.features.style, bearings)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::{Sender, channel};
    use std::thread::JoinHandle;

    use vectorcraft_engine::font_export::Style;
    use vectorcraft_engine::font_install::{Build, Installed, OwnFonts};

    use super::super::tests::{settle_preview as settle, studio_with_a_clean_glyph};
    use super::{Asked, Caller, Studio};
    use crate::tests::panel_harness::Panel;

    const KEEP: &str = "Keep installed font up to date";
    const REMOVE: &str = "Remove Installed Font";

    /// Create Font with a drawing of the letter A named "Proof", and a font store in a temporary folder.
    fn window() -> (Panel, Arc<OwnFonts>, vectorcraft_testkit::TempDir) {
        let dir = vectorcraft_testkit::TempDir::new("create-font-install");
        let fonts = Arc::new(OwnFonts::in_dir(dir.to_path_buf()));
        let mut panel = studio_with_a_clean_glyph();
        panel.app().session.own_fonts = Some(fonts.clone());
        settle(&mut panel);
        (panel, fonts, dir)
    }

    /// Clicks `name` and waits for the job it starts.
    fn click(panel: &mut Panel, name: &str) {
        panel.click(name);
        panel.frame();
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        panel.frame();
    }

    fn edit(panel: &mut Panel, edit: impl FnOnce(&mut Studio)) {
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            edit(studio);
            studio.drop_preview();
        }
        panel.frame();
    }

    /// The font as the window has it now.
    fn build(panel: &Panel) -> Build {
        let app = panel.app();
        let mut settings = app.ui.font_studio.as_ref().unwrap().font_settings();
        settings.build_font(&app.session.active().unwrap().doc).unwrap()
    }

    /// Whether the installed font is the one the window has now.
    fn up_to_date(panel: &Panel, fonts: &OwnFonts) -> bool {
        fonts.install(Caller::User, &build(panel), &|| false) == Ok(Installed::Unchanged)
    }

    /// Lets the update that follows an edit start, without waiting for it.
    fn wait_for_the_update(panel: &mut Panel) {
        for _ in 0..3 {
            panel.advance(1.);
            panel.frame();
        }
    }

    fn updating(panel: &Panel) -> bool {
        panel.app().ui.font_studio.as_ref().is_some_and(|studio| studio.install.running.is_some())
    }

    /// Takes the store's turn until the sender sends: a job that starts now waits before it writes.
    fn hold(fonts: &Arc<OwnFonts>, build: Build) -> (Sender<()>, JoinHandle<()>) {
        let (release, released) = channel::<()>();
        let (started, start) = channel();
        let fonts = fonts.clone();
        let thread = std::thread::spawn(move || {
            let held = fonts.install(Caller::User, &build, &|| {
                started.send(()).unwrap();
                released.recv().unwrap();
                true
            });
            assert_eq!(held, Ok(Installed::Canceled));
        });
        start.recv().unwrap();
        (release, thread)
    }

    fn let_go((release, thread): (Sender<()>, JoinHandle<()>)) {
        release.send(()).unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn install_becomes_update_and_the_font_can_be_removed() {
        let (mut panel, fonts, _dir) = window();
        assert!(panel.shows("Install") && !panel.shows("Update") && !panel.shows(KEEP) && !panel.shows(REMOVE));

        click(&mut panel, "Install");
        assert!(fonts.installed("Proof", Style::Regular));
        assert!(panel.shows("Update") && !panel.shows("Install") && panel.shows(REMOVE));
        assert!(panel.shows("The font was installed."));

        edit(&mut panel, |studio| studio.baseline = Some(700));
        assert!(!panel.shows("The font was installed."), "the notice is about the font before the change");
        click(&mut panel, "Update");
        assert!(panel.shows("The installed font was updated."));
        assert!(up_to_date(&panel, &fonts));

        click(&mut panel, REMOVE);
        assert!(!fonts.installed("Proof", Style::Regular));
        assert!(panel.shows("Install") && !panel.shows(REMOVE));
    }

    #[test]
    fn a_session_without_a_store_offers_no_install() {
        let mut panel = studio_with_a_clean_glyph();
        settle(&mut panel);
        assert!(panel.shows("Export") && !panel.shows("Install"));
    }

    #[test]
    fn a_change_updates_the_installed_font_only_while_the_checkbox_is_on() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        let installed = fonts.generation();
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed, "the checkbox starts off");

        panel.click(KEEP);
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 1);

        // Two changes in a row are one update.
        edit(&mut panel, |studio| studio.baseline = Some(710));
        edit(&mut panel, |studio| studio.baseline = Some(720));
        assert!(!updating(&panel), "an update waits for the changes to end");
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 2);
        // Taking up the updated font starts no other update.
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 2);
        assert!(up_to_date(&panel, &fonts));
    }

    #[test]
    fn a_newer_change_cancels_the_running_update() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = hold(&fonts, build(&panel));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        wait_for_the_update(&mut panel);
        assert!(updating(&panel));
        edit(&mut panel, |studio| studio.baseline = Some(650));
        let_go(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed, "the older build is not written");
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 1);
        assert!(up_to_date(&panel, &fonts));
    }

    #[test]
    fn closing_the_document_cancels_an_update_and_keeps_an_install() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = hold(&fonts, build(&panel));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        wait_for_the_update(&mut panel);
        assert!(updating(&panel));
        assert!(panel.app().session.close_document(0));
        panel.frame();
        let_go(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed);
        assert!(fonts.installed("Proof", Style::Regular), "the installed font stays");

        let (mut panel, fonts, _dir) = window();
        let held = hold(&fonts, build(&panel));
        panel.click("Install");
        panel.frame();
        assert!(!panel.enabled("Install"), "one install at a time");
        assert!(panel.app().session.close_document(0));
        panel.frame();
        let_go(held);
        // As before the app quits.
        crate::background::wait_before_quit(&mut panel.app());
        assert!(fonts.installed("Proof", Style::Regular));
        assert_eq!(panel.app().ui.status, "The font was installed.");
    }

    /// Quit Without Waiting stops a job that has not begun to write, and the store stays as it is.
    #[test]
    fn quit_without_waiting_stops_a_job_before_it_writes() {
        for name in ["Install", REMOVE] {
            let (mut panel, fonts, _dir) = window();
            if name == REMOVE {
                click(&mut panel, "Install");
            }
            let store = || (fonts.generation(), fonts.installed("Proof", Style::Regular));
            let before = store();
            let held = hold(&fonts, build(&panel));
            panel.click(name);
            panel.frame();
            assert!(updating(&panel), "{name}");
            crate::background::wait_awaited_within(&mut panel.app(), std::time::Duration::ZERO);
            let_go(held);
            crate::background::wait_lookups(&mut panel.app());
            assert_eq!(store(), before, "{name}");
        }
    }

    /// Two drawings hold two styles of a family, and the updates of one leave the other's font.
    #[test]
    fn another_style_or_family_is_not_updated() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        edit(&mut panel, |studio| studio.features.style = Style::Bold);
        click(&mut panel, "Install");
        edit(&mut panel, |studio| studio.features.style = Style::Regular);
        panel.click(KEEP);
        settle(&mut panel);
        let installed = fonts.generation();
        edit(&mut panel, |studio| {
            studio.features.style = Style::Bold;
            studio.baseline = Some(700);
        });
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed);
    }

    /// Another drawing with the same family and style installed its font since.
    #[test]
    fn an_update_leaves_another_drawings_build() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        edit(&mut panel, |studio| studio.baseline = Some(600));
        let other = build(&panel);
        assert_eq!(fonts.install(Caller::User, &other, &|| false), Ok(Installed::Changed));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert_eq!(fonts.install(Caller::User, &other, &|| false), Ok(Installed::Unchanged), "the other build is still installed");
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());
        assert!(panel.shows(super::NOT_THIS_DRAWING));

        // The checkbox alone does not take the other font over, and Update does.
        panel.click(KEEP);
        settle(&mut panel);
        assert_eq!(fonts.install(Caller::User, &other, &|| false), Ok(Installed::Unchanged), "the other build is still installed");
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());
        click(&mut panel, "Update");
        panel.click(KEEP);
        settle(&mut panel);
        assert!(up_to_date(&panel, &fonts));
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_some());
    }

    /// The window has installed nothing yet, as after the drawing opens: the installed font can be another drawing's.
    #[test]
    fn the_updates_of_a_font_installed_elsewhere_start_after_update() {
        let (mut panel, fonts, _dir) = window();
        let other = build(&panel);
        assert_eq!(fonts.install(Caller::User, &other, &|| false), Ok(Installed::Changed));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        panel.click(KEEP);
        assert!(panel.shows(super::NOT_THIS_DRAWING));
        settle(&mut panel);
        assert_eq!(fonts.install(Caller::User, &other, &|| false), Ok(Installed::Unchanged), "the other build is still installed");
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());

        // The checkbox can be checked while Update still runs.
        let held = hold(&fonts, build(&panel));
        panel.click("Update");
        panel.click(KEEP);
        assert!(!panel.shows(super::NOT_THIS_DRAWING));
        let_go(held);
        settle(&mut panel);
        assert!(up_to_date(&panel, &fonts));
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_some());
    }

    /// Another app removes the font, and the fonts are scanned as the watch of the font folders asks.
    #[test]
    fn a_font_removed_by_another_app_leaves_the_controls() {
        let (mut panel, _fonts, dir) = window();
        click(&mut panel, "Install");
        assert!(panel.shows("Update") && panel.shows(REMOVE));
        OwnFonts::in_dir(dir.to_path_buf()).remove(Caller::User, "Proof", Style::Regular).unwrap();
        panel.app().run("text.rescanFonts", serde_json::json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.shows("Install") && !panel.shows("Update") && !panel.shows(REMOVE));
    }

    /// Another app installed the same build after the last font scan, so the install writes nothing.
    #[test]
    fn an_unchanged_font_that_the_lists_lack_is_scanned() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        let mut app = panel.app();
        let uid = app.session.active().unwrap().uid;
        let ticket = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let scans = || vectorcraft_text::FontDb::global().catalog().completed_scans();
        let report = super::Report {
            uid,
            ticket: Arc::downgrade(&ticket),
            automatic: false,
            font: ("Proof".into(), Style::Regular),
            recorded: None,
            updated: true,
            generation: fonts.generation(),
            fonts,
        };
        let before = scans();
        let done = super::Done::Installed { installed: Installed::Unchanged, lists_behind: true, copies_behind: false };
        report.finish(&mut app, Ok(done), None);
        assert!(scans() > before);
    }

    /// Reports of jobs on the font Proof, with the drawing's settings in the state each comment names.
    #[test]
    fn a_report_settles_the_updates_of_its_own_font_only() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        let mut app = panel.app();
        let uid = app.session.active().unwrap().uid;
        let font = ("Proof".to_owned(), Style::Regular);
        let old = app.ui.font_studio.as_ref().unwrap().install.last[&font].clone();
        let before = Some(old.number);
        let ticket = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let report = |automatic, recorded: Option<u64>| super::Report {
            uid,
            ticket: Arc::downgrade(&ticket),
            automatic,
            font: font.clone(),
            recorded,
            updated: true,
            generation: fonts.generation(),
            fonts: fonts.clone(),
        };
        let done = |installed| Ok(super::Done::Installed { installed, lists_behind: false, copies_behind: false });
        let keep = |family: &str| Some(super::Keep { caller: Caller::User, family: family.into(), style: Style::Regular });
        let running = |automatic| Some(super::Running { ticket: ticket.clone(), automatic });

        // A click on Update took over from an update that then wrote the font: its build is this drawing's.
        report(true, before).finish(&mut app, done(Installed::Changed), Some("written".into()));
        assert_eq!(app.ui.font_studio.as_ref().unwrap().install.last[&font].build, "written");
        // A build recorded since stays.
        report(true, before).finish(&mut app, done(Installed::Changed), Some("older".into()));
        assert_eq!(app.ui.font_studio.as_ref().unwrap().install.last[&font].build, "written");
        // So does the build from before the update, when a click on Update installed it again since.
        app.ui.font_studio.as_mut().unwrap().install.running = running(false);
        report(false, None).finish(&mut app, done(Installed::Changed), Some(old.build.clone()));
        report(true, before).finish(&mut app, done(Installed::Changed), Some("older".into()));
        assert_eq!(app.ui.font_studio.as_ref().unwrap().install.last[&font].build, old.build);

        // A canceled update that found another build turns the updates off and says so.
        ticket.store(true, super::Ordering::Release);
        let install = &mut app.ui.font_studio.as_mut().unwrap().install;
        (install.keep, install.running, install.error) = (keep("Proof"), running(true), None);
        report(true, before).finish(&mut app, done(Installed::Gone), None);
        let install = &mut app.ui.font_studio.as_mut().unwrap().install;
        assert!(install.keep.is_none());
        assert_eq!(install.error.as_deref(), Some(super::NOT_THIS_DRAWING));

        // The updates of another family stay on.
        (install.keep, install.running, install.error) = (keep("Another"), running(true), None);
        report(true, before).finish(&mut app, done(Installed::Gone), None);
        let install = &mut app.ui.font_studio.as_mut().unwrap().install;
        assert!(install.keep.is_some() && install.error.is_none());

        // The checkbox was checked while an Update ran that then failed: no update follows to replace the reason.
        ticket.store(false, super::Ordering::Release);
        install.last.clear();
        (install.keep, install.running) = (keep("Proof"), running(false));
        report(false, None).finish(&mut app, Err("The store is busy.".into()), None);
        let install = &app.ui.font_studio.as_ref().unwrap().install;
        assert!(install.keep.is_none());
        assert_eq!(install.error.as_deref(), Some("The store is busy."));
    }

    /// The frame that closes the window cancels an update that has not written yet.
    #[test]
    fn closing_the_window_cancels_an_update_at_once() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = hold(&fonts, build(&panel));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        wait_for_the_update(&mut panel);
        assert!(updating(&panel));
        let close = panel.rect("Close").center();
        panel.hover("Close");
        panel.click_at_next_frame(close);
        let open = |panel: &Panel| panel.app().ui.font_studio.as_ref().unwrap().open;
        for _ in 0..3 {
            if open(&panel) {
                panel.frame();
            }
        }
        assert!(!open(&panel));
        let canceled =
            panel.app().ui.font_studio.as_ref().unwrap().install.running.as_ref().map(|running| running.ticket.load(super::Ordering::Acquire));
        assert_eq!(canceled, Some(true), "no later frame is needed");
        let_go(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed);
    }

    /// So does the frame that shows another drawing, and the update starts again when the first one is shown.
    #[test]
    fn showing_another_drawing_cancels_an_update() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = hold(&fonts, build(&panel));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        wait_for_the_update(&mut panel);
        assert!(updating(&panel));
        let uid = panel.app().session.active().unwrap().uid;
        panel.app().session.add_document(vectorcraft_doc::Document::new(300., 500.), None);
        for _ in 0..2 {
            if !panel.app().ui.font_drafts.contains_key(&uid) {
                panel.frame();
            }
        }
        let canceled = panel.app().ui.font_drafts[&uid].install.running.as_ref().map(|running| running.ticket.load(super::Ordering::Acquire));
        assert_eq!(canceled, Some(true));
        let_go(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed);

        assert!(panel.app().session.set_active(0));
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 1);
    }

    /// Where all parts of the window scroll together, what an install did scrolls into view.
    #[test]
    fn the_result_of_an_install_scrolls_into_view_in_a_short_window() {
        let (mut panel, _fonts, _dir) = window();
        panel.exact_window(egui::vec2(800., 260.)).frame();
        settle(&mut panel);
        let in_sight =
            |panel: &Panel, text: &str| panel.painted_runs(text).iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(rect.shrink(0.5)));
        assert!(in_sight(&panel, "Sample"), "the window shows its start");
        {
            let ctx = panel.ctx().clone();
            let mut app = panel.app();
            let mut studio = app.ui.font_studio.take().unwrap();
            super::update(&mut studio, &mut app, &ctx, Some((Asked::Install, Caller::User)));
            app.ui.font_studio = Some(studio);
            crate::background::wait_lookups(&mut app);
        }
        settle(&mut panel);
        settle(&mut panel);
        assert!(in_sight(&panel, "The font was installed."));
    }

    #[test]
    fn an_update_adds_no_step_to_a_recorded_action() {
        let (mut panel, fonts, _dir) = window();
        let journaled = panel.app().session.journal.len();
        click(&mut panel, "Install");
        assert_eq!(fonts.generation(), 1);
        assert_eq!(panel.app().session.journal.len(), journaled);
    }

    /// With Create Font closed, the status bar says why an install failed.
    #[test]
    fn a_failed_install_shows_after_the_window_closes() {
        let (mut panel, fonts, _dir) = window();
        edit(&mut panel, |studio| studio.sequence = "AB".into());
        panel.click("Install");
        panel.frame();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.open = false;
        }
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), 0);
        let error = panel.app().ui.font_studio.as_ref().unwrap().install.error.clone().unwrap();
        assert_eq!(panel.app().ui.status, error.replace('\n', " "));
    }

    /// A font removed outside the window, for one by a command or another app, is not installed again.
    #[test]
    fn an_update_leaves_a_removed_font_out() {
        let (mut panel, fonts, dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        let elsewhere = OwnFonts::in_dir(dir.to_path_buf());
        elsewhere.remove(Caller::User, "Proof", Style::Regular).unwrap();
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert!(!fonts.installed("Proof", Style::Regular));
        assert!(panel.shows("Install") && !panel.shows(KEEP));

        // Installed again, and removed by this process outside the window: the checkbox does not come back checked.
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        fonts.remove(Caller::User, "Proof", Style::Regular).unwrap();
        settle(&mut panel);
        click(&mut panel, "Install");
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());
    }

    #[test]
    fn an_update_waits_for_a_dialogs_preview() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.app().session.begin_interaction("Preview").unwrap();
        panel.click(KEEP);
        edit(&mut panel, |studio| studio.baseline = Some(700));
        let installed = fonts.generation();
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed);
        panel.app().session.cancel_interaction().unwrap();
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 1);
    }

    #[test]
    fn changed_color_settings_update_the_installed_font() {
        use vectorcraft_color::cms;

        let (mut panel, _fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        assert!(!updating(&panel));
        let changed = cms::ColorSettings { bpc: !cms::working_settings().bpc, ..cms::working_settings() };
        cms::with_active(Arc::new(cms::Cms::new(&changed).unwrap()), || wait_for_the_update(&mut panel));
        assert!(updating(&panel));
    }

    #[test]
    fn a_failed_update_keeps_the_installed_font() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        panel.click(KEEP);
        settle(&mut panel);
        let installed = fonts.generation();
        // There is no artboard for the B.
        edit(&mut panel, |studio| studio.sequence = "AB".into());
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed);
        assert!(fonts.installed("Proof", Style::Regular));
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.error.is_some());
        edit(&mut panel, |studio| studio.sequence.clear());
        settle(&mut panel);
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.error.is_none());
        assert!(up_to_date(&panel, &fonts));
    }

    #[test]
    fn the_name_of_another_font_is_refused() {
        let (mut panel, fonts, _dir) = window();
        edit(&mut panel, |studio| studio.family = "Source Sans 3".into());
        click(&mut panel, "Install");
        assert!(!fonts.installed("Source Sans 3", Style::Regular));
        let error = panel.app().ui.font_studio.as_ref().unwrap().install.error.clone().unwrap();
        assert!(error.starts_with("Another installed font uses this family name."), "{error}");
    }

    /// An agent held to automation roots can't write into the store through the window.
    #[test]
    fn an_agent_with_automation_roots_installs_nothing() {
        let (panel, fonts, _dir) = window();
        let ctx = panel.ctx().clone();
        let mut app = panel.app();
        app.automation_roots = Some(vectorcraft_engine::file_access::AutomationRoots::none());
        let mut studio = app.ui.font_studio.take().unwrap();
        super::update(&mut studio, &mut app, &ctx, Some((Asked::Install, Caller::Agent)));
        assert!(!app.background.looking_up() && studio.install.error.is_some());
        super::update(&mut studio, &mut app, &ctx, Some((Asked::Install, Caller::User)));
        app.ui.font_studio = Some(studio);
        crate::background::wait_lookups(&mut app);
        assert!(fonts.installed("Proof", Style::Regular));
    }
}
