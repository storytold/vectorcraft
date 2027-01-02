//! Create Font's install status, its Install, Update and Remove, and the updates that follow the drawing.
//!
//! The font is built and written to the font store on another thread, one job at a time. An update that nobody asked
//! for waits until the edits settle, and a newer edit cancels it before it writes. Without such updates, the same wait
//! ends in a comparison of the drawing with the installed font.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use craft::behavior::IconId;
use craft::theme::variant::{Tone, Variant};
use craft::ui::buttons::Button;
use craft::ui::contract::{Politeness, Props as _, Show as _, ShowContainer as _, announce};
use craft::ui::display::{Divider, Icon, Shade, Spinner, Text};
use craft::ui::layout_components::Row;
use craft::ui::menu::MenuItem;
use craft::ui::primitives::IconSpec;
use vectorcraft_doc::Document;
use vectorcraft_engine::font_export::{Style, glyph_artboards};
use vectorcraft_engine::font_install::{Build, Cancel, Compared, Installed, Over, OwnFonts, format_of, lists_are_behind};

use super::{Message, Studio};
use crate::VectorcraftApp;
use crate::font_downloads::Caller;
use crate::i18n::{Lang, fmt, tr};

/// The seconds without a change before the installed font is updated or compared.
const DELAY: f64 = 1.;

/// The seconds that Remove shows before a click on it counts. It can take the place of Update when a comparison ends, just
/// before a click that was meant for Update.
const SETTLE: f64 = 0.4;

/// The most documents the question about a removal names.
const MAX_NAMED: usize = 10;

/// Said when the updates that follow the drawing would replace a build that this drawing is not known to have installed.
const NOT_THIS_DRAWING: &str = tl_later!("Another drawing or app may have installed this font. To replace it with this drawing, click Update first.");

/// Said in the window and in the status bar, by its message row in both.
const REMOVED: &str = "The installed font was removed.";

/// What the user asked for in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    /// Install the font, or update the installed one.
    Install,
    /// Stop the install that runs, unless it writes the font already.
    Cancel,
    /// Remove the installed font.
    Remove,
    /// Turn the updates that follow the drawing on or off.
    Keep(bool),
}

/// What a job on another thread does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Install,
    Remove,
    /// Whether the installed font is the drawing as it is now. It writes nothing.
    Compare,
}

/// What a job that was asked for does until it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Installing,
    Updating,
    Removing,
    Canceling,
}

/// The installed font, as the status line says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Missing,
    /// Removed in this window, with no change since.
    Removed,
    Working(Work),
    /// Installed, and not compared with the drawing yet.
    Installed,
    UpToDate,
    Changed,
    /// Up to date in this app, while other programs still have an earlier copy.
    CopiesBehind,
    /// The updates that follow the drawing leave the font of another drawing or app alone ([`NOT_THIS_DRAWING`]).
    NotThisDrawing,
    /// The last thing that was asked for failed.
    Failed,
}

/// The installed font against the drawing, as far as it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fresh {
    #[default]
    Unknown,
    Same,
    Different,
}

/// Why a job failed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Failed {
    /// The cause, in English.
    pub(super) error: String,
    /// What Try Again asks for.
    again: Asked,
    /// The cause is in the drawing or its font settings, so a change of the store does not take it away.
    drawing: bool,
    /// The glyph that the cause is about, with the index of its artboard.
    glyph: Option<(char, usize)>,
}

impl Failed {
    /// Nothing failed: the updates that follow the drawing stay off until a click on Update.
    fn not_this_drawing() -> Self {
        Failed { error: NOT_THIS_DRAWING.into(), again: Asked::Install, drawing: false, glyph: None }
    }

    /// The cause as one line, which starts with the glyph that it is about unless its sentence names it.
    fn text(&self, lang: Lang) -> String {
        match (self.glyph, self.error.split_once('\n')) {
            (Some((glyph, _)), Some((cause, _))) => {
                fmt(tr(lang, tl_later!("{glyph}: {cause}")), &[("glyph", &glyph.to_string()), ("cause", &crate::i18n::note(lang, cause))])
            }
            _ => super::error_text(lang, &self.error),
        }
    }
}

/// What the footer shows of the installed font.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    state: State,
    family: String,
    installed: bool,
    keep: bool,
    /// The updates that follow the drawing are on.
    follows: bool,
    /// Something changed since the last look at the drawing, or that look has not ended.
    edited: bool,
    /// A comparison of the installed font with the drawing follows by itself.
    compares: bool,
    failed: Option<Failed>,
}

impl Shown {
    /// A job that was asked for has not ended: only Cancel shows.
    pub(super) fn working(&self) -> bool {
        matches!(self.state, State::Working(_))
    }

    /// The cause of a failure takes the width of the window.
    pub(super) fn wants_a_line(&self) -> bool {
        self.failed.is_some()
    }

    /// The button removes the font: there is nothing to update, or it happens by itself.
    pub(super) fn offers_removal(&self) -> bool {
        match self.state {
            State::UpToDate => true,
            // Without worker threads nothing compares the font with the drawing.
            State::Installed => self.compares && (self.follows || !self.edited),
            State::Changed => self.updates_itself(),
            _ => false,
        }
    }

    /// An update that follows the drawing runs or starts by itself, so nobody has to click Update.
    fn updates_itself(&self) -> bool {
        self.follows && self.edited
    }

    fn text(&self, lang: Lang) -> String {
        let of_the_font = |template: &'static str| fmt(tr(lang, template), &[("font", self.family.trim())]);
        match self.state {
            State::Missing => tr(lang, "Not installed").to_owned(),
            State::Removed => crate::i18n::note(lang, REMOVED),
            State::Working(Work::Installing) => of_the_font(tl_later!("Installing {font}…")),
            State::Working(Work::Updating) => of_the_font(tl_later!("Updating {font}…")),
            State::Working(Work::Removing) => of_the_font(tl_later!("Removing {font}…")),
            State::Working(Work::Canceling) => tr(lang, "Canceling…").to_owned(),
            State::Installed => tr(lang, "Installed").to_owned(),
            State::UpToDate => tr(lang, "Installed, up to date").to_owned(),
            State::Changed => tr(lang, "Changed since install").to_owned(),
            State::CopiesBehind => tr(lang, "Other programs have an earlier copy").to_owned(),
            State::NotThisDrawing | State::Failed => self.failed.as_ref().map(|failed| failed.text(lang)).unwrap_or_default(),
        }
    }
}

/// Whether the font of these settings is installed, as last read from the store.
#[derive(Clone, Debug, PartialEq)]
struct Known {
    family: String,
    style: Style,
    generation: u64,
    /// The font scans before the read: another app's change of the store starts one.
    scans: u64,
    /// The [`OwnFonts::checksums`] of the font, none when it is not installed. Another app's build has others.
    checksums: Vec<String>,
}

/// The identity of a job, which goes away with the drawing's window. A job that nobody asked for is canceled then.
#[derive(Debug)]
struct Ticket(Option<Cancel>);

impl Drop for Ticket {
    fn drop(&mut self) {
        if let Some(cancel) = &self.0 {
            cancel.cancel();
        }
    }
}

/// A job that has not reported.
#[derive(Clone, Debug)]
struct Running {
    ticket: Arc<Ticket>,
    /// Stops the job until the store begins to write the font.
    cancel: Cancel,
    /// The job follows an edit, and a newer edit cancels it.
    automatic: bool,
    /// What the status line says while the job runs, unless the job is automatic.
    work: Work,
    /// The family name of the job's font, which the settings can leave while the job runs.
    family: String,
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

/// A build this drawing installed, or that matched it.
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
    /// The window was closed since the store was read, so it is read again and compared with `known`.
    reread: bool,
    /// What this drawing installed last under each family name and style, or the installed font that matched it since: an
    /// update that nobody asked for leaves any other build alone.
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
    /// Whether the installed font is the drawing as it is now.
    fresh: Fresh,
    /// The fonts were scanned since: another app may have replaced the installed font, so a comparison follows.
    rescanned: bool,
    /// Other programs still have an earlier copy of the installed font.
    behind: bool,
    /// The font was removed in this window, with no change since.
    removed: bool,
    pub(super) failed: Option<Failed>,
    /// The text in [`Studio::error`] for a job that failed after the settings named another font.
    failed_elsewhere: Option<String>,
    /// The last state that was known, with the cause of a failure: a screen reader hears a new one once.
    said: Option<(State, Option<String>)>,
    /// A job that was asked for started, or its cancel did, and a screen reader has not heard it.
    starts: bool,
    /// When Remove took the place of another button, on the clock of egui's input.
    removal: Option<f64>,
    /// The menu's button and the state's button in the last frame, without the ones that could not take the focus.
    footer: [Option<egui::Id>; 2],
    /// The control that had the focus when it left the footer. The focus goes on once a button can take it.
    left: Option<egui::Id>,
}

impl Install {
    /// The drawing or the font settings changed: an update that has not written yet is out of date.
    pub(super) fn changed(&mut self) {
        self.changed = true;
        self.due = None;
        self.removed = false;
        self.failed = None;
        // Not every edit changes the font: the next comparison says it.
        if self.fresh == Fresh::Same {
            self.fresh = Fresh::Unknown;
        }
        self.cancel_update();
    }

    /// The drawing has another `revision`.
    pub(super) fn drawing_changed(&mut self, revision: u64) {
        if self.scanned.take() != Some(revision) {
            self.changed();
        }
    }

    /// Cancels an update or a comparison that follows the drawing, which starts again when the window shows the drawing.
    /// A font that the user asked to install is still installed.
    pub(super) fn cancel_update(&mut self) {
        if let Some(running) = self.running.as_ref().filter(|running| running.automatic) {
            running.cancel.cancel();
            self.changed = true;
        }
    }

    /// Stops the updates while the window is closed. The store is read again when the window opens.
    pub(super) fn window_closed(&mut self) {
        self.cancel_update();
        self.reread = true;
        self.fresh = Fresh::Unknown;
        self.removed = false;
        self.said = None;
        self.starts = false;
        self.footer = [None; 2];
        self.left = None;
        self.removal = None;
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
        if let Some(known) = self.known.as_ref().filter(|known| !self.reread && current(known)) {
            return !known.checksums.is_empty();
        }
        self.reread = false;
        let checksums = if family.is_empty() { vec![] } else { fonts.checksums(family, style) };
        let installed = !checksums.is_empty();
        if let Some(known) = &self.known {
            if known.family == family && known.style == style && known.generation == generation && known.checksums == checksums {
                self.rescanned = true;
            } else {
                // Another font, or a store that another drawing, a command or another app changed.
                self.fresh = Fresh::Unknown;
                self.behind = false;
                self.removed = false;
                // A cause in the store may be gone.
                self.failed = self.failed.take().filter(|failed| failed.drawing);
            }
        }
        self.known = Some(Known { family: family.to_owned(), style, generation, scans, checksums });
        installed
    }

    fn state(&self, installed: bool) -> State {
        match &self.running {
            Some(running) if !running.automatic => State::Working(if running.cancel.is_cancelled() { Work::Canceling } else { running.work }),
            _ if self.failed.as_ref().is_some_and(|failed| failed.error == NOT_THIS_DRAWING) => State::NotThisDrawing,
            _ if self.failed.is_some() => State::Failed,
            _ if !installed => {
                if self.removed {
                    State::Removed
                } else {
                    State::Missing
                }
            }
            _ => match self.fresh {
                Fresh::Different => State::Changed,
                _ if self.behind => State::CopiesBehind,
                Fresh::Same => State::UpToDate,
                Fresh::Unknown => State::Installed,
            },
        }
    }

