//! Where the interface thread is in its frame, for the desktop app's hang report (the app's
//! `hang_watch` module).
//!
//! The interface thread marks each stage of a frame (the host's input hook, the app's logic, the
//! interface, and the hand-off to the renderer), a system clipboard call in progress, whether any
//! window's pass had input ([`watch_input`]), and each command it runs. Another thread reads the
//! marks without waiting for the interface thread: the stage and the activity are atomics, and the
//! recent commands and frame times are read with `try_lock`. Marking costs a few atomic stores a
//! frame and one short lock per command and per frame. The web build marks the same way, and
//! nothing reads the marks there.
//!
//! Commands are kept by id only: no parameters, file names or document contents. A command run
//! again moves to the end of the list instead of taking another place, so a panel that runs a
//! query every frame does not push out the commands before it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

// PLAN: crates/ui-egui/Cargo.toml needs craft-platform with its `clipboard` feature (hub-w1).
use craft::platform::clipboard::{ClipboardBackend, ClipboardError, ClipboardImage, Flavor, ProcessWide, TryLaterRead, TryLaterReadWithText};

/// How many different command ids [`Beacon::recent_commands`] keeps.
pub const RECENT_COMMANDS: usize = 8;
/// How many frames [`Beacon::recent_frames`] keeps.
pub const RECENT_FRAMES: usize = 16;
/// The longest command id [`Beacon::command`] keeps as it is.
pub const MAX_COMMAND_ID: usize = 64;

/// The marks the desktop app's interface thread writes.
pub static BEACON: Beacon = Beacon::new();

/// The part of a frame the interface thread is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    /// Outside the app's own frame code: waiting for input or a repaint, or a frame without input
    /// handed to the renderer.
    Idle = 0,
    /// The host's input hook.
    Input = 1,
    /// The app's logic: background results, timers, the control channel.
    Logic = 2,
    /// The interface: input handling, commands, panels and dialogs.
    Interface = 3,
    /// A frame that had input was handed to the renderer. Drawing and presenting it follow, and
    /// then the next frame, which input asks for at once.
    Drawing = 4,
}

impl Stage {
    fn from_u8(n: u8) -> Stage {
        match n {
            1 => Stage::Input,
            2 => Stage::Logic,
            3 => Stage::Interface,
            4 => Stage::Drawing,
            _ => Stage::Idle,
        }
    }

    /// Whether the interface thread is expected to finish this stage soon.
    pub fn busy(self) -> bool {
        self != Stage::Idle
    }

    /// The stage for a report, in English.
    pub fn describe(self) -> &'static str {
        match self {
            Stage::Idle => "between frames",
            Stage::Input => "reading the window's input",
            Stage::Logic => "running the app's logic (background results, timers, the control channel)",
            Stage::Interface => "running the interface (input handling, commands, panels and dialogs)",
            Stage::Drawing => {
                "after a frame with input went to the renderer: drawing or presenting it, or waiting for the next frame, which the system may hold back while the window is hidden"
            }
        }
    }
}

/// What the interface thread is waiting on inside a stage, where the app knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Activity {
    None = 0,
    /// A read of the system clipboard, or a check of what it holds.
    ClipboardRead = 1,
    /// A write to the system clipboard.
    ClipboardWrite = 2,
    /// A system file dialog shown in line, which waits for the user and keeps the window
    /// answering the system ([`Sample::busy`]).
    Dialog = 3,
    /// A menu of the system menu bar is open, which waits for the user ([`Sample::busy`]). The
    /// host sets it on the sample it reads; the interface thread does not mark it.
    Menu = 4,
    /// The system is opening a file dialog that does not wait for the user in line (on macOS), so
    /// a long one is a stall.
    DialogOpening = 5,
}

impl Activity {
    fn from_u8(n: u8) -> Activity {
        match n {
            1 => Activity::ClipboardRead,
            2 => Activity::ClipboardWrite,
            3 => Activity::Dialog,
            4 => Activity::Menu,
            5 => Activity::DialogOpening,
            _ => Activity::None,
        }
    }

    /// Whether the activity waits for the user, so a long one is not a stall.
    pub fn waits_for_user(self) -> bool {
        matches!(self, Activity::Dialog | Activity::Menu)
    }

    /// The activity for a report, in English; `None` when there is none.
    pub fn describe(self) -> Option<&'static str> {
        match self {
            Activity::None => None,
            Activity::ClipboardRead => Some("reading the system clipboard"),
            Activity::ClipboardWrite => Some("writing to the system clipboard"),
            Activity::Dialog => Some("a system file dialog, waiting for the user"),
            Activity::Menu => Some("a menu of the system menu bar, waiting for the user"),
            Activity::DialogOpening => Some("the system, which is opening a file dialog"),
        }
    }
}

/// What the interface thread was doing when it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Counts every mark: the same value in two samples means the thread made no mark between them.
    pub step: u64,
    pub stage: Stage,
    pub activity: Activity,
}

impl Sample {
    /// Whether the interface thread is expected to move on soon: inside a stage, and not showing a
    /// system dialog or menu that waits for the user.
    pub fn busy(&self) -> bool {
        self.stage.busy() && !self.activity.waits_for_user()
    }
}

/// One frame's times, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameTime {
    /// The app's own work: from the input hook to the end of the interface.
    pub work_ms: f32,
    /// The renderer's measure of the frame before: the app's work and drawing, without waiting for
    /// the display. `None` when the host has none.
    pub previous_total_ms: Option<f32>,
}

/// Times what follows a main window frame that asks for the next one at once: drawing and showing
/// the window, and the wait for the display. Floating windows are drawn during the interface, so
/// their drawing counts in [`FrameTime::work_ms`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Drawing(Option<Instant>);

impl Drawing {
    /// A frame ended in `stage` at `now`, with `shown` as the window it is for ([`shown_window`]).
    /// Only a [`Stage::Drawing`] of the main window is timed.
    pub fn ended(&mut self, stage: Stage, shown: Option<egui::ViewportId>, now: Instant) {
        self.0 = (stage == Stage::Drawing && shown == Some(egui::ViewportId::ROOT)).then_some(now);
    }

    /// The next frame starts at `now` → the milliseconds since the last one ended, once, when that
    /// one is timed ([`Self::ended`]) and did not end after `now`.
    pub fn started(&mut self, now: Instant) -> Option<f32> {
        Some(now.checked_duration_since(self.0.take()?)?.as_secs_f32() * 1000.0)
    }
}

/// The marks: see the module documentation.
pub struct Beacon {
    step: AtomicU64,
    stage: AtomicU8,
    activity: AtomicU8,
    documents: AtomicUsize,
    /// The last drawn frame built an accessibility tree ([`Beacon::accessibility`]).
    accessibility: AtomicBool,
    /// The window's graphics device was lost ([`Beacon::lose_graphics`]).
    graphics_lost: AtomicBool,
    /// A pass of some window had input since [`Beacon::take_input`] last ran.
    input: AtomicBool,
    /// The windows a pass handed to the system since [`Beacon::take_handed_off`] last ran. Only the
    /// interface thread uses it.
    handed_off: Mutex<Vec<egui::ViewportId>>,
    commands: Mutex<VecDeque<String>>,
    frames: Mutex<VecDeque<FrameTime>>,
    /// What [`Drawing`] measured, in milliseconds.
    drawings: Mutex<VecDeque<f32>>,
}

/// Adds `value` to the last [`RECENT_FRAMES`] values.
fn keep_recent<T>(values: &Mutex<VecDeque<T>>, value: T) {
    let mut values = values.lock().unwrap_or_else(PoisonError::into_inner);
    if values.len() == RECENT_FRAMES {
        values.pop_front();
    }
    values.push_back(value);
}