    /// Keeps the keyboard focus in the footer when the control that has it goes away: it moves to the state's `button`,
    /// or to the button of the `more` menu while the state's button `removes` the font, which the next Space or Enter
    /// would run. → the control to focus. The focus that went elsewhere meanwhile stays there.
    pub(super) fn next_focus(
        &mut self,
        focused: Option<egui::Id>,
        more: Option<egui::Id>,
        button: Option<egui::Id>,
        removes: bool,
    ) -> Option<egui::Id> {
        let before = std::mem::replace(&mut self.footer, [more, button]);
        if focused.is_some() && before.contains(&focused) && !self.footer.contains(&focused) {
            self.left = focused;
        }
        let next = if removes { more } else { button }?;
        let left = self.left.take()?;
        (focused.is_none() || focused == Some(left)).then_some(next)
    }

    /// Whether a click on Remove counts at `now`: the button has shown for [`SETTLE`]. `removes` is whether it shows.
    pub(super) fn removal_settled(&mut self, now: f64, removes: bool) -> bool {
        if !removes {
            self.removal = None;
            return true;
        }
        now - *self.removal.get_or_insert(now) >= SETTLE
    }

    /// Has a screen reader say a new state once, the start of a job that was asked for included. The state found when the
    /// window opens and the updates that follow the drawing are not said, and neither is the wait for a comparison.
    fn say(&mut self, ctx: &egui::Context, shown: Option<&Shown>) {
        // Two jobs in a row can have one state, and the wait for a comparison between them is not said.
        let starts = std::mem::take(&mut self.starts);
        let state = shown.map(|shown| (shown.state, shown.failed.as_ref().map(|failed| failed.error.clone())));
        if shown.is_some_and(|shown| shown.state == State::Installed) || self.said == state && !starts {
            return;
        }
        let before = std::mem::replace(&mut self.said, state);
        let Some(shown) = shown else { return };
        let worked = matches!(before, Some((State::Working(_), _)));
        let says = match shown.state {
            State::Working(_) => starts,
            _ if before.is_none() => false,
            State::Installed => false,
            State::Removed | State::CopiesBehind | State::NotThisDrawing | State::Failed => true,
            State::Changed => worked || !shown.updates_itself(),
            State::Missing | State::UpToDate => worked || !shown.follows,
        };
        if says {
            announce(ctx, shown.text(crate::i18n::current()), Politeness::Polite);
        }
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

/// What the footer shows for `studio`; `None` hides it, without a drawing or a font store.
pub(super) fn shown(studio: &mut Studio, app: &VectorcraftApp) -> Option<Shown> {
    studio.uid?;
    let fonts = own_fonts(app)?;
    let installed = studio.install.installed(&fonts, &studio.family, studio.features.style);
    let keep = studio.install.kept(&studio.family, studio.features.style).is_some();
    let compares = !app.jobs().runs_inline();
    // A job that was asked for goes on with its own font after a change of the name.
    let job = studio.install.running.as_ref().filter(|running| !running.automatic);
    Some(Shown {
        state: studio.install.state(installed),
        family: job.map_or(&studio.family, |running| &running.family).clone(),
        installed,
        keep,
        follows: keep && compares,
        edited: studio.install.changed || studio.install.running.is_some(),
        compares,
        failed: studio.install.failed.clone(),
    })
}

/// The status of the installed font: a mark and a line of text, which says all that the mark and its color do. → its place.
pub(super) fn status(ui: &mut egui::Ui, shown: &Shown, lang: Lang) -> egui::Rect {
    let (icon, tone) = match shown.state {
        State::Missing | State::Removed | State::Installed | State::Working(_) => (None, None),
        State::UpToDate => (Some("success"), Some(Tone::Good)),
        State::Changed | State::CopiesBehind | State::NotThisDrawing => (Some("refresh"), Some(Tone::Warn)),
        State::Failed => (Some("error"), Some(Tone::Bad)),
    };
    let row = Row::new().fill_width().show(ui, |ui, _| {
        if shown.working() {
            Spinner::new().show(ui);
        }
        if let (Some(icon), Some(tone)) = (icon, tone) {
            Icon::new(IconSpec::svg(IconId::new(icon))).tone(tone).show(ui);
        }
        let mut text = Text::new(shown.text(lang)).shade(Shade::Muted);
        if let Some(tone) = tone {
            text = text.tone(tone);
        }
        if shown.state == State::CopiesBehind {
            text = text.tooltip(tr(lang, vectorcraft_engine::font_install::COPIES_BEHIND));
        }
        text.show(ui);
    });
    row.output.rect
}

/// What a button of the footer did.
#[derive(Default)]
pub(super) struct Clicked {
    pub(super) asked: Option<Asked>,
    /// The index of the artboard to go to.
    pub(super) jump: Option<usize>,
    /// The button that stands for the state, when it can be used.
    pub(super) button: Option<egui::Id>,
}

/// The button for the state shown: the one thing to do next with the installed font. A failure about a glyph has a
/// second one that shows its artboard. A click on Remove counts once it has `settled` ([`Install::removal_settled`]).
pub(super) fn button(ui: &mut egui::Ui, shown: &Shown, lang: Lang, settled: bool) -> Clicked {
    let tr = |text: &'static str| tr(lang, text);
    let mut clicked = Clicked::default();
    // Each action has a button of its own, so that the focus does not go from one to the next unseen.
    let mut show = |ui: &mut egui::Ui, button: Button<'_>, asks: Asked, enabled: bool| {
        let salt = match asks {
            Asked::Install => "install",
            Asked::Cancel => "cancel",
            Asked::Remove => "remove",
            Asked::Keep(_) => "keep",
        };
        let out = button.enabled(enabled).id_salt(salt).show(ui);
        clicked.button = enabled.then_some(out.response.id);
        // Another button can take the place of the first one between the two clicks of a double click.
        let meant = !(out.response.double_clicked() || out.response.triple_clicked());
        if out.clicked() && meant && (settled || asks != Asked::Remove) {
            clicked.asked = Some(asks);
        }
    };
    let primary = |label: &'static str| Button::new(label).variant(Variant::PRIMARY);
    match shown.state {
        State::Missing | State::Removed => {
            let install = primary(tr("Install")).tooltip(tr("Install the font for this app and the other apps that share its fonts."));
            show(ui, install, Asked::Install, true);
        }
        State::Working(work) => {
            show(ui, Button::new(tr("Cancel")), Asked::Cancel, matches!(work, Work::Installing | Work::Updating));
        }
        State::Installed | State::Changed | State::UpToDate if shown.offers_removal() => {
            show(ui, Button::new(tr("Remove")).tooltip(tr("Remove Installed Font")), Asked::Remove, true);
        }
        State::Installed | State::Changed | State::UpToDate | State::CopiesBehind | State::NotThisDrawing => {
            show(ui, primary(tr("Update")).tooltip(tr("Replace the installed font with the drawing as it is now.")), Asked::Install, true);
        }
        State::Failed => {
            let Some(failed) = &shown.failed else { return clicked };
            let mut jump = None;
            if let Some((glyph, index)) = failed.glyph {
                let label = fmt(tr("Show {glyph}"), &[("glyph", &glyph.to_string())]);
                if Button::new(label).tooltip(tr("Go to glyph artboard")).show(ui).clicked() {
                    jump = Some(index);
                }
            }
            show(ui, primary(tr("Try Again")), failed.again, true);
            clicked.jump = jump;
        }
    }
    clicked
}

/// The rows of the footer's menu for an installed font. → what the user asked for.
pub(super) fn menu(ui: &mut egui::Ui, shown: &Shown, lang: Lang) -> Option<Asked> {
    if !shown.installed {
        return None;
    }
    Divider::horizontal().show(ui);
    let mut asked = None;
    let keep = MenuItem::new(tr(lang, "Keep installed font up to date"))
        .tooltip(tr(lang, "Update the installed font after each edit while Create Font is open."))
        .check(shown.keep);
    if keep.show(ui).ran {
        asked = Some(Asked::Keep(!shown.keep));
    }
    if MenuItem::new(tr(lang, "Remove Installed Font")).show(ui).ran {
        asked = Some(Asked::Remove);
    }
    asked
}

/// Takes what the user `asked` for and starts the next job: an install or removal at once, and an update or a comparison
/// [`DELAY`] after the last change. A new state is said once.
pub(super) fn update(studio: &mut Studio, app: &mut VectorcraftApp, ctx: &egui::Context, asked: Option<(Asked, Caller)>) {
    step(studio, app, ctx, asked);
    let shown = shown(studio, app);
    studio.install.say(ctx, shown.as_ref());
}

fn step(studio: &mut Studio, app: &mut VectorcraftApp, ctx: &egui::Context, asked: Option<(Asked, Caller)>) {
    let Some(fonts) = own_fonts(app) else { return };
    if let Some((asked, caller)) = asked {
        if asked == Asked::Cancel {
            if let Some(running) = studio.install.running.as_ref().filter(|running| !running.automatic && running.work != Work::Removing) {
                running.cancel.cancel();
                if !running.cancel.is_cancelled() {
                    // The font is being written.
                    return;
                }
                studio.install.starts = true;
                // Cancel loses the focus while it waits for the job.
                let focused = ctx.memory(|memory| memory.focused());
                studio.install.left = focused.filter(|_| studio.install.footer.contains(&focused));
                ctx.request_repaint();
            }
            return;
        }
        if caller == Caller::Agent && app.automation_roots.is_some() && asked != Asked::Keep(false) {
            let error = tl_later!("The font store is outside the automation roots, so an agent can't change the fonts in it.");
            studio.install.failed = Some(Failed { error: error.into(), again: asked, drawing: false, glyph: None });
            studio.show_message = Some(Message::Installed);
            return;
        }
        if studio.install.busy() && matches!(asked, Asked::Install | Asked::Remove) {
            return;
        }
        studio.install.failed = None;
        // An error of something else stays.
        if studio.install.failed_elsewhere.take().is_some_and(|error| error == studio.error) {
            studio.error.clear();
        }
        studio.install.cancel_update();
        ctx.request_repaint();
        match asked {
            Asked::Cancel => return,
            Asked::Install => {
                // The edit the active tool still computes belongs to the drawing, as for an export.
                app.wait_for_tool_edit(vectorcraft_engine::font_install::INSTALL);
                start(studio, app, fonts, Job::Install, caller, false);
                return;
            }
            Asked::Remove => {
                // Text that is still typed can be set in the font.
                app.wait_for_tool_edit(vectorcraft_engine::font_install::REMOVE);
                ask_or_remove(studio, app, fonts, caller, ctx.memory(|memory| memory.focused()));
                return;
            }
            Asked::Keep(on) => {
                let font = studio.font();
                // An install that still runs settles whose font it is.
                if on && !studio.install.busy() && !studio.install.last.contains_key(&font) {
                    studio.install.keep = None;
                    studio.install.failed = Some(Failed::not_this_drawing());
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
    let kept = studio.install.kept(&studio.family, studio.features.style);
    if kept.is_none() {
        // Another family or style is another font.
        studio.install.keep = None;
    }
    if !studio.install.installed(&fonts, &studio.family, studio.features.style) {
        // Removed by a command or from another drawing.
        studio.install.keep = None;
        return;
    }
    let kept = kept.filter(|_| studio.install.changed);
    let unknown = studio.install.fresh == Fresh::Unknown || studio.install.rescanned;
    // Without worker threads an update or a comparison would stop the window.
    if studio.install.running.is_some() || !(studio.install.changed || unknown) || app.jobs().runs_inline() {
        return;
    }
    // A dialog's preview may still be canceled, and a question may be about the removal of the font.
    let previewing = app.session.active().is_some_and(|state| state.interaction.is_some());
    if previewing || crate::dialogs::confirm::asking(app) || app.session.tool_editing() || crate::canvas::in_gesture(app, ctx) {
        studio.install.due = None;
        ctx.request_repaint_after_secs(DELAY as f32);
        return;
    }
    let now = ctx.input(|input| input.time);
    // The window that just opened says soon how the drawing compares.
    let delay = if studio.install.changed { DELAY } else { 0. };
    let due = *studio.install.due.get_or_insert(now + delay);
    if now < due {
        ctx.request_repaint_after_secs((due - now) as f32);
        return;
    }
    match kept {
        Some(caller) => start(studio, app, fonts, Job::Install, caller, true),
        None => start(studio, app, fonts, Job::Compare, Caller::User, true),
    }
    ctx.request_repaint();
}

/// The uid and the title of each open document that uses the installed `style` of `family`.
fn documents_with(app: &VectorcraftApp, fonts: &OwnFonts, family: &str, style: Style) -> Vec<(u64, String)> {
    let styles = fonts.styles(family, style);
    let uses = |doc: &&vectorcraft_engine::DocState| vectorcraft_engine::cmd::fontfiles::uses_font(&doc.doc, family, &styles);
    app.session.documents().iter().filter(uses).map(|doc| (doc.uid, doc.title())).collect()
}

/// Removes the installed font, after a question when open documents use it. A document that uses the font only since the
/// question is asked about before the removal. `focused` had the focus when it was asked.
fn ask_or_remove(studio: &mut Studio, app: &mut VectorcraftApp, fonts: Arc<OwnFonts>, caller: Caller, focused: Option<egui::Id>) {
    let (family, style) = (studio.family.trim().to_owned(), studio.features.style);
    let (asked, mut users): (Vec<u64>, Vec<String>) = documents_with(app, &fonts, &family, style).into_iter().unzip();
    if users.is_empty() {
        remove(studio, app, fonts, caller, focused);
        return;
    }
    if users.len() > MAX_NAMED {
        users.truncate(MAX_NAMED);
        users.push("…".into());
    }
    let message = fmt(tl!("Remove the installed font {font}?"), &[("font", &format!("{family} {}", style.label()))]);
    let detail = format!("{}\n{}", tl!("These open documents use it. Their text will show in another font."), users.join(", "));
    let then = move |app: &mut VectorcraftApp| {
        let Some(mut studio) = app.ui.font_studio.take() else { return Ok(serde_json::Value::Null) };
        let same = studio.family.trim() == family && studio.features.style == style;
        if same && !studio.install.busy() {
            studio.install.cancel_update();
            if documents_with(app, &fonts, &family, style).iter().all(|(uid, _)| asked.contains(uid)) {
                remove(&mut studio, app, fonts, caller, focused);
            } else {
                ask_or_remove(&mut studio, app, fonts, caller, focused);
            }
        }
        app.ui.font_studio = Some(studio);
        if same { Ok(serde_json::Value::Null) } else { Err(tl!("The font's name or style changed, so it was not removed.").to_owned()) }
    };
    crate::dialogs::confirm::ask_in_document_to(app, &message, &detail, tl!("Remove"), Box::new(then));
}

fn remove(studio: &mut Studio, app: &mut VectorcraftApp, fonts: Arc<OwnFonts>, caller: Caller, focused: Option<egui::Id>) {
    studio.install.keep = None;
    studio.install.failed = None;
    // The menu or the question that asked for the removal is gone, and so are the buttons while it runs.
    studio.install.left = focused;
    start(studio, app, fonts, Job::Remove, caller, false);
}

/// The glyph that `error` from the build of `doc` names, with the index of its artboard.
fn glyph_of(error: &str, doc: &Document, sequence: &str) -> Option<(char, usize)> {
    let mut detail = vectorcraft_engine::font_export::error_subject(error)?.chars();
    let named = detail.next().filter(|_| detail.next().is_none())?;
    glyph_artboards(doc, sequence).ok()?.into_iter().find(|(ch, _)| *ch == named)
}

/// Starts the `job` for the active drawing. Quit waits for one that the user asked for. It does not wait for an
/// automatic update: one cut short leaves a whole font in the store, and the comparison with a drawing opened later says
/// whether the drawing differs from it.
fn start(studio: &mut Studio, app: &mut VectorcraftApp, fonts: Arc<OwnFonts>, job: Job, caller: Caller, automatic: bool) {
    let Some(state) = app.session.active().filter(|state| studio.uid == Some(state.uid)) else { return };
    // Not what a dialog previews: the preview may still be canceled.
    let (uid, doc) = (state.uid, state.history_document().clone());
    // Type in the drawing keeps the fonts next to its file until the build is done, also when the drawing closes.
    let document_fonts = state.document_fonts();
    let updated = studio.install.installed(&fonts, &studio.family, studio.features.style);
    // Once the store is written, neither Cancel nor Quit Without Waiting stops a job that was asked for.
    let cancel = if automatic { Cancel::new() } else { Cancel::with_commit_notification(|| {}) };
    let ticket = Arc::new(Ticket(automatic.then(|| cancel.clone())));
    let font = studio.font();
    let last = studio.install.last.get(&font).cloned();
    let family = font.0.clone();
    let report = Report {
        uid,
        ticket: Arc::downgrade(&ticket),
        cancel: cancel.clone(),
        job,
        automatic,
        font,
        recorded: last.as_ref().map(|last| last.number),
        updated,
        generation: fonts.generation(),
        fonts: fonts.clone(),
    };
    let work = match job {
        Job::Remove => Work::Removing,
        Job::Install | Job::Compare if updated => Work::Updating,
        Job::Install | Job::Compare => Work::Installing,
    };
    studio.install.rescanned = false;
    studio.install.due = None;
    studio.install.starts = !automatic;
    studio.install.running = Some(Running { ticket, cancel, automatic, work, family });
    studio.install.changed = false;
    let colors = vectorcraft_color::cms::active();
    let mut settings = studio.font_settings();
    let lost = report.clone();
    let lost = Box::new(move |app: &mut VectorcraftApp| {
        lost.finish(app, Err(Failure::other(tl_later!("The font could not be installed or removed.").into())), None);
    });
    let stop = report.cancel.clone();
    let work = move || -> crate::background::Lookup {
        let _document_fonts = document_fonts;
        // The fingerprint of the build, once the store has it.
        let mut stored = None;
        let result = if job == Job::Remove {
            match fonts.remove_with_cancel(caller, &settings.family, settings.features.style, &report.cancel) {
                // Only Quit Without Waiting stops a removal, and nothing shows a result any more.
                Ok(false) => return Box::new(|_: &mut VectorcraftApp| {}),
                // Another app removed it first.
                Err(error) if error == vectorcraft_engine::font_install::NOT_INSTALLED => Ok(Done::Removed),
                removed => removed.map(|_| Done::Removed).map_err(Failure::other),
            }
        } else {
            let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
            let built = vectorcraft_color::cms::with_active(colors, || settings.build_font(&doc));
            let built = built.map_err(|error| Failure { error, drawing: true });
            built.and_then(|build| {
                if job == Job::Compare {
                    let behind = fonts.copies_are_behind(&settings.family);
                    // The checksums are those of the font that was compared, so a font replaced meanwhile has others at the end.
                    let Compared { same, checksums } = fonts.compare(&build);
                    if same {
                        // Whoever installed it, it is this drawing's font.
                        stored = build.fingerprint();
                    }
                    return Ok(Done::Compared { same, behind, checksums });
                }
                // With the generation of its own write: a command can write the store right after it.
                let (installed, generation) = match (automatic, &last) {
                    (false, _) => fonts.put(caller, &build, &report.cancel, Over::Anything),
                    (true, Some(last)) => fonts.put(caller, &build, &report.cancel, Over::Installed(&last.build)),
                    (true, None) => (Ok(Installed::Gone), fonts.generation()),
                };
                let in_store = match &installed {
                    Ok(installed) => matches!(installed, Installed::Changed | Installed::Unchanged),
                    // The copies for other programs can fail after the store has the font.
                    Err(_) => fonts.compare(&build).same,
                };
                if in_store {
                    stored = build.fingerprint();
                }
                let installed = installed.map_err(Failure::other)?;
                let lists_behind = !automatic && installed == Installed::Unchanged && lists_are_behind(&build);
                let copies_behind = caller == Caller::Agent && fonts.copies_are_behind(&settings.family);
                // Another process may have replaced the font right after the install.
                let now = fonts.compare(&build);
                let checksums = now.same.then_some(now.checksums);
                Ok(Done::Installed { installed, generation, lists_behind, copies_behind, checksums })
            })
        };
        Box::new(move |app: &mut VectorcraftApp| report.finish(app, result, stored))
    };
    if automatic {
        crate::background::look_up(app, "vectorcraft-font-install", lost, work);
    } else {
        crate::background::look_up_to_the_end(app, "vectorcraft-font-install", lost, stop, work);
    }
}

/// What a job did.
enum Done {
    Installed {
        installed: Installed,
        /// The store's generation right after the install, before any later write.
        generation: u64,
        /// The font is in the store, and the font lists may lack it ([`lists_are_behind`]).
        lists_behind: bool,
        /// Other programs still have an earlier copy, which only the person's own click updates.
        copies_behind: bool,
        /// The [`OwnFonts::checksums`] of the font after the install; `None` when the store has another build by then.
        checksums: Option<Vec<String>>,
    },
    Removed,
    Compared {
        /// The installed font is the drawing's.
        same: bool,
        /// Other programs still have an earlier copy.
        behind: bool,
        /// The [`OwnFonts::checksums`] of the font that was compared.
        checksums: Vec<String>,
    },
}

/// Why a job did nothing, or not all of it.
struct Failure {
    /// The cause, in English.
    error: String,
    /// The drawing makes no font, so the cause can name one of its glyphs.
    drawing: bool,
}

impl Failure {
    /// A cause outside the drawing.
    fn other(error: String) -> Self {
        Failure { error, drawing: false }
    }
}

/// The way back of a job.
#[derive(Clone)]
struct Report {
    uid: u64,
    /// The identity of the job. It is gone once the drawing is closed.
    ticket: Weak<Ticket>,
    /// [`Running::cancel`], which holds after the drawing is closed too.
    cancel: Cancel,
    job: Job,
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
    /// Takes up the changed fonts, and shows what the job did in its drawing's window, or in the status bar when the
    /// window is closed or shows another drawing or font. `stored` is the fingerprint of the build when the store has it.
    fn finish(self, app: &mut VectorcraftApp, result: Result<Done, Failure>, stored: Option<String>) {
        let revision = |app: &VectorcraftApp| app.session.documents().iter().find(|doc| doc.uid == self.uid).map(|doc| doc.revision);
        let before = revision(app);
        // An error can still have changed the store, when only the copy for other programs failed.
        let wrote = self.fonts.generation() != self.generation;
        if wrote || matches!(result, Ok(Done::Installed { lists_behind: true, .. })) {
            app.fonts_changed.store(true, Ordering::Release);
            app.follow_fonts();
        }
        let after = revision(app);
        let canceled = self.cancel.is_cancelled();
        let gone = matches!(result, Ok(Done::Installed { installed: Installed::Gone, .. }));
        let message = match &result {
            // Stopped by the person before the cause mattered.
            Err(_) if canceled && !wrote => None,
            Err(failure) => Some(failure.error.replace('\n', " ")),
            Ok(Done::Removed) => Some(REMOVED.into()),
            Ok(Done::Compared { .. } | Done::Installed { installed: Installed::Canceled, .. }) => None,
            Ok(Done::Installed { copies_behind: true, .. }) => Some(vectorcraft_engine::font_install::COPIES_BEHIND.into()),
            Ok(Done::Installed { installed: Installed::Unchanged, .. }) => Some("The installed font is already up to date.".into()),
            Ok(Done::Installed { .. }) if self.updated => Some("The installed font was updated.".into()),
            Ok(Done::Installed { .. }) => Some("The font was installed.".into()),
        };
        let uid = Some(self.uid);
        // The settings can name another font by now, which is the one that the window's status is about.
        let window = app.ui.font_studio.as_ref().filter(|studio| studio.open && studio.uid == uid);
        let (open, shown) = (window.is_some(), window.is_some_and(|studio| studio.font() == self.font));
        // The open window shows the cause of a failure itself, also while the status bar is hidden.
        let elsewhere = message.filter(|_| !self.automatic && !shown && !(open && result.is_err()));
        let told = elsewhere.is_some();
        if let Some(message) = elsewhere {
            app.status(message);
            // The bar translates the sentence of an error apart from its detail line.
            if let Err(failure) = &result {
                app.ui.status_font_error = Some((app.ui.status.clone(), failure.error.clone()));
            }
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
        // Another process may have changed the store as well. What it has now tells later whether the cause of a failure
        // may be gone, also when the store changes while the window is closed.
        studio.install.known = None;
        studio.install.installed(&self.fonts, &studio.family, studio.features.style);
        studio.install.reread = !open;
        // An install that failed leaves the font as another drawing's or app's, and its error says why.
        let unknown = !self.automatic && !studio.install.last.contains_key(&self.font);
        let kept = studio.install.kept(&self.font.0, self.font.1).is_some();
        if kept && (gone || unknown) {
            studio.install.keep = None;
        }
        if gone {
            studio.install.fresh = Fresh::Unknown;
            // The font of another drawing or app is still there. A removed one needs no message: the button reads Install.
            if kept && studio.install.installed(&self.fonts, &self.font.0, self.font.1) {
                studio.install.failed = Some(Failed::not_this_drawing());
                studio.show_message = Some(Message::Installed);
            }
            return;
        }
        if self.automatic && canceled {
            return;
        }
        if studio.font() != self.font {
            studio.install.fresh = Fresh::Unknown;
            let failure = result.err().filter(|_| open && !self.automatic && (wrote || !canceled));
            if told || failure.is_some() {
                // The state that shows next is that of another font, not what the job did, which is said already.
                let installed = studio.install.installed(&self.fonts, &studio.family, studio.features.style);
                studio.install.said = Some((studio.install.state(installed), None));
            }
            if let Some(Failure { error, .. }) = failure {
                let family = &self.font.0;
                let error = match error.split_once('\n') {
                    Some((cause, detail)) => format!("{cause}\n{detail} ({family})"),
                    None => format!("{error}\n({family})"),
                };
                studio.install.failed_elsewhere = Some(error.clone());
                studio.fail(error);
            }
            return;
        }
        // An update that nobody asked for leaves the view on the edit, unless it leaves something to do.
        if !canceled && (!self.automatic || matches!(result, Ok(Done::Installed { copies_behind: true, .. }))) {
            studio.show_message = Some(Message::Installed);
        }
        // An edit since the job started is not in the font.
        let edited = studio.install.changed;
        // Another process may have replaced the font since the job read it, and the font scan above took that up.
        let still = |read: &Vec<String>| *read == self.fonts.checksums(&self.font.0, self.font.1);
        match result {
            // The store is as it was, and an update that follows the drawing waits for the next edit. The last edit may
            // have changed the drawing back, so the two are compared again.
            Ok(Done::Installed { installed: Installed::Canceled, .. }) => studio.install.fresh = Fresh::Unknown,
            Ok(Done::Installed { generation, copies_behind, checksums, .. }) => {
                // Another job may have written the store since.
                let known = !edited && self.fonts.generation() == generation && checksums.as_ref().is_some_and(still);
                studio.install.fresh = if known { Fresh::Same } else { Fresh::Unknown };
                studio.install.behind = copies_behind;
                studio.install.removed = false;
                studio.install.failed = None;
            }
            // Another job or process wrote the store meanwhile, so the font that was read may be gone.
            Ok(Done::Compared { ref checksums, .. }) if wrote || !still(checksums) => studio.install.fresh = Fresh::Unknown,
            Ok(Done::Compared { same, behind, .. }) => {
                studio.install.fresh = if same { Fresh::Same } else { Fresh::Different };
                studio.install.behind = behind;
                if same {
                    // The font is this drawing's after all, so its updates can be turned on.
                    studio.install.failed = studio.install.failed.take().filter(|failed| failed.error != NOT_THIS_DRAWING);
                }
            }
            Ok(Done::Removed) => {
                studio.install.fresh = Fresh::Unknown;
                studio.install.behind = false;
                studio.install.removed = !edited;
            }
            // The drawing makes no font now, so the installed font is not the drawing's.
            Err(_) if self.job == Job::Compare => studio.install.fresh = Fresh::Different,
            // Stopped by the person before the cause mattered.
            Err(_) if canceled && !wrote => studio.install.fresh = Fresh::Unknown,
            // An edit takes a failure away, also one that comes after it.
            Err(Failure { drawing: true, .. }) if edited => studio.install.fresh = Fresh::Unknown,
            Err(Failure { error, drawing }) => {
                if wrote {
                    studio.install.fresh = Fresh::Unknown;
                }
                // The artboards of the drawing as it is now: they can have moved since the job started.
                let doc = app.session.documents().iter().find(|doc| Some(doc.uid) == uid).filter(|_| drawing);
                let glyph = doc.and_then(|doc| glyph_of(&error, &doc.doc, &studio.sequence));
                let again = if self.job == Job::Remove { Asked::Remove } else { Asked::Install };
                studio.install.failed = Some(Failed { error, again, drawing, glyph });
            }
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

    use vectorcraft_engine::font_export::Style;
    use vectorcraft_engine::font_install::{Build, Cancel, Installed, OwnFonts};

    use super::super::tests::{font_action, settle_preview, studio_with_a_clean_glyph};
    use super::{Asked, Caller, Failed, MAX_NAMED, Studio};
    use crate::tests::panel_harness::Panel;
    use crate::tests::picks::{answer_dialog, open_dialogs};

    const KEEP: &str = "Keep installed font up to date";
    const REMOVE: &str = "Remove Installed Font";
    const UP_TO_DATE: &str = "Installed, up to date";
    const CHANGED: &str = "Changed since install";
    const REMOVED: &str = "The installed font was removed.";

    /// Create Font with a drawing of the letter A named "Proof", and a font store in a temporary folder.
    fn window() -> (Panel, Arc<OwnFonts>, vectorcraft_testkit::TempDir) {
        let dir = vectorcraft_testkit::TempDir::new("create-font-install");
        let fonts = Arc::new(OwnFonts::in_dir(dir.to_path_buf()));
        let mut panel = studio_with_a_clean_glyph();
        panel.app().session.own_fonts = Some(fonts.clone());
        settle(&mut panel);
        // The first preview adds a line with the characters of the font, and the dialog grows by it in the next frame.
        panel.frame();
        (panel, fonts, dir)
    }

    /// Clicks `name` long enough after the last click that the two are no double click.
    fn press(panel: &mut Panel, name: &str) {
        panel.advance(0.5);
        panel.click(name);
        panel.frame();
    }

    /// Waits for the running jobs and for those that the next frame starts after them: a font scan that ended during an
    /// install has the installed font compared again. No update or comparison starts by itself while a job runs, also a
    /// canceled one.
    fn finish_jobs(panel: &mut Panel) {
        for _ in 0..10 {
            if !panel.app().background.looking_up() {
                return;
            }
            crate::background::wait_lookups(&mut panel.app());
            panel.frame();
        }
        assert!(!panel.app().background.looking_up(), "each job starts another one");
    }

    /// Lets the wait after the last change end, and shows what the jobs that it started gave. No job runs afterwards, and
    /// an update that a dialog's preview or a gesture holds back still waits.
    fn settle(panel: &mut Panel) {
        finish_jobs(panel);
        settle_preview(panel);
        finish_jobs(panel);
    }

    /// Waits for the job that a click started, and shows what it did.
    fn finish_click(panel: &mut Panel) {
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        panel.frame();
        finish_jobs(panel);
    }

    /// Clicks `name` and waits for the job it starts.
    fn click(panel: &mut Panel, name: &str) {
        press(panel, name);
        finish_click(panel);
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
        fonts.install(Caller::User, &build(panel), &Cancel::new()) == Ok(Installed::Unchanged)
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

    /// The buttons that install, update, stop, remove and try again, in the order shown.
    fn offered(panel: &Panel) -> Vec<&'static str> {
        ["Install", "Update", "Cancel", "Remove", "Try Again"].into_iter().filter(|name| panel.shows(name)).collect()
    }

    fn failed(panel: &Panel) -> Option<Failed> {
        panel.app().ui.font_studio.as_ref().unwrap().install.failed.clone()
    }

    #[test]
    fn the_footer_says_the_state_and_offers_the_next_step() {
        let (mut panel, fonts, _dir) = window();
        assert!(panel.shows("Not installed"));
        assert_eq!(offered(&panel), ["Install"]);

        click(&mut panel, "Install");
        assert!(fonts.installed("Proof", Style::Regular));
        assert!(panel.shows(UP_TO_DATE));
        assert_eq!(offered(&panel), ["Remove"], "there is nothing to update");

        edit(&mut panel, |studio| studio.baseline = Some(700));
        assert!(!panel.shows(UP_TO_DATE), "the state is about the font before the change");
        assert_eq!(offered(&panel), ["Update"], "an update does not wait for the comparison");
        settle(&mut panel);
        assert!(panel.shows(CHANGED));
        assert_eq!(offered(&panel), ["Update"]);
        click(&mut panel, "Update");
        assert!(panel.shows(UP_TO_DATE));
        assert!(up_to_date(&panel, &fonts));

        click(&mut panel, "Remove");
        assert!(!fonts.installed("Proof", Style::Regular));
        assert!(panel.shows(REMOVED));
        assert_eq!(offered(&panel), ["Install"]);
        edit(&mut panel, |studio| studio.baseline = Some(710));
        assert!(panel.shows("Not installed"));
    }

    /// A font scan that ends while the install runs has the font compared again after it, and that comparison ends too.
    #[test]
    fn the_comparison_after_a_font_scan_during_an_install_ends() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        vectorcraft_text::FontDb::global().load_system_fonts();
        panel.frame();
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.rescanned);
        drop(held);
        finish_click(&mut panel);
        assert!(!updating(&panel) && !panel.app().ui.font_studio.as_ref().unwrap().install.rescanned);
        assert!(panel.shows(UP_TO_DATE));
    }

    /// A font scan has the installed font compared again. An edit cancels that comparison, and the drawing is compared
    /// after it.
    #[test]
    fn an_edit_during_the_comparison_after_a_font_scan_is_compared() {
        let (mut panel, _fonts, _dir) = window();
        click(&mut panel, "Install");
        vectorcraft_text::FontDb::global().load_system_fonts();
        panel.frame();
        assert!(updating(&panel), "the scan starts a comparison");
        assert!(panel.shows(UP_TO_DATE));

        edit(&mut panel, |studio| studio.baseline = Some(700));
        let canceled = panel.app().ui.font_studio.as_ref().unwrap().install.running.as_ref().map(|running| running.cancel.is_cancelled());
        assert_eq!(canceled, Some(true), "its result is about the font before the edit");
        settle(&mut panel);
        assert!(panel.shows(CHANGED));
        assert!(!updating(&panel));
    }

    /// The menu has the rows of an installed font only while there is one.
    #[test]
    fn the_menu_keeps_and_removes_an_installed_font() {
        let (mut panel, fonts, _dir) = window();
        panel.click("More font actions");
        panel.frame();
        assert!(panel.shows("Check") && !panel.shows(KEEP) && !panel.shows(REMOVE));
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.frame();
        click(&mut panel, "Install");
        font_action(&mut panel, REMOVE);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(!fonts.installed("Proof", Style::Regular));
    }

    /// A window that opens on an installed font compares it with the drawing, and an edit that is taken back is no change.
    #[test]
    fn the_installed_font_is_compared_with_the_drawing() {
        let (mut panel, fonts, _dir) = window();
        assert_eq!(fonts.install(Caller::User, &build(&panel), &Cancel::new()), Ok(Installed::Changed));
        settle(&mut panel);
        assert!(panel.shows(UP_TO_DATE));

        for (baseline, state) in [(Some(700), CHANGED), (None, UP_TO_DATE)] {
            edit(&mut panel, |studio| studio.baseline = baseline);
            settle(&mut panel);
            assert!(panel.shows(state), "{state} with a baseline of {baseline:?}");
        }
        let installed = fonts.generation();

        // A drawing that makes no font differs from the installed one, and nothing that was asked for failed.
        edit(&mut panel, |studio| studio.sequence = "AB".into());
        settle(&mut panel);
        assert!(panel.shows(CHANGED) && failed(&panel).is_none());
        assert_eq!(fonts.generation(), installed, "a comparison writes nothing");

        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.open = false;
        }
        panel.frame();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.open = true;
            studio.sequence.clear();
        }
        settle(&mut panel);
        assert!(panel.shows(UP_TO_DATE), "the window compares again when it opens");
    }

    /// A screen reader hears each new state once, and not the state that the window opens with.
    #[test]
    fn each_new_state_is_announced_once() {
        let (mut panel, _fonts, _dir) = window();
        assert!(!panel.take_said().iter().any(|said| said == "Not installed"));
        let states = |panel: &mut Panel| {
            panel.frame();
            panel.take_said().into_iter().filter(|said| [UP_TO_DATE, CHANGED, REMOVED].contains(&said.as_str())).collect::<Vec<_>>()
        };
        click(&mut panel, "Install");
        assert_eq!(states(&mut panel), [UP_TO_DATE]);
        for baseline in [700, 710] {
            edit(&mut panel, |studio| studio.baseline = Some(baseline));
            settle(&mut panel);
        }
        assert_eq!(states(&mut panel), [CHANGED], "a second change is no new state");
        click(&mut panel, "Update");
        assert_eq!(states(&mut panel), [UP_TO_DATE]);
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        edit(&mut panel, |studio| studio.baseline = Some(720));
        settle(&mut panel);
        assert!(states(&mut panel).is_empty(), "an update that follows the drawing says nothing");
        click(&mut panel, "Remove");
        assert_eq!(states(&mut panel), [REMOVED]);
    }

    /// A screen reader hears once what a job that was asked for does, also when its button is clicked before the installed
    /// font was compared with the drawing. The updates that follow the drawing say nothing.
    #[test]
    fn a_job_that_was_asked_for_is_announced_when_it_starts() {
        let (mut panel, fonts, _dir) = window();
        let jobs = |panel: &mut Panel| {
            panel.frame();
            panel.take_said().into_iter().filter(|said| said.ends_with(" Proof…") || said == "Canceling…").collect::<Vec<_>>()
        };
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        assert_eq!(jobs(&mut panel), ["Installing Proof…"]);
        press(&mut panel, "Cancel");
        assert_eq!(jobs(&mut panel), ["Canceling…"]);
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        assert!(jobs(&mut panel).is_empty());

        click(&mut panel, "Install");
        assert_eq!(jobs(&mut panel), ["Installing Proof…"]);
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert!(up_to_date(&panel, &fonts) && jobs(&mut panel).is_empty(), "nobody asked for this update");
        font_action(&mut panel, KEEP);

        // The window opens again on a drawing that is not compared yet.
        edit(&mut panel, |studio| {
            studio.install.window_closed();
            studio.baseline = Some(710);
        });
        assert!(panel.shows("Installed"));
        // An edit during the first update leaves the font uncompared, and the second update is another job.
        for baseline in [720, 730] {
            let held = fonts.take_turn();
            press(&mut panel, "Update");
            edit(&mut panel, |studio| studio.baseline = Some(baseline));
            assert_eq!(jobs(&mut panel), ["Updating Proof…"], "before the baseline of {baseline}");
            drop(held);
            crate::background::wait_lookups(&mut panel.app());
            panel.frame();
            assert!(panel.shows("Installed"));
        }

        // The window opens again while a job runs, which is the status that it finds.
        let held = fonts.take_turn();
        press(&mut panel, "Update");
        assert_eq!(jobs(&mut panel), ["Updating Proof…"]);
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.install.window_closed();
        }
        assert!(jobs(&mut panel).is_empty() && panel.shows("Updating Proof…"));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        click(&mut panel, "Remove");
        assert_eq!(jobs(&mut panel), ["Removing Proof…"]);
    }

    /// The status of a job names the font that the job installs, also after a change of the family name. The status is then
    /// about the new name, and the result of the job is in the status bar.
    #[test]
    fn the_status_names_the_font_of_the_job() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        edit(&mut panel, |studio| studio.family = "Other".into());
        assert!(panel.shows("Installing Proof…") && !panel.shows("Installing Other…"));
        panel.take_said();
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(fonts.installed("Proof", Style::Regular) && !fonts.installed("Other", Style::Regular));
        assert!(panel.shows("Not installed"), "the status is about the family name of the settings again");
        assert_eq!(panel.app().ui.status, "The font was installed.");
        assert!(!panel.take_said().iter().any(|said| said == "Not installed"), "the job did not fail");

        // A canceled job that fails leaves the status bar alone, and the state that follows is said.
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        let report = report(&panel, &fonts, super::Job::Install);
        press(&mut panel, "Cancel");
        edit(&mut panel, |studio| studio.family = "Third".into());
        report.finish(&mut panel.app(), Err(super::Failure::other("The font store is busy.".into())), None);
        panel.frame();
        assert_eq!(panel.app().ui.status, "The font was installed.");
        assert!(panel.take_said().iter().any(|said| said == "Not installed"));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
    }

    /// The window shows why a job failed whose font the settings left, and still says how the font that they name now
    /// compares with the drawing.
    #[test]
    fn a_failure_of_another_font_shows_with_its_name() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        edit(&mut panel, |studio| studio.family = "Other".into());
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        let report = report(&panel, &fonts, super::Job::Install);
        edit(&mut panel, |studio| (studio.family, studio.baseline) = ("Proof".into(), Some(700)));
        report.finish(&mut panel.app(), Err(super::Failure::other("The font store is busy.".into())), None);
        panel.frame();
        assert_eq!(panel.app().ui.font_studio.as_ref().unwrap().error, "The font store is busy.\n(Other)");
        assert!(failed(&panel).is_none(), "Try Again would install the font that the settings name now");
        panel.take_said();
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        settle(&mut panel);
        assert!(panel.shows(CHANGED));
        assert!(panel.take_said().iter().any(|said| said == CHANGED));

        // The next job that is asked for takes the cause away, and leaves an error of something else.
        let error = |panel: &Panel| panel.app().ui.font_studio.as_ref().unwrap().error.clone();
        assert_eq!(error(&panel), "The font store is busy.\n(Other)");
        click(&mut panel, "Update");
        assert!(panel.shows(UP_TO_DATE));
        assert_eq!(error(&panel), "");
        edit(&mut panel, |studio| {
            studio.baseline = Some(710);
            studio.install.failed_elsewhere = Some("The font store is busy.\n(Other)".into());
            studio.error = "Specify a font family.".into();
        });
        click(&mut panel, "Update");
        assert!(panel.shows(UP_TO_DATE));
        assert_eq!(error(&panel), "Specify a font family.");
    }

    /// Cancel stops an install that has not written the font, and nothing is installed.
    #[test]
    fn cancel_stops_an_install() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        panel.click("Install");
        panel.frame();
        assert!(panel.shows("Installing Proof…") && !panel.shows("Export TTF"));
        assert_eq!(offered(&panel), ["Cancel"]);
        press(&mut panel, "Cancel");
        assert!(panel.shows("Canceling…") && !panel.enabled("Cancel"));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert_eq!(fonts.generation(), 0);
        assert!(panel.shows("Not installed") && failed(&panel).is_none());
        click(&mut panel, "Install");
        assert!(fonts.installed("Proof", Style::Regular), "a canceled install can start again");
    }