/// The values, oldest first; `None` while the interface thread is writing them.
fn read_recent<T: Clone>(values: &Mutex<VecDeque<T>>) -> Option<Vec<T>> {
    let values = match values.try_lock() {
        Ok(v) => v,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    Some(values.iter().cloned().collect())
}

impl Default for Beacon {
    fn default() -> Self {
        Self::new()
    }
}

impl Beacon {
    pub const fn new() -> Beacon {
        Beacon {
            step: AtomicU64::new(0),
            stage: AtomicU8::new(Stage::Idle as u8),
            activity: AtomicU8::new(Activity::None as u8),
            documents: AtomicUsize::new(0),
            accessibility: AtomicBool::new(false),
            graphics_lost: AtomicBool::new(false),
            input: AtomicBool::new(false),
            handed_off: Mutex::new(Vec::new()),
            commands: Mutex::new(VecDeque::new()),
            frames: Mutex::new(VecDeque::new()),
            drawings: Mutex::new(VecDeque::new()),
        }
    }

    fn bump(&self) {
        self.step.fetch_add(1, Ordering::Release);
    }

    /// The interface thread enters `stage`.
    pub fn enter(&self, stage: Stage) {
        self.stage.store(stage as u8, Ordering::Relaxed);
        self.bump();
    }

    /// The interface thread enters `stage` of a frame, timed whatever the activity around it, so a
    /// frame the system runs while a file dialog waits for the user is timed too. The activity
    /// before it applies again when the guard is dropped.
    pub fn enter_timed(&self, stage: Stage) -> ActivityGuard<'_> {
        self.enter(stage);
        self.activity(Activity::None)
    }

    /// The interface thread starts `activity`; it ends when the guard is dropped, and the activity
    /// before it applies again.
    pub fn activity(&self, activity: Activity) -> ActivityGuard<'_> {
        let before = Activity::from_u8(self.activity.swap(activity as u8, Ordering::Relaxed));
        self.bump();
        ActivityGuard { beacon: self, before }
    }

    /// The interface thread runs the command `id`. An id that is not a command id's shape (longer
    /// than [`MAX_COMMAND_ID`] characters, or with characters other than ASCII letters, digits, `.`,
    /// `_` and `-`) is kept as `(other)`: ids can come from saved files and the control channel. An
    /// id already in the list moves to its end.
    pub fn command(&self, id: &str) {
        self.bump();
        let shaped = id.len() <= MAX_COMMAND_ID && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        let kept = if shaped { id } else { "(other)" };
        let mut commands = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        if commands.back().is_some_and(|last| last == kept) {
            return;
        }
        let entry = match commands.iter().position(|c| c == kept) {
            Some(i) => commands.remove(i).unwrap_or_else(|| kept.to_string()),
            None => {
                if commands.len() == RECENT_COMMANDS {
                    commands.pop_front();
                }
                kept.to_string()
            }
        };
        commands.push_back(entry);
    }

    /// A pass of some window had input ([`watch_input`]).
    pub fn input(&self) {
        self.input.store(true, Ordering::Relaxed);
    }

    /// Whether a pass of some window had input since the last call.
    pub fn take_input(&self) -> bool {
        self.input.swap(false, Ordering::Relaxed)
    }

    /// A pass of window `id` sent it commands that hand it to the system ([`hands_off`],
    /// [`watch_input`]).
    pub fn hand_off(&self, id: egui::ViewportId) {
        let mut windows = self.handed_off.lock().unwrap_or_else(PoisonError::into_inner);
        if !windows.contains(&id) {
            windows.push(id);
        }
    }

    /// The windows a pass handed to the system since the last call.
    pub fn take_handed_off(&self) -> Vec<egui::ViewportId> {
        std::mem::take(&mut *self.handed_off.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// A frame ended with `time`, with `documents` documents open.
    pub fn frame(&self, time: FrameTime, documents: usize) {
        self.documents.store(documents, Ordering::Relaxed);
        keep_recent(&self.frames, time);
    }

    /// The drawing after a frame took `ms` ([`Drawing::started`]).
    pub fn drew(&self, ms: f32) {
        keep_recent(&self.drawings, ms);
    }

    /// The current marks.
    pub fn sample(&self) -> Sample {
        let step = self.step.load(Ordering::Acquire);
        Sample { step, stage: Stage::from_u8(self.stage.load(Ordering::Relaxed)), activity: Activity::from_u8(self.activity.load(Ordering::Relaxed)) }
    }

    /// The ids of the last [`RECENT_COMMANDS`] commands, oldest first; `None` while the interface
    /// thread is writing them.
    pub fn recent_commands(&self) -> Option<Vec<String>> {
        read_recent(&self.commands)
    }

    /// The last [`RECENT_FRAMES`] frames' times, oldest first; `None` while the interface thread is
    /// writing them.
    pub fn recent_frames(&self) -> Option<Vec<FrameTime>> {
        read_recent(&self.frames)
    }

    /// The last [`RECENT_FRAMES`] times given to [`Self::drew`], in milliseconds, oldest first;
    /// `None` while the interface thread is writing them.
    pub fn recent_drawings(&self) -> Option<Vec<f32>> {
        read_recent(&self.drawings)
    }

    /// The documents open at the end of the last frame.
    pub fn documents(&self) -> usize {
        self.documents.load(Ordering::Relaxed)
    }

    /// Marks whether the pass that runs in `ctx` builds the accessibility tree, which egui does
    /// once a screen reader or another program has asked the system for the window's contents.
    pub fn read_accessibility(&self, ctx: &egui::Context) {
        self.accessibility.store(ctx.with_accesskit_parents(|_| ()).is_some(), Ordering::Relaxed);
    }

    /// Whether the last drawn frame built the accessibility tree.
    pub fn accessibility(&self) -> bool {
        self.accessibility.load(Ordering::Relaxed)
    }

    /// The window's graphics device was lost. The desktop app can't replace it, so the mark stays.
    pub fn lose_graphics(&self) {
        self.graphics_lost.store(true, Ordering::Relaxed);
    }

    /// Whether the window's graphics device was lost in this session.
    pub fn graphics_lost(&self) -> bool {
        self.graphics_lost.load(Ordering::Relaxed)
    }
}

/// Whether a pass's input asks for the next frame at once: events, or files dropped or hovered.
pub fn had_input(raw: &egui::RawInput) -> bool {
    !raw.events.is_empty() || !raw.dropped_files.is_empty() || !raw.hovered_files.is_empty()
}

/// Mark on `beacon` every pass of every window of `ctx` that had input ([`had_input`]): the main
/// window's, after the host's input hook added its own, and those of the windows shown in line
/// (floating panels and documents), whose input does not pass through that hook. Mark as well every
/// pass of a window shown in line that sends its window commands that hand it to the system
/// ([`hands_off`]), before egui passes them on; the main window's are read at the frame's end.
pub fn watch_input(beacon: &'static Beacon, ctx: &egui::Context) {
    ctx.on_begin_pass(
        "VectorCraft hang report input",
        std::sync::Arc::new(move |ui| {
            if ui.ctx().input(|i| had_input(&i.raw)) {
                beacon.input();
            }
        }),
    );
    ctx.on_end_pass(
        "VectorCraft hang report hand-off",
        std::sync::Arc::new(move |ui| {
            if ui.ctx().viewport_id() != egui::ViewportId::ROOT && ui.ctx().viewport(|vp| hands_off(&vp.commands)) {
                beacon.hand_off(ui.ctx().viewport_id());
            }
        }),
    );
}

/// Whether `commands` minimize or hide their window, or hand it to the system to move or resize:
/// the system may hold back the next frame until the user is done.
pub fn hands_off(commands: &[egui::ViewportCommand]) -> bool {
    use egui::ViewportCommand as C;
    commands.iter().any(|c| matches!(c, C::Minimized(true) | C::Visible(false) | C::StartDrag | C::BeginResize(_)))
}

/// The window whose end of frame sets the stage ([`after_frame`]): the main window when it is
/// `main_shown`; otherwise a window shown in line (a floating panel or document) that `viewports`
/// (the main window's input) gives as focused and not minimized; otherwise none.
pub fn shown_window(main_shown: bool, viewports: &egui::ViewportIdMap<egui::ViewportInfo>) -> Option<egui::ViewportId> {
    if main_shown {
        return Some(egui::ViewportId::ROOT);
    }
    viewports.iter().find(|(id, v)| **id != egui::ViewportId::ROOT && v.focused == Some(true) && v.minimized != Some(true)).map(|(id, _)| *id)
}

/// The stage at the end of a frame: [`Stage::Drawing`] when a pass had `input` and a window is
/// `shown` (focused, not minimized or hidden: [`shown_window`]), since input asks for the next
/// frame at once; otherwise [`Stage::Idle`]. A frame that sends that window `commands` that
/// minimize or hide it, or hand it to the system to move or resize ([`hands_off`]), also ends idle.
pub fn after_frame(input: bool, shown: bool, commands: &[egui::ViewportCommand]) -> Stage {
    if input && shown && !hands_off(commands) { Stage::Drawing } else { Stage::Idle }
}

/// Ends an [`Activity`] when dropped ([`Beacon::activity`]).
pub struct ActivityGuard<'a> {
    beacon: &'a Beacon,
    before: Activity,
}