    /// A canceled update keeps the installed font, and the state still says that the drawing changed.
    #[test]
    fn cancel_stops_an_update() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        let installed = fonts.generation();
        let held = fonts.take_turn();
        press(&mut panel, "Update");
        assert!(panel.shows("Updating Proof…"));
        press(&mut panel, "Cancel");
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed);
        assert!(panel.shows(CHANGED));
    }

    /// With the updates that follow the drawing on, an install that was canceled does not start again by itself.
    #[test]
    fn a_canceled_install_waits_for_the_next_edit() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        edit(&mut panel, |studio| studio.sequence = "AB".into());
        settle(&mut panel);
        assert_eq!(offered(&panel), ["Try Again"]);
        let installed = fonts.generation();

        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.sequence.clear();
            studio.baseline = Some(700);
        }
        let held = fonts.take_turn();
        press(&mut panel, "Try Again");
        press(&mut panel, "Cancel");
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed, "the canceled install stays canceled");
        assert_eq!(offered(&panel), ["Update"]);
        edit(&mut panel, |studio| studio.baseline = Some(710));
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 1, "the next edit is installed");
    }

    /// The second click of a double click on Install can land on the Cancel that takes its place.
    #[test]
    fn a_double_click_installs_once() {
        let (mut panel, fonts, _dir) = window();
        panel.ctx().options_mut(|options| options.input_options.max_double_click_delay = 10.);
        let at = panel.rect("Install").center();
        let held = fonts.take_turn();
        panel.click_at(at);
        panel.frame();
        assert!(panel.rect("Cancel").contains(at));
        panel.click_at(at);
        panel.frame();
        assert!(panel.shows("Installing Proof…"), "the second click cancels nothing");
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        assert!(fonts.installed("Proof", Style::Regular));
    }

    /// The second click of a double click on Install can land on the Remove that takes its place.
    #[test]
    fn a_double_click_removes_nothing() {
        let (mut panel, fonts, _dir) = window();
        panel.ctx().options_mut(|options| options.input_options.max_double_click_delay = 10.);
        let at = panel.rect("Install").center();
        let click_there = |panel: &mut Panel| {
            panel.click_at(at);
            panel.frame();
            finish_click(panel);
        };
        click_there(&mut panel);
        assert!(panel.rect("Remove").contains(at));
        click_there(&mut panel);
        assert!(fonts.installed("Proof", Style::Regular), "the second click of a double click");
        panel.advance(20.);
        click_there(&mut panel);
        assert!(!fonts.installed("Proof", Style::Regular), "a click of its own");
    }

    /// The keyboard focus goes from the button in use to the one that takes its place, but never to Remove.
    #[test]
    fn the_focus_stays_in_the_footer() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        panel.focus("Install");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(panel.focused("Cancel"));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        panel.frame();
        panel.frame();
        assert_eq!(offered(&panel), ["Remove"]);
        assert!(panel.focused("More font actions"));
    }

    /// Cancel can't have the focus while it waits for the job, so the button that follows takes it.
    #[test]
    fn cancel_gives_the_focus_to_the_next_button() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        panel.focus("Install");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(panel.shows("Canceling…"));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        panel.frame();
        assert_eq!(fonts.generation(), 0);
        assert!(panel.focused("Install"));
    }

    /// An install that was canceled writes nothing, also when its drawing is closed before the job asks.
    #[test]
    fn a_canceled_install_stays_canceled_when_the_drawing_closes() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        press(&mut panel, "Cancel");
        assert!(panel.app().session.close_document(0));
        panel.frame();
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), 0);
    }

    /// Text that is still typed, or another edit the active tool still computes, can use the font: Remove waits for it.
    #[test]
    fn a_removal_takes_the_edit_of_the_tool_first() {
        use serde_json::json;
        use vectorcraft_tools::{PointerEvent, PointerKind};

        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        {
            let mut app = panel.app();
            // The shapes are outside the glyph's artboard.
            let ids: Vec<_> = (0..40)
                .map(|k| app.run("shape.rectangle", json!({"x": 400 + k * 10, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone())
                .collect();
            app.run("select.set", json!({"ids": ids})).unwrap();
        }
        settle(&mut panel);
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
            let ctx = panel.ctx().clone();
            let mut studio = app.ui.font_studio.take().unwrap();
            super::update(&mut studio, &mut app, &ctx, Some((Asked::Remove, Caller::User)));
            assert!(!app.session.tool_editing());
            app.ui.font_studio = Some(studio);
            crate::background::wait_lookups(&mut app);
        }
        assert!(!fonts.installed("Proof", Style::Regular));
    }

    /// The focus waits while no button can take it, and stays where the user moved it meanwhile.
    #[test]
    fn the_focus_goes_to_the_next_button_that_can_take_it() {
        let [more, remove, install, field] = ["more", "remove", "install", "field"].map(egui::Id::unique);
        let mut footer = super::Install::default();
        assert_eq!(footer.next_focus(Some(remove), Some(more), Some(remove), true), None);
        assert_eq!(footer.next_focus(Some(remove), None, None, false), None, "the removal runs");
        let mut moved = footer.clone();
        assert_eq!(footer.next_focus(None, Some(more), Some(install), false), Some(install));
        assert_eq!(footer.next_focus(None, Some(more), Some(remove), true), None, "the focus moves once");
        assert_eq!(moved.next_focus(Some(field), Some(more), Some(install), false), None);
        assert_eq!(moved.next_focus(None, Some(more), Some(install), false), None);
    }

    /// Another drawing installed the font since: no update follows by itself, so the footer offers one.
    #[test]
    fn a_font_that_another_drawing_replaced_can_be_updated() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let mut other = panel.app().ui.font_studio.as_ref().unwrap().font_settings();
        other.baseline = Some(600);
        let other = other.build_font(&panel.app().session.active().unwrap().doc).unwrap();
        assert_eq!(fonts.install(Caller::User, &other, &Cancel::new()), Ok(Installed::Changed));
        settle(&mut panel);
        assert!(panel.shows(CHANGED));
        assert_eq!(offered(&panel), ["Update"]);
    }

    /// Another app removed the font first: it is gone, and it can be installed again. The window takes up a removal that it
    /// sees in time, so the other app removes the font once Remove has started.
    #[test]
    fn removing_a_font_that_is_gone_offers_install() {
        let (mut panel, fonts, dir) = window();
        click(&mut panel, "Install");
        let held = fonts.take_turn();
        press(&mut panel, "Remove");
        assert!(panel.shows("Removing Proof…"));
        OwnFonts::in_dir(dir.to_path_buf()).remove(Caller::User, "Proof", Style::Regular).unwrap();
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        panel.frame();
        assert!(panel.shows(REMOVED) && failed(&panel).is_none());
        assert_eq!(offered(&panel), ["Install"]);
    }

    /// Type of the open documents that is set in the font is named before the font is removed.
    #[test]
    fn removing_a_font_in_use_names_the_documents() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        let other = |panel: &Panel, title: &str, font: &str, style: &str| {
            let mut app = panel.app();
            let own = app.session.active_index();
            let mut doc = vectorcraft_doc::Document::new(100., 100.);
            doc.title = title.into();
            app.session.add_document(doc, None);
            let text = serde_json::json!({"x": 10, "y": 20, "text": "A", "font": font, "style": style});
            app.session.execute("text.create", &text).unwrap();
            if let Some(own) = own {
                app.session.set_active(own);
            }
        };
        other(&panel, "Poster", "proof", "Regular");
        other(&panel, "Heavy", "Proof", "Bold");
        other(&panel, "Plain", "Source Sans 3", "Regular");
        // A font scan while the other documents open can leave the footer offering Update until the comparison ends.
        settle(&mut panel);

        let question = |panel: &Panel| crate::dialogs::confirm::open_question(&panel.app());
        let answer = |panel: &mut Panel, ok: bool| {
            let id = open_dialogs(&panel.app()).first().map(|dialog| dialog.id).unwrap();
            answer_dialog(&mut panel.app(), id, &[], ok);
            panel.frame();
        };
        press(&mut panel, "Remove");
        let (message, detail, _) = question(&panel).expect("a font in use is removed after a question");
        assert_eq!(message, "Remove the installed font Proof Regular?");
        assert!(detail.ends_with("\nPoster"), "{detail}");
        // A scan during the click can also leave a canceled comparison waiting to report. No removal may have started.
        assert!(!panel.app().ui.font_studio.as_ref().unwrap().install.busy());
        finish_jobs(&mut panel);
        assert!(!updating(&panel) && fonts.installed("Proof", Style::Regular), "nothing is removed before the answer");
        // A document that uses the font since the question is not in it.
        other(&panel, "Flyer", "Proof", "Regular");
        answer(&mut panel, true);
        let (_, detail, _) = question(&panel).expect("the question comes again for a document it did not name");
        assert!(detail.ends_with("\nPoster, Flyer"), "{detail}");
        assert!(!updating(&panel) && fonts.installed("Proof", Style::Regular));
        answer(&mut panel, true);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(!fonts.installed("Proof", Style::Regular));
        assert!(panel.shows(REMOVED));
    }

    /// A long list of documents is cut, and the question is about the font as it was when it was asked.
    #[test]
    fn the_question_about_a_removal_is_short_and_checks_the_font_again() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        {
            let mut app = panel.app();
            let own = app.session.active_index().unwrap();
            for index in 0..=MAX_NAMED {
                let mut doc = vectorcraft_doc::Document::new(100., 100.);
                doc.title = format!("Page{index}");
                app.session.add_document(doc, None);
                let text = serde_json::json!({"x": 10, "y": 20, "text": "A", "font": "Proof", "style": "Regular"});
                app.session.execute("text.create", &text).unwrap();
            }
            app.session.set_active(own);
        }
        settle(&mut panel);
        press(&mut panel, "Remove");
        let (_, detail, _) = crate::dialogs::confirm::open_question(&panel.app()).unwrap();
        assert!(detail.contains("Page0, ") && detail.ends_with(", …") && !detail.contains(&format!("Page{MAX_NAMED}")), "{detail}");

        edit(&mut panel, |studio| studio.features.style = Style::Bold);
        let id = open_dialogs(&panel.app()).first().map(|dialog| dialog.id).unwrap();
        answer_dialog(&mut panel.app(), id, &[], true);
        crate::background::wait_lookups(&mut panel.app());
        assert!(fonts.installed("Proof", Style::Regular), "the question was about another style");
    }

    /// A failure says its cause, shows the glyph it names, and Try Again repeats what failed.
    #[test]
    fn a_failure_shows_the_glyph_and_can_be_tried_again() {
        let (mut panel, fonts, _dir) = window();
        let error = "Close all paths on this artboard.\nA";
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.install.failed = Some(Failed { error: error.into(), again: Asked::Install, drawing: true, glyph: Some(('A', 0)) });
        }
        panel.frame();
        assert!(panel.shows("A: Close all paths on this artboard."));
        assert_eq!(offered(&panel), ["Try Again"]);
        panel.click("Show A");
        panel.frame();
        assert!(panel.shows("Active glyph artboard A"));
        click(&mut panel, "Try Again");
        assert!(fonts.installed("Proof", Style::Regular));
        assert!(panel.shows(UP_TO_DATE));
    }

    /// The way back of the job that runs, as a `job` that nobody asked for unless it is an install.
    fn report(panel: &Panel, fonts: &Arc<OwnFonts>, job: super::Job) -> super::Report {
        let app = panel.app();
        let studio = app.ui.font_studio.as_ref().unwrap();
        let running = studio.install.running.as_ref().unwrap();
        super::Report {
            uid: studio.uid.unwrap(),
            ticket: Arc::downgrade(&running.ticket),
            cancel: running.cancel.clone(),
            job,
            automatic: job != super::Job::Install,
            font: studio.font(),
            recorded: None,
            updated: false,
            generation: fonts.generation(),
            fonts: fonts.clone(),
        }
    }

    /// A comparison that ends after another job wrote the store may have read the font before, so it says nothing.
    #[test]
    fn a_comparison_of_a_replaced_font_is_not_shown() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        let mut report = report(&panel, &fonts, super::Job::Compare);
        // As when the store changed since the comparison started.
        report.generation = fonts.generation() + 1;
        report.finish(&mut panel.app(), Ok(super::Done::Compared { same: true, behind: false, checksums: vec![] }), None);
        assert_eq!(panel.app().ui.font_studio.as_ref().unwrap().install.fresh, super::Fresh::Unknown);
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
    }

    /// The font that an install wrote is not called up to date once another job has written the store.
    #[test]
    fn an_install_that_another_job_replaced_is_compared_again() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        let report = report(&panel, &fonts, super::Job::Install);
        let generation = fonts.generation() + 1;
        let checksums = Some(vec![]);
        let done = super::Done::Installed { installed: Installed::Changed, generation, lists_behind: false, copies_behind: false, checksums };
        report.finish(&mut panel.app(), Ok(done), None);
        assert_eq!(panel.app().ui.font_studio.as_ref().unwrap().install.fresh, super::Fresh::Unknown);
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
    }

    /// Another app replaces the font after a job read it and before the job reports. The font scan of the report takes that
    /// change up, so nothing else would start a comparison.
    #[test]
    fn a_font_that_another_app_replaced_before_the_report_is_compared_again() {
        let (mut panel, fonts, dir) = window();
        click(&mut panel, "Install");
        assert!(panel.shows(UP_TO_DATE));
        let read = fonts.checksums("Proof", Style::Regular);
        assert_eq!(read.len(), 1);
        let mut other = panel.app().ui.font_studio.as_ref().unwrap().font_settings();
        other.baseline = Some(600);
        let other = other.build_font(&panel.app().session.active().unwrap().doc).unwrap();

        let finish = |panel: &Panel, done: super::Done| {
            let take_fresh = || std::mem::take(&mut panel.app().ui.font_studio.as_mut().unwrap().install.fresh);
            take_fresh();
            let (ticket, cancel) = (Arc::new(super::Ticket(None)), Cancel::new());
            let running = super::Running { ticket, cancel, automatic: true, work: super::Work::Updating, family: "Proof".into() };
            panel.app().ui.font_studio.as_mut().unwrap().install.running = Some(running);
            let report = report(panel, &fonts, super::Job::Compare);
            report.finish(&mut panel.app(), Ok(done), None);
            take_fresh()
        };
        let compared = |checksums| super::Done::Compared { same: true, behind: false, checksums };
        let installed = |checksums| super::Done::Installed {
            installed: Installed::Changed,
            generation: fonts.generation(),
            lists_behind: false,
            copies_behind: false,
            checksums,
        };
        assert_eq!(finish(&panel, compared(read.clone())), super::Fresh::Same);
        assert_eq!(finish(&panel, installed(Some(read.clone()))), super::Fresh::Same);
        assert_eq!(finish(&panel, installed(None)), super::Fresh::Unknown, "the job found another build after its own");

        assert_eq!(OwnFonts::in_dir(dir.to_path_buf()).install(Caller::User, &other, &Cancel::new()), Ok(Installed::Changed));
        assert_eq!(finish(&panel, compared(read.clone())), super::Fresh::Unknown);
        assert_eq!(finish(&panel, installed(Some(read))), super::Fresh::Unknown);
        settle(&mut panel);
        assert!(panel.shows(CHANGED));
    }

    /// An edit takes a failure of the drawing away, also when the job that fails started before the edit.
    #[test]
    fn a_failure_of_the_drawing_before_an_edit_is_not_shown() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        let report = report(&panel, &fonts, super::Job::Install);
        edit(&mut panel, |studio| studio.baseline = Some(700));
        report.finish(&mut panel.app(), Err(super::Failure { error: "Close all paths on this artboard.\nA".into(), drawing: true }), None);
        assert!(failed(&panel).is_none());
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
    }

    /// A failure in the store is over once the store changed, and one in the drawing is not, also when it names no glyph.
    #[test]
    fn a_change_of_the_store_takes_its_failure_away() {
        let (mut panel, fonts, _dir) = window();
        let fail = |panel: &mut Panel, drawing| {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.install.failed = Some(Failed { error: "The font store is busy.".into(), again: Asked::Install, drawing, glyph: None });
            }
        };
        fail(&mut panel, false);
        panel.frame();
        assert_eq!(offered(&panel), ["Try Again"]);
        assert_eq!(fonts.install(Caller::User, &build(&panel), &Cancel::new()), Ok(Installed::Changed));
        settle(&mut panel);
        assert!(failed(&panel).is_none() && panel.shows(UP_TO_DATE));

        fail(&mut panel, true);
        panel.frame();
        fonts.remove(Caller::User, "Proof", Style::Regular).unwrap();
        panel.frame();
        assert!(failed(&panel).is_some());
    }

    /// So is one from before the window closed, once another app installs the font while it is closed. With the same font
    /// in the store the failure still shows.
    #[test]
    fn a_store_that_changed_while_the_window_was_closed_takes_its_failure_away() {
        let (mut panel, _fonts, dir) = window();
        click(&mut panel, "Install");
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        let drawn = build(&panel);
        let error = "The font store is busy.";
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.install.failed = Some(Failed { error: error.into(), again: Asked::Install, drawing: false, glyph: None });
        }
        let open = |panel: &mut Panel, open: bool| {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.open = open;
            }
            panel.frame();
        };
        open(&mut panel, false);
        open(&mut panel, true);
        settle(&mut panel);
        assert_eq!(failed(&panel).map(|failed| failed.error).as_deref(), Some(error));

        open(&mut panel, false);
        assert_eq!(OwnFonts::in_dir(dir.to_path_buf()).install(Caller::User, &drawn, &Cancel::new()), Ok(Installed::Changed));
        open(&mut panel, true);
        settle(&mut panel);
        assert!(failed(&panel).is_none() && panel.shows(UP_TO_DATE));
    }

    /// Two failures in a row are two changes of the state when their causes differ.
    #[test]
    fn a_failure_with_another_cause_is_announced() {
        let (mut panel, _fonts, _dir) = window();
        let mut said = |cause: &str| {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.install.failed = Some(Failed { error: cause.into(), again: Asked::Install, drawing: false, glyph: None });
            }
            panel.frame();
            panel.frame();
            panel.take_said().into_iter().filter(|said| said.starts_with("Cause")).collect::<Vec<_>>()
        };
        assert_eq!(said("Cause one."), ["Cause one."]);
        assert!(said("Cause one.").is_empty());
        assert_eq!(said("Cause two."), ["Cause two."]);
    }

    /// Remove takes the place of Update by itself when a comparison ends, so a click right after that does nothing.
    #[test]
    fn a_click_on_remove_counts_once_the_button_has_settled() {
        let mut footer = super::Install::default();
        assert!(!footer.removal_settled(5., true));
        assert!(!footer.removal_settled(5.2, true));
        assert!(footer.removal_settled(5.5, true));
        assert!(footer.removal_settled(6., false));
        assert!(!footer.removal_settled(6.1, true), "another button showed in between");
    }

    /// The artboards can move while the font is built: a failure shows the glyph's artboard as it is now.
    #[test]
    fn a_failure_finds_the_glyph_in_the_drawing_as_it_is_now() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        let report = report(&panel, &fonts, super::Job::Install);
        if let Some(state) = panel.app().session.active_mut() {
            let doc = Arc::make_mut(&mut state.doc);
            let mut first = doc.artboards[0].clone();
            first.id = doc.next_artboard_id();
            first.name = "B".into();
            doc.artboards.insert(0, first);
        }
        let error = "Close all paths on this artboard.\nA".to_owned();
        report.finish(&mut panel.app(), Err(super::Failure { error, drawing: true }), None);
        assert_eq!(failed(&panel).unwrap().glyph, Some(('A', 1)));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
    }

    #[test]
    fn only_a_mapped_glyph_can_be_shown() {
        let mut doc = vectorcraft_doc::Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        for error in ["Close the path.\nA", "The artboard for A has no filled shape. Draw a closed path with a fill on it."] {
            assert_eq!(super::glyph_of(error, &doc, ""), Some(('A', 0)), "{error:?}");
        }
        for error in ["Close the path.\nB", "Close the path.\nA B", "Close the path.\n", "Close the path."] {
            assert_eq!(super::glyph_of(error, &doc, ""), None, "{error:?}");
        }
    }

    #[test]
    fn a_session_without_a_store_offers_no_install() {
        let mut panel = studio_with_a_clean_glyph();
        settle(&mut panel);
        assert!(panel.shows("Export TTF") && offered(&panel).is_empty() && !panel.shows("Not installed"));
    }

    #[test]
    fn a_change_updates_the_installed_font_only_while_the_checkbox_is_on() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        let installed = fonts.generation();
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed, "the checkbox starts off");

        font_action(&mut panel, KEEP);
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
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = fonts.take_turn();
        edit(&mut panel, |studio| studio.baseline = Some(700));
        wait_for_the_update(&mut panel);
        assert!(updating(&panel));
        assert!(panel.app().background.idle(), "Quit does not wait for the update");
        edit(&mut panel, |studio| studio.baseline = Some(650));
        drop(held);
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
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = fonts.take_turn();
        edit(&mut panel, |studio| studio.baseline = Some(700));
        wait_for_the_update(&mut panel);
        assert!(updating(&panel));
        assert!(panel.app().session.close_document(0));
        panel.frame();
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed);
        assert!(fonts.installed("Proof", Style::Regular), "the installed font stays");

        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        panel.click("Install");
        panel.frame();
        assert_eq!(offered(&panel), ["Cancel"], "one install at a time");
        assert!(panel.app().session.close_document(0));
        panel.frame();
        drop(held);
        // As before the app quits.
        crate::background::wait_before_quit(&mut panel.app());
        assert!(fonts.installed("Proof", Style::Regular));
        assert_eq!(panel.app().ui.status, "The font was installed.");
    }

    /// Quit Without Waiting stops a job that has not begun to write, and the store stays as it is.
    #[test]
    fn quit_without_waiting_stops_a_job_before_it_writes() {
        for name in ["Install", "Remove"] {
            let (mut panel, fonts, _dir) = window();
            if name == "Remove" {
                click(&mut panel, "Install");
            }
            let store = || (fonts.generation(), fonts.installed("Proof", Style::Regular));
            let before = store();
            let held = fonts.take_turn();
            press(&mut panel, name);
            assert!(updating(&panel), "{name}");
            crate::background::wait_awaited_within(&mut panel.app(), std::time::Duration::ZERO);
            drop(held);
            crate::background::wait_lookups(&mut panel.app());
            assert_eq!(store(), before, "{name}");
        }
    }

    /// Cancel does not stop an install that writes the store already, and the status line does not say that it does.
    #[test]
    fn cancel_leaves_an_install_that_writes() {
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        // As when the store begins to write.
        let running = panel.app().ui.font_studio.as_ref().unwrap().install.running.clone().unwrap();
        assert!(running.cancel.begin_commit());
        drop(running);
        press(&mut panel, "Cancel");
        assert!(panel.shows("Installing Proof…") && !panel.shows("Canceling…"));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        panel.frame();
        assert!(fonts.installed("Proof", Style::Regular));
    }

    /// Two drawings hold two styles of a family, and the updates of one leave the other's font.
    #[test]
    fn another_style_or_family_is_not_updated() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        edit(&mut panel, |studio| studio.features.style = Style::Bold);
        click(&mut panel, "Install");
        edit(&mut panel, |studio| studio.features.style = Style::Regular);
        font_action(&mut panel, KEEP);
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
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        edit(&mut panel, |studio| studio.baseline = Some(600));
        let other = build(&panel);
        assert_eq!(fonts.install(Caller::User, &other, &Cancel::new()), Ok(Installed::Changed));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert_eq!(fonts.install(Caller::User, &other, &Cancel::new()), Ok(Installed::Unchanged), "the other build is still installed");
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());
        assert!(panel.shows(super::NOT_THIS_DRAWING));

        assert_eq!(offered(&panel), ["Update"]);

        // The setting alone does not take the other font over, and Update does. The comparison of the other font with the
        // drawing ends first, as one that runs holds the next update back.
        crate::background::wait_lookups(&mut panel.app());
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        assert_eq!(fonts.install(Caller::User, &other, &Cancel::new()), Ok(Installed::Unchanged), "the other build is still installed");
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());
        click(&mut panel, "Update");
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        assert!(up_to_date(&panel, &fonts));
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_some());
    }

    /// The window has installed nothing yet, as after the drawing opens: the installed font can be another drawing's.
    #[test]
    fn the_updates_of_a_font_installed_elsewhere_start_after_update() {
        let (mut panel, fonts, _dir) = window();
        let other = build(&panel);
        assert_eq!(fonts.install(Caller::User, &other, &Cancel::new()), Ok(Installed::Changed));
        edit(&mut panel, |studio| studio.baseline = Some(700));
        font_action(&mut panel, KEEP);
        panel.frame();
        assert!(panel.shows(super::NOT_THIS_DRAWING));
        settle(&mut panel);
        assert_eq!(fonts.install(Caller::User, &other, &Cancel::new()), Ok(Installed::Unchanged), "the other build is still installed");
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());

        assert_eq!(offered(&panel), ["Update"]);
        click(&mut panel, "Update");
        assert!(!panel.shows(super::NOT_THIS_DRAWING));
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        assert!(up_to_date(&panel, &fonts));
        assert!(panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_some());
    }

    /// The footer offers no Update for an installed font that matches the drawing, so its updates need none.
    #[test]
    fn the_updates_of_a_matching_font_need_no_click_on_update() {
        let (mut panel, fonts, _dir) = window();
        assert_eq!(fonts.install(Caller::User, &build(&panel), &Cancel::new()), Ok(Installed::Changed));
        // The comparison waits for the last of these edits, which takes the first one back.
        edit(&mut panel, |studio| studio.baseline = Some(700));
        edit(&mut panel, |studio| studio.baseline = None);
        font_action(&mut panel, KEEP);
        panel.frame();
        assert!(panel.shows(super::NOT_THIS_DRAWING), "the two are not compared yet");
        settle(&mut panel);
        assert!(panel.shows(UP_TO_DATE), "the font is this drawing's after all");
        let installed = fonts.generation();
        font_action(&mut panel, KEEP);
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 1);
        assert!(up_to_date(&panel, &fonts));
    }

    /// Another app replaces the font, and the fonts are scanned as the watch of the font folders asks. The window does not
    /// call the other font up to date while it compares the two, and a scan that finds the same font changes nothing.
    #[test]
    fn a_font_replaced_by_another_app_is_compared_again() {
        if !crate::testing::in_own_process("font_studio::install::tests::a_font_replaced_by_another_app_is_compared_again") {
            return;
        }
        let (mut panel, fonts, dir) = window();
        click(&mut panel, "Install");
        assert!(panel.shows(UP_TO_DATE));
        let fresh_after_a_scan = |panel: &Panel| {
            let mut app = panel.app();
            app.run("text.rescanFonts", serde_json::json!({})).unwrap();
            let install = &mut app.ui.font_studio.as_mut().unwrap().install;
            assert!(install.installed(&fonts, "Proof", Style::Regular));
            install.fresh
        };
        assert_eq!(fresh_after_a_scan(&panel), super::Fresh::Same);
        let mut other = panel.app().ui.font_studio.as_ref().unwrap().font_settings();
        other.baseline = Some(600);
        let other = other.build_font(&panel.app().session.active().unwrap().doc).unwrap();
        assert_eq!(OwnFonts::in_dir(dir.to_path_buf()).install(Caller::User, &other, &Cancel::new()), Ok(Installed::Changed));
        assert_eq!(fresh_after_a_scan(&panel), super::Fresh::Unknown);
        settle(&mut panel);
        assert!(panel.shows(CHANGED));
    }

    /// Another app removes the font, and the fonts are scanned as the watch of the font folders asks.
    #[test]
    fn a_font_removed_by_another_app_leaves_the_controls() {
        if !crate::testing::in_own_process("font_studio::install::tests::a_font_removed_by_another_app_leaves_the_controls") {
            return;
        }
        let (mut panel, _fonts, dir) = window();
        click(&mut panel, "Install");
        assert_eq!(offered(&panel), ["Remove"]);
        OwnFonts::in_dir(dir.to_path_buf()).remove(Caller::User, "Proof", Style::Regular).unwrap();
        panel.app().run("text.rescanFonts", serde_json::json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.shows("Not installed"));
        assert_eq!(offered(&panel), ["Install"]);
    }

    /// Another app installed the same build after the last font scan, so the install writes nothing.
    #[test]
    fn an_unchanged_font_that_the_lists_lack_is_scanned() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        let mut app = panel.app();
        let uid = app.session.active().unwrap().uid;
        let ticket = Arc::new(super::Ticket(None));
        let scans = || vectorcraft_text::FontDb::global().catalog().completed_scans();
        let report = super::Report {
            uid,
            ticket: Arc::downgrade(&ticket),
            cancel: Cancel::new(),
            job: super::Job::Install,
            automatic: false,
            font: ("Proof".into(), Style::Regular),
            recorded: None,
            updated: true,
            generation: fonts.generation(),
            fonts,
        };
        let before = scans();
        let done =
            super::Done::Installed { installed: Installed::Unchanged, generation: 1, lists_behind: true, copies_behind: false, checksums: None };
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
        let (ticket, cancel) = (Arc::new(super::Ticket(None)), Cancel::new());
        let report = |automatic, recorded: Option<u64>| super::Report {
            uid,
            ticket: Arc::downgrade(&ticket),
            cancel: cancel.clone(),
            job: super::Job::Install,
            automatic,
            font: font.clone(),
            recorded,
            updated: true,
            generation: fonts.generation(),
            fonts: fonts.clone(),
        };
        let done = |installed| Ok(super::Done::Installed { installed, generation: 1, lists_behind: false, copies_behind: false, checksums: None });
        let keep = |family: &str| Some(super::Keep { caller: Caller::User, family: family.into(), style: Style::Regular });
        let running = |automatic| {
            let (ticket, cancel, family) = (ticket.clone(), cancel.clone(), font.0.clone());
            Some(super::Running { ticket, cancel, automatic, work: super::Work::Updating, family })
        };
        let error = |install: &super::Install| install.failed.as_ref().map(|failed| failed.error.clone());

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
        cancel.cancel();
        let install = &mut app.ui.font_studio.as_mut().unwrap().install;
        (install.keep, install.running, install.failed) = (keep("Proof"), running(true), None);
        report(true, before).finish(&mut app, done(Installed::Gone), None);
        let install = &mut app.ui.font_studio.as_mut().unwrap().install;
        assert!(install.keep.is_none());
        assert_eq!(error(install).as_deref(), Some(super::NOT_THIS_DRAWING));

        // The updates of another family stay on.
        (install.keep, install.running, install.failed) = (keep("Another"), running(true), None);
        report(true, before).finish(&mut app, done(Installed::Gone), None);
        let install = &mut app.ui.font_studio.as_mut().unwrap().install;
        assert!(install.keep.is_some() && install.failed.is_none());

        // The updates were turned on while an Update ran that then failed: no update follows to replace the reason.
        install.last.clear();
        (install.keep, install.running) = (keep("Proof"), running(false));
        let failed = super::Report { cancel: Cancel::new(), ..report(false, None) };
        failed.finish(&mut app, Err(super::Failure::other("The store is busy.".into())), None);
        let install = &app.ui.font_studio.as_ref().unwrap().install;
        assert!(install.keep.is_none());
        assert_eq!(error(install).as_deref(), Some("The store is busy."));
    }

    /// The frame that closes the window cancels an update that has not written yet.
    #[test]
    fn closing_the_window_cancels_an_update_at_once() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = fonts.take_turn();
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
        let canceled = panel.app().ui.font_studio.as_ref().unwrap().install.running.as_ref().map(|running| running.cancel.is_cancelled());
        assert_eq!(canceled, Some(true), "no later frame is needed");
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed);
    }

    /// So does the frame that shows another drawing, and the update starts again when the first one is shown.
    #[test]
    fn showing_another_drawing_cancels_an_update() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = fonts.take_turn();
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
        let canceled = panel.app().ui.font_drafts[&uid].install.running.as_ref().map(|running| running.cancel.is_cancelled());
        assert_eq!(canceled, Some(true));
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed);

        assert!(panel.app().session.set_active(0));
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed + 1);
    }

    /// Closing the drawing cancels its update, also while the saved preferences still hold a copy of the window.
    #[test]
    fn closing_the_drawing_cancels_an_update() {
        let (mut panel, fonts, _dir) = window();
        click(&mut panel, "Install");
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let installed = fonts.generation();

        let held = fonts.take_turn();
        edit(&mut panel, |studio| studio.baseline = Some(700));
        wait_for_the_update(&mut panel);
        let cancel = panel.app().ui.font_studio.as_ref().unwrap().install.running.as_ref().map(|running| running.cancel.clone()).unwrap();
        let saved = crate::settings::from_app(&panel.app());
        assert!(!cancel.is_cancelled());
        assert!(panel.app().session.close_document(0));
        panel.frame();
        assert!(cancel.is_cancelled());
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
        assert_eq!(fonts.generation(), installed);
        drop(saved);
    }

    /// Where all parts of the window scroll together, what an install did scrolls into view.
    #[test]
    fn the_result_of_an_install_scrolls_into_view_in_a_short_window() {
        let (mut panel, _fonts, _dir) = window();
        panel.exact_window(egui::vec2(800., 300.)).frame();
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
        assert!(in_sight(&panel, UP_TO_DATE));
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
        let error = failed(&panel).unwrap().error;
        assert_eq!(panel.app().ui.status, error.replace('\n', " "));
    }

    /// The status bar translates the sentence of a failed install and shows the glyph that it names as it is.
    #[test]
    fn a_failed_install_that_names_a_glyph_is_translated_in_the_status_bar() {
        use crate::chrome::status_message;
        use crate::i18n::{Lang, LangExt, in_language, tr_ctx_row};

        let german = Lang::from_code("de").unwrap();
        let sentence = "an inline graphic has no glyphs";
        let translated = tr_ctx_row(german, "@msg", sentence).unwrap();
        assert_ne!(translated, sentence);
        let (mut panel, fonts, _dir) = window();
        let held = fonts.take_turn();
        press(&mut panel, "Install");
        let report = report(&panel, &fonts, super::Job::Install);
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.open = false;
        }
        report.finish(&mut panel.app(), Err(super::Failure { error: format!("{sentence}\nA"), drawing: true }), None);
        let english = format!("{sentence} A");
        assert_eq!(panel.app().ui.status, english);
        assert_eq!(in_language(Lang::EN, || status_message(&panel.app())), english);
        assert_eq!(in_language(german, || status_message(&panel.app())), format!("{translated} A"));
        // A detail that holds a line break stays on the line too.
        panel.app().ui.status_font_error = Some((english.clone(), format!("{sentence}\nA\nB")));
        assert_eq!(in_language(german, || status_message(&panel.app())), format!("{translated} A B"));
        // The same line from elsewhere is an ordinary message.
        panel.app().status(english.as_str());
        assert!(panel.app().ui.status_font_error.is_none());
        drop(held);
        crate::background::wait_lookups(&mut panel.app());
    }

    /// A font removed outside the window, for one by a command or another app, is not installed again.
    #[test]
    fn an_update_leaves_a_removed_font_out() {
        let (mut panel, fonts, dir) = window();
        click(&mut panel, "Install");
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let elsewhere = OwnFonts::in_dir(dir.to_path_buf());
        elsewhere.remove(Caller::User, "Proof", Style::Regular).unwrap();
        edit(&mut panel, |studio| studio.baseline = Some(700));
        settle(&mut panel);
        assert!(!fonts.installed("Proof", Style::Regular));
        assert!(panel.shows("Install") && panel.app().ui.font_studio.as_ref().unwrap().install.keep.is_none());

        // Installed again, and removed by this process outside the window: the checkbox does not come back checked.
        click(&mut panel, "Install");
        font_action(&mut panel, KEEP);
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
        font_action(&mut panel, KEEP);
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
        font_action(&mut panel, KEEP);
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
        font_action(&mut panel, KEEP);
        settle(&mut panel);
        let installed = fonts.generation();
        // There is no artboard for the B.
        edit(&mut panel, |studio| studio.sequence = "AB".into());
        settle(&mut panel);
        assert_eq!(fonts.generation(), installed);
        assert!(fonts.installed("Proof", Style::Regular));
        assert!(failed(&panel).is_some() && panel.shows("Try Again"));
        edit(&mut panel, |studio| studio.sequence.clear());
        settle(&mut panel);
        assert!(failed(&panel).is_none());
        assert!(up_to_date(&panel, &fonts));
    }

    #[test]
    fn the_name_of_another_font_is_refused() {
        let (mut panel, fonts, _dir) = window();
        edit(&mut panel, |studio| studio.family = "Source Sans 3".into());
        click(&mut panel, "Install");
        assert!(!fonts.installed("Source Sans 3", Style::Regular));
        let error = failed(&panel).unwrap().error;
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
        assert!(!app.background.looking_up() && studio.install.failed.is_some());
        super::update(&mut studio, &mut app, &ctx, Some((Asked::Install, Caller::User)));
        app.ui.font_studio = Some(studio);
        crate::background::wait_lookups(&mut app);
        assert!(fonts.installed("Proof", Style::Regular));
    }
}