impl Drop for ActivityGuard<'_> {
    fn drop(&mut self) {
        self.beacon.activity.store(self.before as u8, Ordering::Relaxed);
        self.beacon.bump();
    }
}

/// A [`ClipboardBackend`] whose calls are marked on [`BEACON`] as clipboard activity. The desktop
/// app wraps the clipboard the interface thread uses; the background probe's own clipboard stays
/// unmarked.
pub struct Marked(pub Box<dyn ClipboardBackend>);

impl ClipboardBackend for Marked {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        let _mark = BEACON.activity(Activity::ClipboardWrite);
        self.0.write(flavors)
    }

    fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.read(mimes, limit)
    }

    fn read_image(&mut self, limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.read_image(limit)
    }

    fn read_files(&mut self, limit: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.read_files(limit)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.has(mimes)
    }

    fn read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Box<dyn FnOnce() -> Option<Flavor> + Send>>, ClipboardError> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.read_later(mimes, limit)
    }

    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.try_read_later(mimes, limit)
    }

    fn try_read_later_with_text(&mut self, mimes: &[&str], limit: u64, text_limit: u64) -> Result<Option<TryLaterReadWithText>, ClipboardError> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.try_read_later_with_text(mimes, limit, text_limit)
    }

    fn readable_any_time(&self) -> bool {
        self.0.readable_any_time()
    }

    fn offer(&mut self, flavors: Vec<Flavor>) {
        self.0.offer(flavors);
    }

    fn has_in_background(&mut self, mimes: &[&str]) -> bool {
        self.0.has_in_background(mimes)
    }

    fn formats(&mut self) -> Vec<String> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.formats()
    }

    fn owns(&mut self) -> Option<bool> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.owns()
    }

    fn written_image_signature(&self) -> Option<u64> {
        self.0.written_image_signature()
    }

    fn take_arrived(&mut self) -> bool {
        self.0.take_arrived()
    }

    /// Itself, so the write check, which may read the clipboard, is marked too.
    fn process_wide(&mut self) -> Option<&mut dyn ProcessWide> {
        self.0.process_wide().is_some().then_some(self as &mut dyn ProcessWide)
    }
}

impl ProcessWide for Marked {
    fn written_serial(&mut self) -> u64 {
        self.0.process_wide().map_or(0, |p| p.written_serial())
    }

    fn holds_write(&mut self, serial: u64) -> Option<bool> {
        let _mark = BEACON.activity(Activity::ClipboardRead);
        self.0.process_wide().and_then(|p| p.holds_write(serial))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_does_not_wait_while_the_commands_are_being_written() {
        let b = Beacon::new();
        b.command("edit.paste");
        let held = b.commands.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(b.recent_commands(), None);
        drop(held);
        assert_eq!(b.recent_commands(), Some(vec!["edit.paste".to_string()]));
    }
}
