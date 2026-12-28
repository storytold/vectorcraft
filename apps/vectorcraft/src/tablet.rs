//! Linux: a drawing tablet's pen pressure, tilt, barrel rotation and airbrush finger wheel under
//! X11, XWayland included
//! (#764). winit 0.30 hands a pen to the window there as a mouse, without any of them, so the app
//! reads them from XInput2 itself and writes them into the framework's [`PenSource`], which the
//! tool host reads.
//!
//! The reader opens a second connection to the X server (x11rb's `RustConnection`, without
//! `unsafe` or libxcb) and selects XInput2 raw events for every device on the root window. Raw
//! events reach every client that selects them, also while winit holds the pointer grab of a
//! drag, and name the device that moved. A pointer device with an "Abs Pressure" valuator is a pen
//! (xf86-input-wacom, xf86-input-libinput and XWayland give a pen's pressure axis that label),
//! unless its XInput type is a touchpad's or a touchscreen's. Its valuators go into the feed:
//!
//! - "Abs Pressure", scaled from the valuator's range to 0..1;
//! - "Abs Tilt X" and "Abs Tilt Y" (a pen that has both), in degrees as they are when the range
//!   fits in ±90, otherwise scaled to ±[`TILT_DEGREES`];
//! - "Abs Rotary Z" (the barrel rotation of an Art Pen), scaled to a turn with the middle of the
//!   range at 0°;
//! - "Abs Wheel" (the finger wheel of an airbrush pen), scaled from the valuator's range to 0..1.
//!   XWayland also sends an Art Pen's barrel rotation on this valuator
//!   (<https://github.com/mirror/xserver/blob/master/hw/xwayland/xwayland-input.c>), so under
//!   XWayland it reads as the wheel. A tablet pad's wheel is on a device without a pressure axis,
//!   which is not read.
//!
//! Any other pointer device moving sets the feed to `None`. Raw events carry only the valuators
//! that changed, so the last value of each axis of each pen is kept; an axis the pen has that no
//! event has carried yet reads 0 (upright, unturned), and an axis it lacks reads nothing. The
//! wheel reads nothing until an event carries it.
//!
//! The X server lists a pen's eraser end as a device of its own, whose name or XInput type contains
//! "eraser" (xf86-input-wacom's "… Pen eraser" of type `ERASER`, xf86-input-libinput's
//! "… Eraser (0x…)" of type `ERASER`, XWayland's "xwayland-tablet eraser:N"). Its samples go into
//! the feed marked as the eraser end, and the canvas switches to the Eraser tool
//! ([`vectorcraft_ui_egui::stylus`]).
//!
//! The XInput2 reader starts only for a window on X11. On native Wayland, `DISPLAY` names an XWayland
//! that receives none of the window's input, so a native Wayland window gets the framework's
//! tablet v2 reader instead (`start_wayland`): it reads the pen's pressure, tilt, barrel
//! rotation, airbrush wheel and eraser end, and its moves and presses, on the window's own
//! connection, when a pen is attached as the app starts and the compositor offers the protocol
//! ([`wayland_reader_wanted`]). [`reader_for`] chooses between the two.
//!
//! The mapping and the reader come from PhotoCraft's `crates/tablet` (`xi.rs` and `x11.rs`).
//! PhotoCraft maps the rotation to 0..360° and reads an axis a pen lacks as 0; here the middle of
//! the rotation's range is 0°, and an axis a pen lacks reads nothing.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::{HashMap, HashSet};

use craft::behavior::PointerSample;
use craft::ui::runtime::pen::PenSource;
use winit::raw_window_handle::RawWindowHandle;

/// The tilt of a valuator whose range does not fit in ±90 (so does not give degrees), at the ends
/// of its range.
pub(crate) const TILT_DEGREES: f64 = 60.0;

/// Valuator numbers from this one on are ignored (the protocol allows 65,535; tablets have fewer
/// than 16).
const MAX_AXES: u16 = 64;

/// Devices kept (a server could list thousands).
const MAX_DEVICES: usize = 256;

/// The XInput types of finger devices (`XI_TOUCHPAD` and `XI_TOUCHSCREEN`): xf86-input-evdev labels
/// a touchpad's or a touchscreen's pressure axis "Abs Pressure" too, and they are not pens.
const FINGER_TYPES: &[&str] = &["TOUCHPAD", "TOUCHSCREEN"];

/// Which pen axis a valuator carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AxisKind {
    Pressure,
    TiltX,
    TiltY,
    Rotation,
    Wheel,
}

impl AxisKind {
    /// The kind of the valuator labeled `label`, if it is one of a pen's.
    fn from_label(label: &str) -> Option<Self> {
        match label {
            "Abs Pressure" => Some(Self::Pressure),
            "Abs Tilt X" => Some(Self::TiltX),
            "Abs Tilt Y" => Some(Self::TiltY),
            "Abs Rotary Z" => Some(Self::Rotation),
            "Abs Wheel" => Some(Self::Wheel),
            _ => None,
        }
    }

    /// Where [`Pens`] keeps the last value of this axis.
    fn slot(self) -> usize {
        match self {
            Self::Pressure => 0,
            Self::TiltX => 1,
            Self::TiltY => 2,
            Self::Rotation => 3,
            Self::Wheel => 4,
        }
    }
}

/// A valuator of a pen: what it carries, its number in a raw event's valuator mask, and its range.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Axis {
    kind: AxisKind,
    number: u16,
    min: f64,
    max: f64,
}

impl Axis {
    /// A raw value of this valuator as a pressure of 0..1, a tilt in degrees (−90..90), a rotation
    /// in degrees (−180..180, the middle of the range at 0) or a wheel of 0..1. A value that is not
    /// a number is a mouse's pressure, 1, a tilt or rotation of 0, or a wheel half way.
    fn map(&self, v: f64) -> f32 {
        if !v.is_finite() {
            return match self.kind {
                AxisKind::Pressure => 1.0,
                AxisKind::Wheel => 0.5,
                _ => 0.0,
            };
        }
        let span = self.max - self.min;
        let unit = if span.is_finite() && span > 0.0 { (v - self.min) / span } else { v };
        let unit = unit.clamp(0.0, 1.0);
        match self.kind {
            AxisKind::Pressure | AxisKind::Wheel => unit as f32,
            AxisKind::TiltX | AxisKind::TiltY if self.min >= -90.0 && self.max <= 90.0 && span > 0.0 => v.clamp(-90.0, 90.0) as f32,
            AxisKind::TiltX | AxisKind::TiltY => ((unit * 2.0 - 1.0) * TILT_DEGREES) as f32,
            AxisKind::Rotation => ((unit - 0.5) * 360.0) as f32,
        }
    }
}

/// A pointer device the X server lists.
#[derive(Clone, Debug, PartialEq)]
struct Device {
    id: u16,
    /// The name the X server lists, so that another device under the same id compares unequal.
    name: String,
    /// The pen's valuators: a pen has a pressure valuator, a mouse, a touchpad or a touchscreen
    /// has none (and keeps none).
    axes: Vec<Axis>,
    /// The eraser end of a pen: its name or its XInput type contains "eraser", in any case.
    eraser: bool,
}

impl Device {
    /// From what the X server lists for the device: its name and each valuator's number, label,
    /// minimum and maximum (`XIQueryDevice`), and its XInput type (`ListInputDevices`).
    fn new(id: u16, name: &str, kind: Option<&str>, valuators: impl IntoIterator<Item = (u16, String, f64, f64)>) -> Self {
        let finger = kind.is_some_and(|k| FINGER_TYPES.contains(&k));
        let mut axes: Vec<Axis> = Vec::new();
        for (number, label, min, max) in valuators {
            // The first valuator of each kind.
            if let Some(kind) = AxisKind::from_label(&label)
                && number < MAX_AXES
                && !axes.iter().any(|a| a.kind == kind)
            {
                axes.push(Axis { kind, number, min, max });
            }
        }
        if finger || !axes.iter().any(|a| a.kind == AxisKind::Pressure) {
            axes.clear();
        }
        let eraser = [Some(name), kind].into_iter().flatten().any(|s| s.to_ascii_lowercase().contains("eraser"));
        Self { id, name: name.to_string(), axes, eraser }
    }

    /// The valuator of `kind`, if the device is a pen that has one.
    fn axis(&self, kind: AxisKind) -> Option<&Axis> {
        self.axes.iter().find(|a| a.kind == kind)
    }

    /// A pen: a device with a pressure valuator.
    fn is_pen(&self) -> bool {
        !self.axes.is_empty()
    }
}

/// What an input update means for the feed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Update {
    /// Nothing to publish, such as a device the last listing didn't have.
    Keep,
    /// The pressure, end, tilt and rotation of a pen, or `None` for another pointer.
    Set(Option<PointerSample>),
}

/// The pointer devices and the last pressure, tilt and rotation of each pen.
#[derive(Debug, Default)]
struct Pens {
    devices: HashMap<u16, Device>,
    last: HashMap<u16, [Option<f32>; 5]>,
    /// The pens an event has come from, for the log.
    heard: HashSet<u16>,
}

impl Pens {
    /// Replace the device list (at the start, and when devices come and go or change).
    /// A device keeps its last values only while it is listed unchanged: another device under the
    /// same id starts without them.
    fn set_devices(&mut self, devices: impl IntoIterator<Item = Device>) {
        let devices: HashMap<u16, Device> = devices.into_iter().take(MAX_DEVICES).map(|d| (d.id, d)).collect();
        let unchanged = |id: &u16| devices.get(id).is_some_and(|d| self.devices.get(id) == Some(d));
        self.last.retain(|id, _| unchanged(id));
        self.heard.retain(|id| unchanged(id));
        self.devices = devices;
    }

    /// The names of the pens listed, by device id, for the log.
    fn pen_names(&self) -> Vec<&str> {
        let mut pens: Vec<&Device> = self.devices.values().filter(|d| d.is_pen()).collect();
        pens.sort_by_key(|d| d.id);
        pens.into_iter().map(|d| d.name.as_str()).collect()
    }

    /// The pens listed, as the log line says it: under XWayland on a Wayland session this tells
    /// whether XWayland lists the pen at all (#5622).
    fn summary(&self) -> String {
        let names = self.pen_names();
        if names.is_empty() {
            "the X server lists no pen (a pointer device with an \"Abs Pressure\" valuator): a pen draws at full pressure".to_string()
        } else {
            format!("pens listed: {}", names.join(", "))
        }
    }

    /// The name of pen `id` when this is the first event from it since it was listed, for the log:
    /// it tells whether the pen's events reach the app at all.
    fn first_event(&mut self, id: u16) -> Option<&str> {
        let device = self.devices.get(&id).filter(|d| d.is_pen())?;
        self.heard.insert(id).then_some(device.name.as_str())
    }

    /// A raw motion or button event of device `id`, with the valuators that changed.
    fn handle(&mut self, id: u16, valuators: impl IntoIterator<Item = (u16, f64)>) -> Update {
        let Some(device) = self.devices.get(&id) else { return Update::Keep };
        if !device.is_pen() {
            return Update::Set(None);
        }
        let last = self.last.entry(id).or_default();
        for (number, v) in valuators {
            for axis in device.axes.iter().filter(|a| a.number == number) {
                if let Some(slot) = last.get_mut(axis.kind.slot()) {
                    *slot = Some(axis.map(v));
                }
            }
        }
        // An axis the pen has reads 0 until an event carries it; one it lacks reads nothing. The
        // wheel reads nothing until an event carries it: XWayland lists the axis for every pen.
        let value = |kind: AxisKind| device.axis(kind).map(|_| last.get(kind.slot()).copied().flatten().unwrap_or(0.0));
        // The valuators give degrees; the framework's samples are in radians.
        let tilt = value(AxisKind::TiltX).zip(value(AxisKind::TiltY)).map_or([0.0, 0.0], |(x, y)| [x.to_radians(), y.to_radians()]);
        let mut sample = PointerSample::new(value(AxisKind::Pressure).unwrap_or(0.0));
        sample.tilt = tilt;
        sample.rotation = value(AxisKind::Rotation).map_or(0.0, f32::to_radians);
        sample.eraser = device.eraser;
        sample.wheel = device.axis(AxisKind::Wheel).and_then(|_| last.get(AxisKind::Wheel.slot()).copied().flatten());
        Update::Set(Some(sample))
    }

    /// A raw event as the X server sends it: its valuator mask and the values of the valuators
    /// set in it. A pen's sample or another pointer's `None` goes into `pen`.
    fn raw_event(&mut self, pen: &PenSource, id: u16, mask: &[u32], values: &[f64]) {
        if let Some(name) = self.first_event(id) {
            log::info!("tablet: events arrive from the pen {name:?}");
        }
        if let Update::Set(sample) = self.handle(id, valuators(mask, values)) {
            pen.set(sample);
        }
    }
}

/// The values a raw event carries: the valuator numbers set in `mask` (32 to a word, lowest bit
/// first), each paired in order with one of `values`. Mask bits past the last value are ignored.
fn valuators<'a>(mask: &'a [u32], values: &'a [f64]) -> impl Iterator<Item = (u16, f64)> + 'a {
    let numbers = mask
        .iter()
        .enumerate()
        .flat_map(|(w, bits)| (0..32u32).filter(move |b| bits & (1 << b) != 0).map(move |b| w.saturating_mul(32).saturating_add(b as usize)));
    numbers.zip(values.iter().copied()).filter_map(|(n, v)| u16::try_from(n).ok().map(|n| (n, v)))
}

/// An X 32.32 fixed-point value.
fn fp3232(integral: i32, frac: u32) -> f64 {
    f64::from(integral) + f64::from(frac) / 4_294_967_296.0
}

/// Start reading pen pressure, tilt and rotation for a window on X11: the source the reader writes
/// into, or `None` (logged) when the X server can't be reached or has no XInput 2.1.
#[cfg(target_os = "linux")]
pub fn start() -> Option<PenSource> {
    let pen = PenSource::default();
    match x11::spawn(pen.clone()) {
        Ok(()) => Some(pen),
        Err(e) => {
            log::warn!("tablet pressure: {e}");
            None
        }
    }
}

/// Which pen reader a window gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reader {
    /// The XInput2 reader (`start`): an X11 window, XWayland included.
    X11,
    /// The framework's tablet v2 reader (`start_wayland`): a native Wayland window.
    Wayland,
    /// No reader: no window, or another window system.
    None,
}

/// The reader for the window whose handle is `window` (`None` without a window).
pub(crate) fn reader_for(window: Option<RawWindowHandle>) -> Reader {
    match window {
        Some(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)) => Reader::X11,
        Some(RawWindowHandle::Wayland(_)) => Reader::Wayland,
        _ => Reader::None,
    }
}

/// Whether a native Wayland window should try its tablet v2 reader: a pen is attached as the app
/// starts. The reader checks the protocol on the window's connection and logs startup errors.
/// A display-environment probe cannot decide this for a window opened through `WAYLAND_SOCKET`.
pub(crate) fn wayland_reader_wanted(pen: impl FnOnce() -> crate::xwayland::PenProbe) -> bool {
    match pen() {
        Ok(pen) => pen.is_some(),
        Err(e) => {
            log::warn!("tablet: can't look for a pen ({e}): the pen is not read through the compositor's tablet protocol");
            false
        }
    }
}

/// The runtime pairs a pass's pen readings across all its pointer moves. Native Wayland's
/// existing pointer events are a mouse's, so let those pass unchanged and drain the tablet on
/// an idle frame instead. Its bounded action queue keeps moves with their readings meanwhile.
/// A held mouse button also owns idle frames, so a pen hover cannot extend a mouse stroke.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct WaylandInput {
    mouse_buttons: Vec<egui::PointerButton>,
    /// Buttons delivered by the tablet, and where its last event placed the pointer.
    pen_buttons: Vec<egui::PointerButton>,
    pen_position: egui::Pos2,
    modifiers: egui::Modifiers,
    /// Mouse motion, releases, leave and focus loss still waiting in the runtime's input stages.
    mouse_pending: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pen_owns_pointer: bool,
}

#[cfg(any(target_os = "linux", test))]
impl WaylandInput {
    /// Publish an eventless lift only with a release that survives mouse-takeover filtering.
    /// A normal release keeps its lifted pose; a suppressed release leaves no queued reading.
    fn read_tablet(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        pen: &PenSource,
        events: &mut WaylandEvents,
        drain: impl FnOnce(&mut egui::RawInput),
    ) -> bool {
        if ctx.plugin_opt::<MouseAdmission>().is_none() {
            ctx.add_plugin(MouseAdmission(self.mouse_pending.clone()));
        }
        let mut state = Update::Keep;
        let repaint = self.read(raw, pen, |raw| state = events.read(ctx, raw, pen, drain));
        if let Update::Set(sample) = state
            && raw.events.iter().any(|e| matches!(e, egui::Event::PointerButton { pressed: false, .. }))
        {
            pen.set(sample);
        }
        repaint
    }

    /// Returns whether an idle frame should be requested to read the deferred tablet actions.
    fn read<R>(&mut self, raw: &mut egui::RawInput, pen: &PenSource, read: impl FnOnce(&mut egui::RawInput) -> R) -> bool {
        if raw.viewport_id != egui::ViewportId::ROOT {
            return false;
        }
        let settling = self.mouse_pending.load(std::sync::atomic::Ordering::Relaxed) > 0;
        let mut mouse = false;
        for event in &raw.events {
            match *event {
                egui::Event::PointerButton { button, pressed, modifiers, .. } => {
                    self.modifiers = modifiers;
                    mouse = true;
                    self.mouse_buttons.retain(|held| *held != button);
                    if pressed {
                        self.mouse_buttons.push(button);
                    }
                }
                egui::Event::PointerMoved(_) | egui::Event::PointerGone => mouse = true,
                egui::Event::ModifiersChanged(modifiers) => self.modifiers = modifiers,
                egui::Event::WindowFocused(false) => {
                    self.mouse_buttons.clear();
                    self.modifiers = egui::Modifiers::NONE;
                }
                _ => {}
            }
        }
        if !raw.focused {
            self.mouse_buttons.clear();
            self.modifiers = egui::Modifiers::NONE;
        }
        if mouse || settling || !self.mouse_buttons.is_empty() {
            // Clearing the sample alone leaves the runtime's contact held. Release it before
            // mouse input, at the pen's last position, even while its physical lift is queued.
            let releases = self.pen_buttons.drain(..).map(|button| egui::Event::PointerButton {
                pos: self.pen_position,
                button,
                pressed: false,
                modifiers: self.modifiers,
            });
            raw.events.splice(0..0, releases);
            self.mouse_pending.fetch_add(raw.events.iter().filter(|e| mouse_barrier_event(e)).count(), std::sync::atomic::Ordering::Relaxed);
            if mouse {
                self.pen_owns_pointer = false;
            }
            pen.set(None);
            // A held button waits for its release, without a continuous repaint loop.
            return self.mouse_buttons.is_empty();
        }
        let before = raw.events.len();
        let _ = read(raw);
        for event in raw.events.split_off(before) {
            match event {
                egui::Event::PointerMoved(pos) => {
                    self.pen_position = pos;
                    self.pen_owns_pointer = true;
                }
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    self.modifiers = modifiers;
                    self.pen_position = pos;
                    // A mouse takeover already released buttons no longer held by the pen.
                    // Keep their physical lifts from becoming a second runtime release.
                    if !pressed && !self.pen_buttons.contains(&button) {
                        continue;
                    }
                    self.pen_owns_pointer = true;
                    self.pen_buttons.retain(|held| *held != button);
                    if pressed {
                        self.pen_buttons.push(button);
                    }
                }
                egui::Event::PointerGone => {
                    self.pen_buttons.clear();
                    if !std::mem::take(&mut self.pen_owns_pointer) {
                        continue;
                    }
                }
                _ => {}
            }
            raw.events.push(event);
        }
        false
    }
}

/// Track the pointer events that survive modal press filtering. A held mouse button already
/// blocks the pen; after it lifts, its queued release keeps the pen blocked until admission.
/// Focus loss also ends the held-button guard, so it must pass the stages before the pen resumes.
/// Counting presses too would wait forever for a press the sampler deliberately discards.
#[cfg(any(target_os = "linux", test))]
fn mouse_barrier_event(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::PointerMoved(_)
            | egui::Event::PointerButton { pressed: false, .. }
            | egui::Event::PointerGone
            | egui::Event::WindowFocused(false)
    )
}

/// Runs after the runtime processes the pass's staged input in its begin hook.
/// Acknowledgments follow actual admission through both the press and keyboard stages.
#[cfg(any(target_os = "linux", test))]
struct MouseAdmission(std::sync::Arc<std::sync::atomic::AtomicUsize>);

#[cfg(any(target_os = "linux", test))]
impl egui::Plugin for MouseAdmission {
    fn debug_name(&self) -> &'static str {
        "vectorcraft.mouse_admission"
    }

    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        if ctx.viewport_id() != egui::ViewportId::ROOT {
            return;
        }
        if craft::ui::runtime::frame::window_input(ctx) == craft::ui::runtime::frame::WindowInput::Dropped {
            self.0.store(0, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        // These events survive in egui's post-stage input even when another viewport's modal
        // clears pass_events. Deferred events appear here only in the pass that processes them.
        let admitted = ctx.input(|input| input.events.iter().filter(|event| mouse_barrier_event(event)).count());
        let _ = self
            .0
            .try_update(std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed, |pending| Some(pending.saturating_sub(admitted)));
    }
}

/// Readings and events from one tablet drain. Keep them together until the runtime admits
/// them: its first press ends the pass, including for a barrel button or a short tap.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct WaylandEvents {
    readings: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<Option<PointerSample>>>>,
    pending: std::collections::VecDeque<WaylandEvent>,
    /// The pose attached to subsequent buttons, even after a mouse pass clears the shared feed.
    sample: Option<PointerSample>,
}

#[cfg(any(target_os = "linux", test))]
enum WaylandEvent {
    Reading(Option<PointerSample>),
    /// A lift or shutdown update without a move, never queued as a move reading.
    State(Option<PointerSample>),
    Input(egui::Event),
}

#[cfg(any(target_os = "linux", test))]
impl WaylandEvents {
    fn sink(&self) -> impl Fn(Option<craft::tablet::Sample>) + Send + Sync + 'static {
        let readings = self.readings.clone();
        move |sample| readings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push_back(sample.map(vectorcraft_ui_egui::stylus::reading))
    }

    /// Returns the lift state for publication after button releases have been filtered.
    fn read(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, pen: &PenSource, drain: impl FnOnce(&mut egui::RawInput)) -> Update {
        if self.pending.is_empty() {
            let before = raw.events.len();
            drain(raw);
            let mut readings = self.readings.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            for event in raw.events.drain(before..) {
                // The reader calls the sink once per move and leave, before adding that event.
                if matches!(event, egui::Event::PointerMoved(_) | egui::Event::PointerGone)
                    && let Some(sample) = readings.pop_front()
                {
                    self.pending.push_back(WaylandEvent::Reading(sample));
                }
                self.pending.push_back(WaylandEvent::Input(event));
            }
            // A lift or a stopped reader can clear the feed after its last event.
            for sample in readings.drain(..) {
                let release = sample.filter(|s| s.pressure == 0.0).and_then(|_| {
                    self.pending.iter().rposition(|event| {
                        matches!(event, WaylandEvent::Input(egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. }))
                    })
                });
                if let Some(release) = release {
                    self.pending.insert(release + 1, WaylandEvent::State(sample));
                } else {
                    self.pending.push_back(WaylandEvent::State(sample));
                }
            }
        }
        let mut moved = false;
        let mut published = false;
        let mut state = Update::Keep;
        while let Some(event) = self.pending.pop_front() {
            match event {
                WaylandEvent::State(sample) => {
                    self.sample = sample;
                    state = Update::Set(sample);
                    // PenSource::set(Some(_)) queues a move reading even on an eventless pass.
                    // Retain the lifted pose, but clear live contact until read_tablet confirms
                    // a release remains to drain this update in the same pass.
                    pen.set(None);
                    published = false;
                }
                WaylandEvent::Reading(sample) => {
                    // The runtime drops zero-pressure readings from a batch with contact.
                    // Keep hover and leave in a separate pass so its move count still matches.
                    if moved && sample.map(|s| s.pressure > 0.0) != self.sample.map(|s| s.pressure > 0.0) {
                        self.pending.push_front(WaylandEvent::Reading(sample));
                        break;
                    }
                    self.sample = sample;
                    pen.set(sample);
                    published = true;
                }
                WaylandEvent::Input(event) => {
                    // Actual tablet input confirms the reader started. A missing protocol or
                    // startup failure must leave the application's viewport policy unchanged.
                    if matches!(event, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }) {
                        ctx.set_embed_viewports(true);
                    }
                    let press = matches!(event, egui::Event::PointerButton { pressed: true, .. });
                    if press && !published {
                        // A barrel press can defer the tip to another pass. Restore its pose
                        // only when admitted, keeping intervening mouse passes free of pen input.
                        pen.set(self.sample);
                    }
                    moved |= matches!(event, egui::Event::PointerMoved(_));
                    raw.events.push(event);
                    if press {
                        break;
                    }
                }
            }
        }
        if !self.pending.is_empty() {
            ctx.request_repaint();
        }
        state
    }
}

/// The pen of a native Wayland window ([`WaylandPenStart::start`]): the framework's reader, which
/// adds the pen's moves and presses to the main window's input ([`Self::raw_input_hook`]). Dropping
/// it stops the reader.
pub(crate) struct WaylandPen {
    #[cfg(target_os = "linux")]
    tablet: craft::tablet::egui::Tablet,
    #[cfg(target_os = "linux")]
    input: WaylandInput,
    #[cfg(target_os = "linux")]
    events: WaylandEvents,
    #[cfg(target_os = "linux")]
    pen: PenSource,
}

impl WaylandPen {
    /// Adds queued pen moves and presses when the mouse no longer owns the pointer, each move's
    /// reading written into the pen source before it. `eframe::App::raw_input_hook` calls it
    /// before the frame reads its input.
    pub(crate) fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(target_os = "linux")]
        if self.input.read_tablet(ctx, raw, &self.pen, &mut self.events, |raw| self.tablet.raw_input_hook(ctx, raw)) {
            ctx.request_repaint();
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (ctx, raw);
    }
}

/// The tablet v2 reader of a native Wayland window, made with its pen source before the runtime is
/// installed (`start_wayland`) and started after it ([`Self::start`]).
pub(crate) struct WaylandPenStart {
    #[cfg(target_os = "linux")]
    window: std::sync::Arc<winit::window::Window>,
    #[cfg(target_os = "linux")]
    pen: PenSource,
}

impl WaylandPenStart {
    /// Starts the framework's tablet v2 reader, writing each reading into the pen source
    /// `start_wayland` returned. Call it after the runtime is installed on `ctx`: the reader adds
    /// a plugin that reads the cursor of each frame, and it reads the cursor the runtime sets only
    /// when it runs after the runtime's plugin. When the reader cannot start, it logs why and
    /// writes nothing. The pen then reaches the window only where the compositor turns it into
    /// pointer input, and the viewport policy stays unchanged. The first pen motion or button
    /// event over the main window confirms startup before embedding the other windows.
    /// Until then, a pen over a native floating panel cannot reach it.
    ///
    /// While the reader runs, the compositor moves no pointer for the pen over any of the app's
    /// windows, and the reader gives the pen's moves and presses to the main window only. So the
    /// app draws its other windows (floating panels and document windows, dialogs) inside the main
    /// window, where the pen reaches them.
    pub(crate) fn start(self, ctx: &egui::Context) -> WaylandPen {
        #[cfg(target_os = "linux")]
        {
            let events = WaylandEvents::default();
            let input = WaylandInput::default();
            ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
            // Capture readings without publishing them until their events reach the runtime.
            let options = craft::tablet::egui::Options::new("vectorcraft").frame_force(false).sink(events.sink());
            WaylandPen { tablet: craft::tablet::egui::Tablet::start(ctx, Some(self.window), options), input, events, pen: self.pen }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = ctx;
            WaylandPen {}
        }
    }
}

/// The pen source of the native Wayland `window`, which the host shares with the runtime, and the
/// reader that writes into it, which the host starts once the runtime is installed
/// ([`WaylandPenStart::start`]).
#[cfg(target_os = "linux")]
pub fn start_wayland(window: std::sync::Arc<winit::window::Window>) -> (PenSource, WaylandPenStart) {
    let pen = PenSource::default();
    (pen.clone(), WaylandPenStart { window, pen })
}

#[cfg(target_os = "linux")]
mod x11 {
    use std::collections::HashMap;

    use craft::ui::runtime::pen::PenSource;
    use x11rb::connection::{Connection as _, RequestConnection as _};
    use x11rb::protocol::Event;
    use x11rb::protocol::xinput::{self, ConnectionExt as _, DeviceClassData, DeviceType, XIEventMask};
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::rust_connection::RustConnection;

    use super::{Device, MAX_AXES, MAX_DEVICES, Pens, fp3232};

    /// `XIAllDevices`: every device, the slave devices that name a pen included.
    const ALL_DEVICES: u16 = 0;

    /// Connect to `$DISPLAY` (the display winit opened the window on), check for XInput 2.1 (raw
    /// events for every client that selects them), select the raw events, and read them on a
    /// thread of its own until the connection closes.
    pub fn spawn(pen: PenSource) -> Result<(), String> {
        let (conn, screen) = RustConnection::connect(None).map_err(|e| format!("can't connect to the X server: {e}"))?;
        let root = conn.setup().roots.get(screen).map(|s| s.root).ok_or_else(|| format!("X screen {screen} not found"))?;
        let version =
            conn.xinput_xi_query_version(2, 2).map_err(|e| e.to_string())?.reply().map_err(|e| format!("the X server has no XInput 2: {e}"))?;
        if (version.major_version, version.minor_version) < (2, 1) {
            return Err(format!("the X server has XInput {}.{}, and raw events need 2.1", version.major_version, version.minor_version));
        }
        let mask = XIEventMask::RAW_MOTION
            | XIEventMask::RAW_BUTTON_PRESS
            | XIEventMask::RAW_BUTTON_RELEASE
            | XIEventMask::HIERARCHY
            | XIEventMask::DEVICE_CHANGED;
        conn.xinput_xi_select_events(root, &[xinput::EventMask { deviceid: ALL_DEVICES, mask: vec![mask] }])
            .map_err(|e| e.to_string())?
            .check()
            .map_err(|e| format!("XISelectEvents failed: {e}"))?;
        let mut pens = Pens::default();
        pens.set_devices(query_devices(&conn));
        log::info!("tablet: {}", pens.summary());
        std::thread::Builder::new()
            .name("vectorcraft-tablet-x11".into())
            .spawn(move || run(&conn, &mut pens, &pen))
            .map(drop)
            .map_err(|e| format!("can't start the tablet thread: {e}"))
    }

    fn run(conn: &RustConnection, pens: &mut Pens, pen: &PenSource) {
        // A connection error (the display went away) ends the loop; an event that x11rb cannot
        // parse is skipped, and `Pens` bounds what the rest can hold.
        while let Ok(raw) = conn.wait_for_raw_event() {
            let event = match conn.parse_event(&raw) {
                Ok(event) => event,
                Err(e) => {
                    log::debug!("tablet: skipped an event x11rb cannot parse: {e}");
                    continue;
                }
            };
            match event {
                Event::XinputRawMotion(e) | Event::XinputRawButtonPress(e) | Event::XinputRawButtonRelease(e) => {
                    let values: Vec<f64> = e.axisvalues.iter().map(|v| fp3232(v.integral, v.frac)).collect();
                    pens.raw_event(pen, e.deviceid, &e.valuator_mask, &values);
                }
                Event::XinputHierarchy(_) | Event::XinputDeviceChanged(_) => {
                    let before = pens.summary();
                    pens.set_devices(query_devices(conn));
                    let after = pens.summary();
                    if after != before {
                        log::info!("tablet: {after}");
                    }
                }
                _ => {}
            }
        }
    }

    /// The slave pointer devices with their names and pen valuators (none on any error).
    fn query_devices(conn: &RustConnection) -> Vec<Device> {
        let Ok(reply) = conn.xinput_xi_query_device(ALL_DEVICES).map_err(drop).and_then(|c| c.reply().map_err(drop)) else { return Vec::new() };
        let kinds = device_kinds(conn);
        let mut out = Vec::new();
        for info in reply.infos.iter().take(MAX_DEVICES) {
            if info.type_ != DeviceType::SLAVE_POINTER && info.type_ != DeviceType::FLOATING_SLAVE {
                continue;
            }
            let valuators = info.classes.iter().take(usize::from(MAX_AXES)).filter_map(|c| match &c.data {
                DeviceClassData::Valuator(v) => {
                    let label = atom_name(conn, v.label)?;
                    Some((v.number, label, fp3232(v.min.integral, v.min.frac), fp3232(v.max.integral, v.max.frac)))
                }
                _ => None,
            });
            let name = String::from_utf8_lossy(&info.name);
            out.push(Device::new(info.deviceid, &name, kinds.get(&info.deviceid).map(String::as_str), valuators.collect::<Vec<_>>()));
        }
        out
    }

    /// Each device's XInput type name, by device id (none on any error).
    fn device_kinds(conn: &RustConnection) -> HashMap<u16, String> {
        let Ok(reply) = conn.xinput_list_input_devices().map_err(drop).and_then(|c| c.reply().map_err(drop)) else { return HashMap::new() };
        reply.devices.iter().take(MAX_DEVICES).filter_map(|d| Some((u16::from(d.device_id), atom_name(conn, d.device_type)?))).collect()
    }

    fn atom_name(conn: &RustConnection, atom: u32) -> Option<String> {
        if atom == 0 {
            return None;
        }
        let reply = conn.get_atom_name(atom).ok()?.reply().ok()?;
        Some(String::from_utf8_lossy(&reply.name).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The valuators of a Wacom pen as the X server lists them: x and y, pressure from 0 to
    /// 65,535, tilt in degrees, and an Art Pen's barrel rotation.
    fn pen_valuators() -> Vec<(u16, String, f64, f64)> {
        vec![
            (0, "Abs X".to_string(), 0.0, 44704.0),
            (1, "Abs Y".to_string(), 0.0, 27940.0),
            (2, "Abs Pressure".to_string(), 0.0, 65535.0),
            (3, "Abs Tilt X".to_string(), -64.0, 63.0),
            (4, "Abs Tilt Y".to_string(), -64.0, 63.0),
            (5, "Abs Rotary Z".to_string(), -900.0, 899.0),
        ]
    }

    fn pen(id: u16) -> Device {
        Device::new(id, "Wacom Intuos Pro M Pen stylus", Some("STYLUS"), pen_valuators())
    }

    fn mouse(id: u16) -> Device {
        Device::new(id, "Logitech USB Optical Mouse", Some("MOUSE"), [(0, "Rel X".to_string(), -1.0, -1.0), (1, "Rel Y".to_string(), -1.0, -1.0)])
    }

    /// A reading as the reader gives it: tilt and rotation in radians.
    fn reading(pressure: f32, eraser: bool, tilt: [f32; 2], rotation: f32, wheel: Option<f32>) -> PointerSample {
        let mut sample = PointerSample::new(pressure);
        sample.eraser = eraser;
        sample.tilt = tilt;
        sample.rotation = rotation;
        sample.wheel = wheel;
        sample
    }

    #[test]
    fn the_mask_pairs_valuator_numbers_with_values() {
        let v: Vec<_> = valuators(&[0b10_0101, 1], &[1.0, 2.0, 3.0, 4.0]).collect();
        assert_eq!(v, vec![(0, 1.0), (2, 2.0), (5, 3.0), (32, 4.0)]);
        // Fewer values than mask bits (malformed): the values that are there.
        assert_eq!(valuators(&[u32::MAX; 4], &[7.0]).count(), 1);
        assert_eq!(valuators(&[], &[7.0]).count(), 0);
    }

    #[test]
    fn a_device_with_an_abs_pressure_valuator_is_a_pen() {
        assert_eq!(pen(9).axis(AxisKind::Pressure), Some(&Axis { kind: AxisKind::Pressure, number: 2, min: 0.0, max: 65535.0 }));
        assert_eq!(pen(9).axes.len(), 4, "pressure, tilt and rotation");
        assert!(!mouse(12).is_pen());
        let pad = Device::new(13, "Wacom Intuos Pro M Pad pad", Some("PAD"), [(5, "Abs Wheel".to_string(), 0.0, 71.0)]);
        assert!(!pad.is_pen() && pad.axes.is_empty(), "a tablet's pad is no pen");
        let far = Device::new(14, "", Some("STYLUS"), [(MAX_AXES, "Abs Pressure".to_string(), 0.0, 1.0)]);
        assert!(!far.is_pen(), "valuator numbers past the limit are ignored");
        let tilt_only = Device::new(14, "", Some("STYLUS"), [(3, "Abs Tilt X".to_string(), -64.0, 63.0), (4, "Abs Tilt Y".to_string(), -64.0, 63.0)]);
        assert!(!tilt_only.is_pen() && tilt_only.axes.is_empty(), "no pressure, no pen");
        // The types libinput and XWayland give pens, and a device whose type wasn't listed.
        for kind in [Some("TABLET"), Some("ERASER"), Some("xwayland-tablet stylus"), None] {
            assert!(Device::new(15, "", kind, pen_valuators()).is_pen(), "{kind:?}");
        }
        // xf86-input-evdev labels a touchpad's and a touchscreen's finger pressure "Abs Pressure".
        for kind in ["TOUCHPAD", "TOUCHSCREEN"] {
            assert!(Device::new(16, "", Some(kind), pen_valuators()).axes.is_empty(), "{kind}");
        }
    }

    /// The eraser end of a pen is a device of its own, whose name or XInput type contains
    /// "eraser", as xf86-input-wacom, xf86-input-libinput and XWayland list it.
    #[test]
    fn an_eraser_device_is_named_so() {
        let erasers = [
            ("Wacom Intuos Pro M Pen eraser", Some("ERASER")),
            ("HUION Kamvas Pen Eraser (0x1)", Some("ERASER")),
            ("xwayland-tablet eraser:16", Some("xwayland-tablet eraser")),
            ("Wacom Intuos Pro M Pen eraser", None),
            ("Tablet Pen (0x2)", Some("ERASER")),
        ];
        for (name, kind) in erasers {
            let d = Device::new(10, name, kind, pen_valuators());
            assert!(d.eraser && d.is_pen(), "{name} ({kind:?})");
        }
        let tips = [
            ("Wacom Intuos Pro M Pen stylus", Some("STYLUS")),
            ("HUION Kamvas Pen Pen (0x1)", Some("STYLUS")),
            ("xwayland-tablet stylus:16", Some("xwayland-tablet stylus")),
            ("Logitech USB Optical Mouse", Some("MOUSE")),
            ("", None),
        ];
        for (name, kind) in tips {
            assert!(!Device::new(9, name, kind, pen_valuators()).eraser, "{name} ({kind:?})");
        }
    }

    #[test]
    fn the_eraser_device_sets_the_eraser_end() {
        let mut pens = Pens::default();
        pens.set_devices([pen(9), Device::new(10, "Wacom Intuos Pro M Pen eraser", Some("ERASER"), pen_valuators()), mouse(12)]);
        let pen = PenSource::default();
        let end = || pen.current().map(|s| (s.eraser, s.pressure));
        pens.raw_event(&pen, 9, &[0b100], &[32767.5]);
        assert_eq!(pens.handle(9, []), Update::Set(Some(reading(0.5, false, [0.0, 0.0], 0.0, None))));
        assert_eq!(end(), Some((false, 0.5)));
        // Turned over, the pen hovers with its eraser end: the eraser device's first event, with
        // no pressure yet.
        pens.raw_event(&pen, 10, &[0b1], &[100.0]);
        assert_eq!(pens.handle(10, []), Update::Set(Some(reading(0.0, true, [0.0, 0.0], 0.0, None))));
        assert_eq!(end(), Some((true, 0.0)));
        pens.raw_event(&pen, 10, &[0b100], &[65535.0]);
        assert_eq!(end(), Some((true, 1.0)));
        // Back to the tip, with the tip's own last pressure.
        pens.raw_event(&pen, 9, &[0b1], &[200.0]);
        assert_eq!(end(), Some((false, 0.5)));
        // A mouse: no pen end.
        pens.raw_event(&pen, 12, &[0b1], &[3.0]);
        assert_eq!(end(), None);
    }

    /// #764: a pen's tilt goes into the source in radians and its barrel rotation as a turn, the
    /// middle of the valuator's range at 0; a pen without those valuators reads neither.
    #[test]
    fn a_pens_tilt_and_rotation_go_into_the_feed() {
        let mut pens = Pens::default();
        let pressure_only = Device::new(10, "", Some("STYLUS"), pen_valuators().into_iter().take(3));
        let one_tilt = Device::new(11, "", Some("STYLUS"), pen_valuators().into_iter().take(4));
        pens.set_devices([pen(9), pressure_only, one_tilt, mouse(12)]);
        let pen_source = PenSource::default();
        // Pressure, tilt x, tilt y and rotation: valuators 2 to 5.
        pens.raw_event(&pen_source, 9, &[0b11_1100], &[32767.5, -30.0, 45.0, 0.0]);
        let sample = pen_source.current().unwrap();
        assert_eq!((sample.pressure, sample.tilt), (0.5, [(-30.0f32).to_radians(), 45.0f32.to_radians()]));
        assert!(sample.rotation < 0.2f32.to_radians(), "{sample:?}");
        // A quarter of the range back is a quarter turn back; the tilt stays as it was.
        pens.raw_event(&pen_source, 9, &[0b10_0000], &[-450.0]);
        let sample = pen_source.current().unwrap();
        assert_eq!(sample.tilt, [(-30.0f32).to_radians(), 45.0f32.to_radians()]);
        assert!((sample.rotation - (-90.0f32).to_radians()).abs() < 0.2f32.to_radians(), "{sample:?}");
        // A pen with no tilt or rotation valuators, or with one tilt valuator only, reads none.
        pens.raw_event(&pen_source, 10, &[0b100], &[65535.0]);
        assert_eq!(pen_source.current(), Some(reading(1.0, false, [0.0, 0.0], 0.0, None)));
        pens.raw_event(&pen_source, 11, &[0b1100], &[65535.0, 20.0]);
        assert_eq!(pen_source.current().map(|s| s.tilt), Some([0.0, 0.0]));
        // The mouse: none.
        pens.raw_event(&pen_source, 12, &[0b1], &[3.0]);
        assert_eq!(pen_source.current(), None);
        // A pen whose tilt and rotation no event has carried yet is upright and unturned.
        let mut fresh = Pens::default();
        fresh.set_devices([pen(9)]);
        assert_eq!(fresh.handle(9, [(2, 0.0)]), Update::Set(Some(reading(0.0, false, [0.0, 0.0], 0.0, None))));
    }

    /// An airbrush pen's "Abs Wheel" valuator goes into the feed as 0..1 of its range, once an
    /// event carries it; a pen that lists it but has not moved it reads no wheel, and a device
    /// without a pressure axis (a tablet pad's wheel) is not a pen.
    #[test]
    fn an_airbrush_wheel_goes_into_the_feed() {
        let mut valuators = pen_valuators();
        valuators.push((6, "Abs Wheel".to_string(), 0.0, 1023.0));
        let airbrush = Device::new(9, "Wacom Intuos Pro M Pen stylus", Some("STYLUS"), valuators);
        let pad = Device::new(13, "Wacom Intuos Pro M Pad pad", Some("PAD"), [(6, "Abs Wheel".to_string(), 0.0, 71.0)]);
        let mut pens = Pens::default();
        pens.set_devices([airbrush, pad, pen(10)]);
        let pen_source = PenSource::default();
        let wheel = || pen_source.current().and_then(|s| s.wheel);
        pens.raw_event(&pen_source, 9, &[0b100], &[32767.5]);
        assert_eq!(wheel(), None, "no event has carried the wheel yet");
        pens.raw_event(&pen_source, 9, &[0b100_0000], &[255.75]);
        assert_eq!(wheel(), Some(0.25));
        pens.raw_event(&pen_source, 9, &[0b100_0000], &[5000.0]);
        assert_eq!(wheel(), Some(1.0), "clamped to the range");
        pens.raw_event(&pen_source, 9, &[0b100], &[100.0]);
        assert_eq!(wheel(), Some(1.0), "kept while other valuators move");
        pens.raw_event(&pen_source, 13, &[0b100_0000], &[30.0]);
        assert_eq!(pen_source.current(), None, "the pad is not a pen");
        pens.raw_event(&pen_source, 10, &[0b100_0000], &[512.0]);
        assert_eq!(wheel(), None, "a pen without the valuator");
    }

    /// A device listed again unchanged keeps its last tilt and rotation; another device listed
    /// under the same id starts upright and unturned.
    #[test]
    fn a_device_replaced_under_the_same_id_starts_without_the_old_pose() {
        let mut pens = Pens::default();
        pens.set_devices([pen(9)]);
        pens.handle(9, [(3, -30.0), (4, 45.0), (5, -450.0)]);
        pens.set_devices([pen(9)]);
        let Update::Set(Some(sample)) = pens.handle(9, [(2, 0.0)]) else { panic!("no pen") };
        assert_eq!(sample.tilt, [(-30.0f32).to_radians(), 45.0f32.to_radians()]);
        let other = Device::new(9, "HUION Kamvas Pen Pen (0x1)", Some("STYLUS"), pen_valuators());
        pens.set_devices([other]);
        assert_eq!(pens.handle(9, [(2, 0.0)]), Update::Set(Some(reading(0.0, false, [0.0, 0.0], 0.0, None))));
    }

    /// Tilt valuators whose range does not fit in ±90 are scaled to ±60°.
    #[test]
    fn tilt_ranges_that_are_not_degrees_are_scaled() {
        let d = Device::new(
            1,
            "",
            None,
            [(2, "Abs Pressure".into(), 0.0, 1023.0), (3, "Abs Tilt X".into(), 0.0, 127.0), (4, "Abs Tilt Y".into(), -1000.0, 1000.0)],
        );
        let mut pens = Pens::default();
        pens.set_devices([d]);
        let Update::Set(Some(sample)) = pens.handle(1, [(3, 127.0), (4, -1000.0)]) else { panic!("no pen") };
        assert_eq!(sample.tilt, [60.0f32.to_radians(), (-60.0f32).to_radians()]);
    }

    #[test]
    fn a_pens_valuator_becomes_its_pressure_and_another_pointer_clears_it() {
        let mut pens = Pens::default();
        pens.set_devices([pen(9), mouse(12)]);
        let pen_source = PenSource::default();
        let pressure = || pen_source.current().map(|s| s.pressure);
        pens.raw_event(&pen_source, 9, &[0b101], &[100.0, 32767.5]);
        assert_eq!(pressure(), Some(0.5));
        // Raw events carry only the valuators that changed: a move without pressure keeps it.
        pens.raw_event(&pen_source, 9, &[0b1], &[200.0]);
        assert_eq!(pressure(), Some(0.5));
        pens.raw_event(&pen_source, 9, &[0b100], &[65535.0]);
        assert_eq!(pressure(), Some(1.0));
        // The mouse moves: no pen pressure until the pen moves again.
        pens.raw_event(&pen_source, 12, &[0b1], &[3.0]);
        assert_eq!(pressure(), None);
        pens.raw_event(&pen_source, 9, &[0b1], &[300.0]);
        assert_eq!(pressure(), Some(1.0), "the pen's last pressure");
        // A master device or one not listed yet changes nothing.
        pens.raw_event(&pen_source, 2, &[0b100], &[0.0]);
        assert_eq!(pressure(), Some(1.0));
        // A pen whose first event carries no pressure is hovering: it reads 0.
        pens.set_devices([pen(9), pen(10)]);
        pens.raw_event(&pen_source, 10, &[0b1], &[5.0]);
        assert_eq!(pressure(), Some(0.0));
    }

    #[test]
    fn hostile_device_data_gives_a_pressure_within_0_to_1() {
        let ranges = [(5.0, 5.0), (1.0, -1.0), (f64::NEG_INFINITY, f64::INFINITY), (f64::NAN, f64::NAN), (90.0, -90.0)];
        for (min, max) in ranges {
            let mut pens = Pens::default();
            let labels = ["Abs Pressure", "Abs Tilt X", "Abs Tilt Y", "Abs Rotary Z"];
            pens.set_devices([Device::new(1, "", None, (2..).zip(labels).map(|(n, l)| (n, l.to_string(), min, max)))]);
            for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, f64::MIN, -0.0, 1e300, 0.5] {
                let Update::Set(Some(s)) = pens.handle(1, (2..6).map(|n| (n, v))) else { panic!("{min}..{max}: {v} gave no pressure") };
                assert!((0.0..=1.0).contains(&s.pressure), "{min}..{max}: {v} gave {s:?}");
                let quarter = std::f32::consts::FRAC_PI_2 + 1e-6;
                assert!(s.tilt.iter().all(|t| t.abs() <= quarter), "{min}..{max}: {v} gave {s:?}");
                assert!(s.rotation.abs() <= std::f32::consts::PI + 1e-6, "{min}..{max}: {v} gave {s:?}");
            }
        }
        let mut pens = Pens::default();
        pens.set_devices((0..2000u16).map(|i| Device::new(i, "", None, [])));
        assert!(pens.devices.len() <= MAX_DEVICES, "the device list is bounded");
        // Values for valuators the pen doesn't have are ignored.
        pens.set_devices([pen(3)]);
        let Update::Set(Some(s)) = pens.handle(3, valuators(&[u32::MAX; 2048], &[0.5; 4096]).collect::<Vec<_>>()) else {
            panic!("the pen gave no pressure")
        };
        assert!(s.pressure < 0.001, "{}", s.pressure);
    }

    /// #5622: the log names the pens the X server lists (XWayland's included) and the first event
    /// from each, once, again after the pen is listed anew, and never for a mouse.
    #[test]
    fn the_log_names_the_pens_listed_and_the_first_event_from_each() {
        let stylus = Device::new(11, "xwayland-tablet stylus:16", Some("xwayland-tablet stylus"), pen_valuators());
        let eraser = Device::new(12, "xwayland-tablet eraser:16", Some("xwayland-tablet eraser"), pen_valuators());
        let mut pens = Pens::default();
        assert!(pens.summary().contains("lists no pen"), "{}", pens.summary());
        pens.set_devices([eraser.clone(), mouse(4), stylus.clone()]);
        assert_eq!(pens.summary(), "pens listed: xwayland-tablet stylus:16, xwayland-tablet eraser:16");
        assert_eq!(pens.first_event(11), Some("xwayland-tablet stylus:16"));
        assert_eq!(pens.first_event(11), None, "once");
        assert_eq!(pens.first_event(4), None, "a mouse");
        assert_eq!(pens.first_event(99), None, "a device not listed");
        // Listed again unchanged: still heard. Another device under the same id: heard anew.
        pens.set_devices([eraser.clone(), mouse(4), stylus]);
        assert_eq!(pens.first_event(11), None);
        pens.set_devices([eraser, mouse(4), pen(11)]);
        assert_eq!(pens.first_event(11), Some("Wacom Intuos Pro M Pen stylus"));
        // The events go into the feed as before.
        let source = PenSource::default();
        pens.raw_event(&source, 12, &[0b100], &[65535.0]);
        assert_eq!(source.current().map(|s| (s.eraser, s.pressure)), Some((true, 1.0)));
    }

    #[test]
    fn fixed_point_values() {
        assert_eq!(fp3232(3, 1 << 31), 3.5);
        assert_eq!(fp3232(-2, 0), -2.0);
    }

    /// An X11 window (XWayland included) gets the XInput2 reader and a native Wayland window gets
    /// the tablet v2 reader: the window opened through XWayland (Linux Display Server's X11 choice,
    /// or a pen attached) is an X11 window, and the one that stays on Wayland (no X display,
    /// `VECTORCRAFT_NATIVE_WAYLAND` without the X11 preference) is a Wayland window. No window,
    /// or another window system, gets none.
    #[test]
    fn each_window_system_gets_its_own_pen_reader() {
        use std::num::NonZeroU32;
        use std::ptr::NonNull;
        use winit::raw_window_handle::{WaylandWindowHandle, WebWindowHandle, XcbWindowHandle, XlibWindowHandle};
        let xcb = NonZeroU32::new(7).map(|w| RawWindowHandle::Xcb(XcbWindowHandle::new(w)));
        assert_eq!(reader_for(Some(RawWindowHandle::Xlib(XlibWindowHandle::new(7)))), Reader::X11);
        assert_eq!(reader_for(xcb), Reader::X11);
        let surface = NonNull::<std::ffi::c_void>::dangling();
        assert_eq!(reader_for(Some(RawWindowHandle::Wayland(WaylandWindowHandle::new(surface)))), Reader::Wayland);
        assert_eq!(reader_for(Some(RawWindowHandle::Web(WebWindowHandle::new(1)))), Reader::None);
        assert_eq!(reader_for(None), Reader::None);
    }

    /// An attached pen requests the reader regardless of display environment; the shared reader
    /// checks the actual window connection. No device or a failed device probe requests none.
    #[test]
    fn the_wayland_reader_tries_the_windows_connection_for_an_attached_pen() {
        assert!(wayland_reader_wanted(|| Ok(Some("Test pen".to_owned()))));
        assert!(!wayland_reader_wanted(|| Ok(None)), "no pen attached");
        assert!(!wayland_reader_wanted(|| Err("devices: denied".to_owned())), "the devices cannot be listed");
    }

    /// All channels stay with their moves across tip and barrel presses, releases, and leave.
    /// The real runtime must consume each prefix before the next prefix publishes its samples.
    #[test]
    fn wayland_events_keep_readings_with_moves_across_each_press() {
        use craft::behavior::PointerEvent;
        use craft::ui::runtime::pointer::with_pass_pointer;
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            let pen = PenSource::default();
            let mut events = WaylandEvents::default();
            let feed = events.sink();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            let at = egui::pos2(10.0, 20.0);
            let next = egui::pos2(30.0, 40.0);
            let contact = |pos, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
            let samples = [
                craft::tablet::Sample { pressure: 0.2, tilt: [0.1, -0.2], rotation: 0.3, wheel: Some(0.4), ..Default::default() },
                craft::tablet::Sample { pressure: 0.9, tilt: [0.5, -0.6], rotation: 0.7, wheel: Some(0.8), eraser: true },
            ];
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |raw| {
                feed(Some(samples[0]));
                feed(Some(samples[1]));
                feed(None);
                raw.events.extend([
                    egui::Event::PointerMoved(at),
                    contact(at, true),
                    egui::Event::PointerMoved(next),
                    contact(next, false),
                    contact(next, true),
                    contact(next, false),
                    egui::Event::PointerGone,
                ]);
            });
            assert_eq!(raw.events, [egui::Event::PointerMoved(at), contact(at, true)]);
            let mut seen = Vec::new();
            frames.frame(raw.events, |ui| {
                with_pass_pointer(ui.ctx(), |pass| {
                    seen.extend(pass.events.iter().filter_map(|e| match e {
                        PointerEvent::Moved { sample, .. } => *sample,
                        _ => None,
                    }));
                })
            });
            assert_eq!(seen, [vectorcraft_ui_egui::stylus::reading(samples[0])]);
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |_| panic!("finish the queued drain before reading more"));
            assert_eq!(raw.events, [egui::Event::PointerMoved(next), contact(next, false), contact(next, true)]);
            seen.clear();
            frames.frame(raw.events, |ui| {
                with_pass_pointer(ui.ctx(), |pass| {
                    seen.extend(pass.events.iter().filter_map(|e| match e {
                        PointerEvent::Moved { sample, .. } => *sample,
                        _ => None,
                    }));
                })
            });
            assert_eq!(seen, [vectorcraft_ui_egui::stylus::reading(samples[1])]);
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |_| panic!("cleanup belongs to the same drain"));
            assert_eq!(raw.events, [contact(next, false), egui::Event::PointerGone]);
            assert!(pen.current().is_none());
            frames.frame(raw.events, |_| {});
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |_| {});
            assert!(raw.events.is_empty(), "an idle or failed reader repeats no events");
            assert!(pen.current().is_none(), "cleanup cannot revive a sample on an idle frame");
        }
    }

    /// Hover and leave cannot change the readings of contact moves in the same drain.
    #[test]
    fn wayland_events_separate_contact_from_hover_and_leave() {
        use craft::behavior::PointerEvent;
        use craft::ui::runtime::pointer::with_pass_pointer;
        for tail in [Some(craft::tablet::Sample::default()), None] {
            let pen = PenSource::default();
            let mut events = WaylandEvents::default();
            let feed = events.sink();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |raw| {
                for (x, pressure) in [(10.0, 0.2), (20.0, 0.9)] {
                    feed(Some(craft::tablet::Sample { pressure, ..Default::default() }));
                    raw.events.push(egui::Event::PointerMoved(egui::pos2(x, 20.0)));
                }
                raw.events.push(egui::Event::PointerButton {
                    pos: egui::pos2(20.0, 20.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                });
                feed(tail);
                raw.events.push(if tail.is_some() { egui::Event::PointerMoved(egui::pos2(30.0, 20.0)) } else { egui::Event::PointerGone });
            });
            let mut seen = Vec::new();
            frames.frame(raw.events, |ui| {
                with_pass_pointer(ui.ctx(), |pass| {
                    seen.extend(pass.events.iter().filter_map(|event| match event {
                        PointerEvent::Moved { sample, .. } => sample.map(|s| s.pressure),
                        _ => None,
                    }));
                })
            });
            assert_eq!(seen, [0.2, 0.9], "contact moves retain their own pressure before hover or leave");
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |_| panic!("hover or leave is queued"));
            assert_eq!(pen.current(), tail.map(vectorcraft_ui_egui::stylus::reading));
            assert_eq!(raw.events.len(), 1, "hover or leave follows the contact pass");
            frames.frame(raw.events, |_| {});
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |_| {});
            assert!(raw.events.is_empty(), "an idle reader repeats nothing");
        }
    }

    /// A queued tip press keeps its pose even if a mouse pass clears the shared source.
    #[test]
    fn wayland_events_restore_a_deferred_press_after_mouse_takeover() {
        for takeover in [false, true] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let mut events = WaylandEvents::default();
            let feed = events.sink();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
            let at = egui::pos2(10.0, 20.0);
            let sample = craft::tablet::Sample { pressure: 0.7, eraser: true, ..Default::default() };
            let mut raw = egui::RawInput::default();
            input.read(&mut raw, &pen, |raw| {
                events.read(&frames.ctx, raw, &pen, |raw| {
                    feed(Some(sample));
                    raw.events.push(egui::Event::PointerMoved(at));
                    for button in [egui::PointerButton::Secondary, egui::PointerButton::Primary] {
                        raw.events.push(egui::Event::PointerButton { pos: at, button, pressed: true, modifiers: Default::default() });
                    }
                })
            });
            frames.frame(raw.events, |_| {});
            if takeover {
                let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(40.0, 50.0))], ..Default::default() };
                assert!(input.read(&mut raw, &pen, |_| panic!("the mouse owns this pass")));
                assert!(pen.current().is_none(), "the mouse must have no pen pose");
                frames.frame(raw.events, |_| {});
            }
            let mut raw = egui::RawInput::default();
            input.read(&mut raw, &pen, |raw| events.read(&frames.ctx, raw, &pen, |_| panic!("the tip press is queued")));
            assert!(matches!(raw.events.as_slice(), [egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: true, .. }]));
            assert_eq!(pen.current(), Some(vectorcraft_ui_egui::stylus::reading(sample)), "the tip press retains its original pose");
            frames.frame(raw.events, |ui| {
                craft::ui::runtime::pointer::with_pass_pointer(ui.ctx(), |pass| {
                    assert_eq!(
                        pass.frame.as_ref().and_then(|frame| frame.sample),
                        Some(vectorcraft_ui_egui::stylus::reading(sample)),
                        "the runtime admits the deferred tip as pen input"
                    );
                })
            });
            let mut raw = egui::RawInput::default();
            input.read(&mut raw, &pen, |raw| events.read(&frames.ctx, raw, &pen, |_| {}));
            assert!(raw.events.is_empty(), "a failed or idle reader cannot replay the press");
            events.read(&frames.ctx, &mut raw, &pen, |raw| {
                feed(None);
                raw.events.push(egui::Event::PointerGone);
            });
            frames.frame(raw.events, |_| {});
            let mut raw = egui::RawInput::default();
            events.read(&frames.ctx, &mut raw, &pen, |raw| {
                raw.events.push(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: Default::default(),
                })
            });
            assert!(pen.current().is_none(), "cleanup invalidates the retained pose before a later button");
        }
    }

    #[test]
    fn wayland_events_deliver_a_pressureless_lift_after_its_press() {
        let ctx = egui::Context::default();
        let mut input = WaylandInput::default();
        let pen = PenSource::default();
        let mut events = WaylandEvents::default();
        let feed = events.sink();
        let at = egui::pos2(10.0, 20.0);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut raw = egui::RawInput::default();
        input.read_tablet(&ctx, &mut raw, &pen, &mut events, |raw| {
            feed(Some(craft::tablet::Sample { pressure: 0.7, ..Default::default() }));
            raw.events.extend([egui::Event::PointerMoved(at), button(true), button(false)]);
            // The reader synthesizes a zero-pressure sample after a pressureless button-up.
            feed(Some(craft::tablet::Sample::default()));
        });
        assert!(pen.current().is_some_and(|s| s.pressure > 0.0), "the press keeps the tap's pressure");
        let mut raw = egui::RawInput::default();
        input.read_tablet(&ctx, &mut raw, &pen, &mut events, |_| panic!("the tap's release is still queued"));
        assert_eq!(raw.events, [button(false)]);
        assert!(pen.current().is_some_and(|s| s.pressure == 0.0), "a pressureless lift clears contact");
        let mut raw = egui::RawInput::default();
        input.read_tablet(&ctx, &mut raw, &pen, &mut events, |_| {});
        assert!(raw.events.is_empty(), "a failed or idle reader leaves the lift in effect");
        assert!(pen.current().is_some_and(|s| s.pressure == 0.0));
    }

    /// A final contact move followed by an eventless lift cannot lend a sample to the mouse.
    #[test]
    fn wayland_events_keep_eventless_lifts_out_of_later_mouse_motion() {
        use craft::behavior::PointerEvent;
        use craft::ui::runtime::pointer::with_pass_pointer;
        for tail in [Some(craft::tablet::Sample::default()), None] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let mut events = WaylandEvents::default();
            let feed = events.sink();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            let at = egui::pos2(10.0, 20.0);
            let next = egui::pos2(30.0, 40.0);
            let button =
                |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                feed(Some(craft::tablet::Sample { pressure: 0.3, ..Default::default() }));
                raw.events.extend([egui::Event::PointerMoved(at), button(true)]);
            });
            frames.frame(raw.events, |_| {});
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                feed(Some(craft::tablet::Sample { pressure: 0.8, ..Default::default() }));
                raw.events.extend([egui::Event::PointerMoved(next), button(false)]);
                feed(tail);
            });
            frames.frame(raw.events, |ui| {
                with_pass_pointer(ui.ctx(), |pass| {
                    assert!(
                        pass.events.iter().any(|e| matches!(e, PointerEvent::Moved { sample: Some(s), .. } if s.pressure == 0.8)),
                        "the last stroke move keeps its contact pressure"
                    );
                    assert!(pass.events.iter().any(|e| matches!(e, PointerEvent::Released { .. })), "the release reaches the runtime");
                })
            });
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| {});
            assert!(raw.events.is_empty(), "an idle or stopped reader adds no pointer event");
            frames.frame(raw.events, |_| {});
            let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(90.0, 100.0))], ..Default::default() };
            input.read(&mut raw, &pen, |_| panic!("the mouse owns this pass"));
            frames.frame(raw.events, |ui| {
                with_pass_pointer(ui.ctx(), |pass| {
                    assert!(
                        pass.events.iter().any(|e| matches!(e, PointerEvent::Moved { sample: None, .. })),
                        "the mouse has no queued lift reading"
                    );
                    assert!(pass.events.iter().all(|e| !matches!(e, PointerEvent::Moved { sample: Some(_), .. })));
                })
            });
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| raw.events.push(button(true)));
            assert_eq!(pen.current(), tail.map(vectorcraft_ui_egui::stylus::reading), "a later button gets the lifted pose or cleared reader state");
            frames.frame(raw.events, |_| {});
        }
    }

    /// A synthetic release replaces its physical release, while an uninterrupted press still
    /// gets its real release. Cleanup and a later press must work after either path.
    #[test]
    fn wayland_input_delivers_each_pen_release_once() {
        use craft::behavior::PointerEvent;
        use craft::ui::runtime::pointer::with_pass_pointer;
        for button in [
            egui::PointerButton::Primary,
            egui::PointerButton::Secondary,
            egui::PointerButton::Middle,
            egui::PointerButton::Extra1,
            egui::PointerButton::Extra2,
        ] {
            for takeover in [false, true] {
                let pen = PenSource::default();
                let mut input = WaylandInput::default();
                let mut events = WaylandEvents::default();
                let feed = events.sink();
                let mut frames = craft::ui::testing::Frames::uninstalled();
                craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
                let at = egui::pos2(10.0, 20.0);
                let contact = |pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() };
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                    feed(Some(craft::tablet::Sample { pressure: 0.6, ..Default::default() }));
                    raw.events.extend([egui::Event::PointerMoved(at), contact(true)]);
                });
                frames.frame(raw.events, |_| {});
                let mut releases = 0;
                let mut delivered = 0;
                if takeover {
                    let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(80.0, 90.0))], ..Default::default() };
                    input.read(&mut raw, &pen, |_| panic!("the mouse owns this pass"));
                    delivered += raw.events.iter().filter(|e| matches!(e, egui::Event::PointerButton { pressed: false, .. })).count();
                    frames.frame(raw.events, |ui| {
                        with_pass_pointer(ui.ctx(), |pass| {
                            releases += pass.events.iter().filter(|e| matches!(e, PointerEvent::Released { .. })).count();
                        })
                    });
                }
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                    raw.events.push(contact(false));
                    feed(Some(craft::tablet::Sample::default()));
                });
                delivered += raw.events.iter().filter(|e| matches!(e, egui::Event::PointerButton { pressed: false, .. })).count();
                frames.frame(raw.events, |ui| {
                    with_pass_pointer(ui.ctx(), |pass| {
                        releases += pass.events.iter().filter(|e| matches!(e, PointerEvent::Released { .. })).count();
                    })
                });
                assert_eq!(delivered, 1, "each raw button press ends with exactly one release");
                // Extra buttons remain raw input; the runtime emits gesture events for these three.
                if matches!(button, egui::PointerButton::Primary | egui::PointerButton::Secondary | egui::PointerButton::Middle) {
                    assert_eq!(releases, 1, "one gesture ends with exactly one release, including after mouse takeover");
                }
                assert_eq!(pen.current(), (!takeover).then(|| PointerSample::new(0.0)), "only a delivered release publishes its lifted pose");
                let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(100.0, 110.0))], ..Default::default() };
                input.read(&mut raw, &pen, |_| panic!("the mouse owns this pass"));
                frames.frame(raw.events, |ui| {
                    with_pass_pointer(ui.ctx(), |pass| {
                        assert!(
                            pass.events.iter().any(|e| matches!(e, PointerEvent::Moved { sample: None, .. })),
                            "the next mouse move has no lift reading"
                        );
                        assert!(pass.events.iter().all(|e| !matches!(e, PointerEvent::Moved { sample: Some(_), .. })));
                    })
                });
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                    feed(None);
                    raw.events.push(egui::Event::PointerGone);
                });
                assert!(raw.events.is_empty(), "reader cleanup preserves the mouse pointer after takeover");
                frames.frame(raw.events, |_| {});
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| {});
                assert!(raw.events.is_empty(), "a stopped reader repeats no release");
                frames.frame(raw.events, |_| {});
                for pressed in [true, false] {
                    let mut raw = egui::RawInput::default();
                    input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| raw.events.push(contact(pressed)));
                    assert_eq!(raw.events, [contact(pressed)], "a new contact is forwarded normally");
                    frames.frame(raw.events, |_| {});
                }
            }
        }
    }

    #[test]
    fn wayland_events_embed_windows_only_after_tablet_input() {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let pen = PenSource::default();
        let mut events = WaylandEvents::default();
        let mut raw = egui::RawInput::default();
        // Both an idle reader and a failed start produce no events. Neither changes the policy.
        events.read(&ctx, &mut raw, &pen, |_| {});
        assert!(!ctx.embed_viewports());
        // A reader that stops before any pen input can emit synthetic cleanup alone.
        events.read(&ctx, &mut raw, &pen, |raw| raw.events.push(egui::Event::PointerGone));
        assert!(!ctx.embed_viewports(), "cleanup is not proof of pen input");
        events.read(&ctx, &mut raw, &pen, |raw| raw.events.push(egui::Event::PointerMoved(egui::pos2(1.0, 2.0))));
        assert!(ctx.embed_viewports(), "tablet input must reach every panel");
        events.read(&ctx, &mut raw, &pen, |_| {});
        assert!(ctx.embed_viewports(), "an idle frame keeps the pen's reachable windows");
    }

    /// Mixed mouse/pen input uses separate runtime passes: no mouse move is removed and no
    /// mouse move consumes an interpolated pen reading. A pending tablet drain stands in for
    /// the reader's action queue, with its sink called only when those actions are drained.
    #[test]
    fn wayland_input_preserves_mouse_motion_and_pairs_pen_readings_on_the_next_frame() {
        use craft::behavior::PointerEvent;
        use craft::ui::runtime::pointer::with_pass_pointer;
        let pen = PenSource::default();
        let mut input = WaylandInput::default();
        let mut frames = craft::ui::testing::Frames::uninstalled();
        craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
        frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
        let mouse = egui::Event::PointerMoved(egui::pos2(1.0, 2.0));
        let modifiers = egui::Event::ModifiersChanged(egui::Modifiers::SHIFT);
        let pen_moves = [egui::Event::PointerMoved(egui::pos2(3.0, 4.0)), egui::Event::PointerMoved(egui::pos2(5.0, 6.0))];
        // A stale pen pose must not give the mouse pressure or switch to its eraser end.
        pen.set(Some(PointerSample::new(0.0)));
        frames.frame(vec![pen_moves[0].clone()], |_| {});
        let mut pending = Some(pen_moves.clone());
        let mut drain = |raw: &mut egui::RawInput| {
            if let Some(events) = pending.take() {
                pen.set(Some(PointerSample::new(0.2)));
                pen.set(Some(PointerSample::new(0.9)));
                raw.events.extend(events);
            }
        };
        let mut raw = egui::RawInput { events: vec![mouse.clone(), modifiers.clone(), mouse.clone()], ..Default::default() };
        assert!(input.read(&mut raw, &pen, &mut drain), "request a frame for the deferred pen");
        assert_eq!(raw.events, [mouse.clone(), modifiers, mouse], "all mouse input survives in order");
        assert!(pen.current().is_none(), "mouse input has no pen pose");
        let mut mouse_samples = Vec::new();
        frames.frame(raw.events, |ui| {
            with_pass_pointer(ui.ctx(), |pass| {
                mouse_samples.extend(pass.events.iter().filter_map(|e| match e {
                    PointerEvent::Moved { sample, .. } => Some(*sample),
                    _ => None,
                }));
            })
        });
        assert!(!mouse_samples.is_empty());
        assert!(mouse_samples.iter().all(Option::is_none), "mouse moves take no pen readings");
        let mut raw = egui::RawInput::default();
        assert!(!input.read(&mut raw, &pen, &mut drain));
        assert_eq!(raw.events, pen_moves, "the queued pen moves survive too");
        let mut pressures = Vec::new();
        frames.frame(raw.events, |ui| {
            with_pass_pointer(ui.ctx(), |pass| {
                pressures.extend(pass.events.iter().filter_map(|e| match e {
                    PointerEvent::Moved { sample, .. } => sample.map(|s| s.pressure),
                    _ => None,
                }));
            })
        });
        assert_eq!(pressures, [0.2, 0.9], "the mouse never participates in pen interpolation");
    }

    /// A tablet release may still be queued when the mouse takes over. End the delivered
    /// contact at its own last position before forwarding any mouse motion or press.
    #[test]
    fn wayland_input_releases_pen_contact_before_mouse_takeover() {
        use craft::behavior::PointerEvent;
        use craft::ui::runtime::pointer::with_pass_pointer;
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            for mouse_press in [false, true] {
                let pen = PenSource::default();
                let mut input = WaylandInput::default();
                let mut frames = craft::ui::testing::Frames::uninstalled();
                craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
                frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
                let start = egui::pos2(10.0, 20.0);
                let end = egui::pos2(30.0, 40.0);
                let mouse = egui::pos2(100.0, 200.0);
                let contact = |pos, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
                let mut raw = egui::RawInput::default();
                input.read(&mut raw, &pen, |raw| {
                    pen.set(Some(PointerSample::new(0.6)));
                    raw.events.extend([egui::Event::PointerMoved(start), contact(start, true)]);
                });
                frames.frame(raw.events, |_| {});
                let mut raw = egui::RawInput::default();
                input.read(&mut raw, &pen, |raw| {
                    pen.set(Some(PointerSample::new(0.7)));
                    raw.events.push(egui::Event::PointerMoved(end));
                });
                frames.frame(raw.events, |_| {});
                let mut mouse_events = vec![egui::Event::PointerMoved(mouse)];
                if mouse_press {
                    mouse_events.push(contact(mouse, true));
                }
                let mut raw = egui::RawInput { events: mouse_events.clone(), ..Default::default() };
                // The physical pen release is pending in the reader; mouse activity defers it.
                input.read(&mut raw, &pen, |_| panic!("tablet actions wait during mouse activity"));
                assert_eq!(raw.events[0], contact(end, false), "end the pen where it last drew");
                assert_eq!(&raw.events[1..], mouse_events, "the release precedes unchanged mouse input");
                frames.frame(raw.events, |ui| {
                    assert_eq!(ui.input(|i| i.pointer.button_down(button)), mouse_press, "only an actual mouse press can keep a button down");
                    with_pass_pointer(ui.ctx(), |pass| {
                        let release = pass.events.iter().position(|e| matches!(e, PointerEvent::Released { pos, .. } if *pos == end)).unwrap();
                        let movement = pass.events.iter().position(|e| matches!(e, PointerEvent::Moved { at, .. } if *at == mouse)).unwrap();
                        assert!(release < movement, "mouse movement cannot extend the pen stroke");
                        assert!(pass.events.iter().all(|e| !matches!(e, PointerEvent::Moved { sample: Some(_), .. })));
                    });
                });
                let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(mouse)], ..Default::default() };
                input.read(&mut raw, &pen, |_| panic!("the mouse still owns the pointer"));
                assert_eq!(raw.events, [egui::Event::PointerMoved(mouse)], "the pen ends only once");
            }
        }
    }

    #[test]
    fn wayland_input_releases_each_held_pen_button_but_not_lifted_buttons() {
        let pen = PenSource::default();
        let mut input = WaylandInput::default();
        let at = egui::pos2(10.0, 20.0);
        let button = |button, pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() };
        let mut raw = egui::RawInput::default();
        input.read(&mut raw, &pen, |raw| {
            raw.events.extend([
                button(egui::PointerButton::Primary, true),
                button(egui::PointerButton::Secondary, true),
                button(egui::PointerButton::Middle, true),
                button(egui::PointerButton::Middle, false),
            ]);
        });
        let mouse = egui::Event::PointerMoved(egui::pos2(100.0, 200.0));
        let mut raw = egui::RawInput { events: vec![mouse.clone()], ..Default::default() };
        input.read(&mut raw, &pen, |_| panic!("the mouse owns this frame"));
        assert_eq!(raw.events, [button(egui::PointerButton::Primary, false), button(egui::PointerButton::Secondary, false), mouse]);
        input.mouse_pending.store(0, std::sync::atomic::Ordering::Relaxed);
        // The actual deferred releases and reader cleanup must not leave stale ownership.
        let mut raw = egui::RawInput::default();
        input.read(&mut raw, &pen, |raw| {
            raw.events.extend([button(egui::PointerButton::Primary, false), button(egui::PointerButton::Secondary, false), egui::Event::PointerGone]);
        });
        assert!(raw.events.is_empty(), "physical lifts and leave cannot disturb the mouse after takeover");
        let mut raw = egui::RawInput { events: vec![button(egui::PointerButton::Primary, true)], ..Default::default() };
        input.read(&mut raw, &pen, |_| panic!("the mouse owns this frame"));
        assert_eq!(raw.events, [button(egui::PointerButton::Primary, true)], "the next mouse press gets no stale pen release");
    }

    #[test]
    fn wayland_input_keeps_pen_hover_out_of_a_mouse_drag_through_release() {
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let at = egui::pos2(10.0, 20.0);
            let press = |pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() };
            // Pen hover is pending on every frame, including frames with no mouse motion.
            for (events, repaint_needed) in [
                (vec![press(true)], false),
                (vec![], false),
                (vec![egui::Event::PointerMoved(at)], false),
                (vec![egui::Event::PointerGone], false),
                (vec![], false),
                (vec![egui::Event::PointerMoved(at), press(false)], true),
            ] {
                let mut raw = egui::RawInput { events: events.clone(), ..Default::default() };
                let mut read = false;
                let repaint = input.read(&mut raw, &pen, |raw| {
                    read = true;
                    raw.events.push(egui::Event::PointerMoved(egui::pos2(99.0, 99.0)));
                });
                assert!(!read, "a pen hover cannot redirect a held mouse or its release");
                assert_eq!(raw.events, events, "mouse moves and buttons survive unchanged");
                assert_eq!(repaint, repaint_needed, "only the release needs an idle repaint");
                input.mouse_pending.store(0, std::sync::atomic::Ordering::Relaxed);
            }
            let mut raw = egui::RawInput::default();
            let mut read = false;
            input.read(&mut raw, &pen, |_| read = true);
            assert!(read, "after release the queued pen can move");
        }
    }

    #[test]
    fn wayland_input_waits_for_mouse_clicks_held_by_the_runtime() {
        let pen = PenSource::default();
        let mut input = WaylandInput::default();
        let mut frames = craft::ui::testing::Frames::uninstalled();
        craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
        frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
        let at = egui::pos2(10.0, 20.0);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut raw = egui::RawInput { events: vec![button(true), button(false), button(true), button(false)], ..Default::default() };
        assert!(input.read(&mut raw, &pen, |_| panic!("the mouse owns the frame")));
        frames.frame(raw.events, |_| {});
        // The runtime admits one press per frame and holds the events after it for later frames.
        for _ in 0..2 {
            let mut raw = egui::RawInput::default();
            assert!(input.read(&mut raw, &pen, |_| panic!("the runtime still holds mouse events")));
            frames.frame(raw.events, |ui| {
                craft::ui::runtime::pointer::with_pass_pointer(ui.ctx(), |pass| {
                    assert!(pass.events.iter().all(|e| !matches!(e, craft::behavior::PointerEvent::Moved { sample: Some(_), .. })));
                });
            });
        }
        let mut raw = egui::RawInput::default();
        let mut read = false;
        input.read(&mut raw, &pen, |_| read = true);
        assert!(read);
        frames.frame(raw.events, |ui| {
            craft::ui::runtime::pointer::with_pass_pointer(ui.ctx(), |pass| assert!(pass.events.is_empty(), "all mouse events were consumed"));
        });
    }

    /// A release followed by Escape defers later mouse motion in the key stage, even after a long hold.
    #[test]
    fn wayland_input_waits_for_keyboard_deferred_mouse_motion() {
        use craft::ui::contract::Show as _;
        use craft::ui::runtime::pointer::with_pass_pointer;
        for escape in [false, true] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let mut events = WaylandEvents::default();
            let feed = events.sink();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
            let mut rect = egui::Rect::NOTHING;
            frames.frame(vec![], |ui| rect = craft::ui::buttons::Button::new("Hold").show(ui).response.rect);
            let at = rect.center();
            let mouse = at + egui::vec2(2.0, 2.0);
            let button =
                |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for raw_events in [vec![egui::Event::PointerMoved(at), button(true)], vec![], vec![]] {
                let mut raw = egui::RawInput { events: raw_events, ..Default::default() };
                input.read(&mut raw, &pen, |_| panic!("the mouse holds the button"));
                frames.frame(raw.events, |ui| {
                    craft::ui::buttons::Button::new("Hold").show(ui);
                });
            }
            let mut raw = egui::RawInput { events: vec![button(false)], ..Default::default() };
            if escape {
                raw.events.push(egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                });
            }
            raw.events.push(egui::Event::PointerMoved(mouse));
            input.read(&mut raw, &pen, |_| panic!("mouse release goes first"));
            frames.frame(raw.events, |ui| {
                craft::ui::buttons::Button::new("Hold").show(ui);
            });
            assert_eq!(input.mouse_pending.load(std::sync::atomic::Ordering::Relaxed) > 0, escape, "only Escape holds the trailing mouse move");
            let mut read = false;
            for _ in 0..3 {
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                    read = true;
                    feed(Some(craft::tablet::Sample { pressure: 0.8, ..Default::default() }));
                    raw.events.push(egui::Event::PointerMoved(egui::pos2(200.0, 200.0)));
                });
                frames.frame(raw.events, |ui| {
                    with_pass_pointer(ui.ctx(), |pass| {
                        for event in &pass.events {
                            if let craft::behavior::PointerEvent::Moved { at, sample, .. } = event {
                                if *at == mouse {
                                    assert!(sample.is_none(), "a held mouse move must never take a pen reading");
                                } else {
                                    assert!(sample.is_some(), "tablet motion keeps its reading");
                                }
                            }
                        }
                    });
                    craft::ui::buttons::Button::new("Hold").show(ui);
                });
                if read {
                    break;
                }
            }
            assert!(read, "the tablet resumes after all mouse input is admitted");
        }
    }

    /// A view kept open beneath a modal drops drawing presses before recording pass events.
    #[test]
    fn wayland_input_resumes_after_modal_filtered_mouse_presses() {
        use craft::ui::contract::{Bind, Sampler as _, ShowContainer as _};
        for taps in [1, 2] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let mut events = WaylandEvents::default();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
            let mut open = true;
            let mut scene = |ui: &mut egui::Ui| {
                let room = ui.available_rect_before_wrap();
                let shown = craft::ui::canvas::Canvas::new("Test canvas").show_at(ui, room, |_, _| {});
                craft::ui::dialog::Dialog::new("View only").opened(Bind::bound(&mut open)).show(ui, |_, cx| {
                    cx.keep_view_open(shown.output.response.id);
                });
            };
            for _ in 0..3 {
                frames.frame(vec![], &mut scene);
            }
            let at = egui::pos2(20.0, 20.0);
            let button =
                |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(at)], ..Default::default() };
            for _ in 0..taps {
                raw.events.extend([button(true), button(false)]);
            }
            input.read(&mut raw, &pen, |_| panic!("mouse input goes first"));
            for _ in 0..=taps {
                frames.frame(std::mem::take(&mut raw.events), |ui| {
                    assert!(
                        !craft::ui::runtime::keys::pass_events(ui.ctx())
                            .iter()
                            .any(|(_, event)| matches!(event, egui::Event::PointerButton { pressed: true, .. })),
                        "the modal must actually filter the drawing press"
                    );
                    scene(ui);
                });
                if input.mouse_pending.load(std::sync::atomic::Ordering::Relaxed) > 0 {
                    input.read(&mut raw, &pen, |_| panic!("deferred mouse releases go first"));
                }
            }
            assert_eq!(input.mouse_pending.load(std::sync::atomic::Ordering::Relaxed), 0, "filtered presses cannot leave outstanding input");
            open = false;
            frames.frame(vec![], |ui| {
                craft::ui::dialog::Dialog::new("View only").opened(Bind::bound(&mut open)).show(ui, |_, _| {});
            });
            let mut resumed = false;
            let repaint = input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| resumed = true);
            assert!(resumed, "tablet input resumes after the modal closes");
            assert!(!repaint, "idle frames do not keep repainting for a discarded press");
        }
    }

    /// A modal in another viewport clears pass_events, but egui still processes motion and releases.
    #[test]
    fn wayland_input_resumes_after_mouse_input_beneath_another_viewports_modal() {
        for taps in [0, 1, 2] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let mut events = WaylandEvents::default();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
            let other = egui::ViewportId::from_hash_of("Other window");
            frames.frame_in_viewport(other, vec![], |_| {});
            frames.app_modal(Some(other));
            frames.frame(vec![], |_| {});
            let at = egui::pos2(20.0, 20.0);
            let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(at)], ..Default::default() };
            for _ in 0..taps {
                for pressed in [true, false] {
                    raw.events.push(egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
            }
            if taps > 0 {
                raw.events.extend([egui::Event::PointerGone, egui::Event::WindowFocused(false)]);
            }
            input.read(&mut raw, &pen, |_| panic!("mouse input goes first"));
            for pass in 0..=taps {
                frames.frame(std::mem::take(&mut raw.events), |ui| {
                    assert!(craft::ui::runtime::keys::pass_events(ui.ctx()).is_empty(), "the other viewport's modal bypasses the key stage");
                    assert!(ui.input(|i| i.events.iter().any(mouse_barrier_event)), "mouse input still reaches egui");
                });
                if pass < taps {
                    assert!(input.mouse_pending.load(std::sync::atomic::Ordering::Relaxed) > 0, "held releases still block the tablet");
                    input.read(&mut raw, &pen, |_| panic!("deferred mouse input goes first"));
                }
            }
            assert_eq!(input.mouse_pending.load(std::sync::atomic::Ordering::Relaxed), 0, "processed input cannot strand the tablet");
            frames.app_modal(None);
            frames.frame(vec![], |_| {});
            let mut resumed = false;
            let repaint = input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| resumed = true);
            assert!(resumed, "tablet input resumes after the other viewport's modal closes");
            assert!(!repaint, "processed mouse input does not keep requesting idle frames");
        }
    }

    /// Focus loss clears held buttons before the runtime has necessarily consumed their presses.
    #[test]
    fn wayland_input_waits_for_focus_loss_after_deferred_mouse_presses() {
        let pen = PenSource::default();
        let mut input = WaylandInput::default();
        let mut frames = craft::ui::testing::Frames::uninstalled();
        craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
        frames.ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
        let mut raw = egui::RawInput::default();
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
            raw.events.push(egui::Event::PointerButton { pos: egui::pos2(10.0, 20.0), button, pressed: true, modifiers: Default::default() });
        }
        raw.events.push(egui::Event::WindowFocused(false));
        input.read(&mut raw, &pen, |_| panic!("mouse input goes first"));
        frames.frame(raw.events, |_| {});
        let mut raw = egui::RawInput::default();
        input.read(&mut raw, &pen, |_| panic!("focus loss is still behind the second mouse press"));
        frames.frame(raw.events, |_| {});
        let mut raw = egui::RawInput::default();
        input.read(&mut raw, &pen, |_| panic!("focus loss is still behind the second mouse press"));
        frames.frame(raw.events, |_| {});
        let mut resumed = false;
        let mut raw = egui::RawInput::default();
        input.read(&mut raw, &pen, |_| resumed = true);
        assert!(resumed, "the pen resumes once focus loss passes the deferred presses");
    }

    /// Window input can be discarded during recovery. No lost acknowledgment may block the pen afterward.
    #[test]
    fn wayland_input_recovers_when_window_input_is_dropped() {
        use craft::ui::runtime::frame::{FrameInput, WindowInput, set_input};
        let ctx = egui::Context::default();
        craft::ui::install(&ctx, craft::ui::testing::install_spec()).unwrap();
        let pen = PenSource::default();
        let mut input = WaylandInput::default();
        ctx.add_plugin(MouseAdmission(input.mouse_pending.clone()));
        let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(10.0, 20.0))], ..Default::default() };
        input.read(&mut raw, &pen, |_| panic!("mouse input goes first"));
        let mut other = egui::RawInput { viewport_id: egui::ViewportId::from_hash_of("other"), ..Default::default() };
        other.viewports.insert(other.viewport_id, Default::default());
        ctx.run_ui(other, |_| {}).textures_delta.clear();
        assert!(input.mouse_pending.load(std::sync::atomic::Ordering::Relaxed) > 0, "another viewport cannot acknowledge the main window's input");
        set_input(&ctx, FrameInput::new(craft::ui::runtime::env::RootEnv::new()).window_input(WindowInput::Dropped));
        ctx.run_ui(raw, |_| {}).textures_delta.clear();
        assert_eq!(input.mouse_pending.load(std::sync::atomic::Ordering::Relaxed), 0, "discarded input no longer waits for admission");
        let mut raw = egui::RawInput::default();
        let mut resumed = false;
        input.read(&mut raw, &pen, |_| resumed = true);
        assert!(resumed, "the tablet resumes after recovery");
    }

    /// A leave clears pen state but cannot clear the mouse's shared hover after takeover.
    #[test]
    fn wayland_input_preserves_mouse_hover_when_the_pen_leaves() {
        for takeover in [false, true] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let mut events = WaylandEvents::default();
            let feed = events.sink();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            let at = egui::pos2(10.0, 20.0);
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                feed(Some(craft::tablet::Sample::default()));
                raw.events.push(egui::Event::PointerMoved(at));
            });
            frames.frame(raw.events, |_| {});
            let mouse = egui::pos2(90.0, 100.0);
            if takeover {
                let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(mouse)], ..Default::default() };
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| panic!("the mouse owns this pass"));
                frames.frame(raw.events, |_| {});
            }
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                feed(None);
                raw.events.push(egui::Event::PointerGone);
            });
            assert_eq!(raw.events.contains(&egui::Event::PointerGone), !takeover);
            assert!(pen.current().is_none());
            assert!(input.pen_buttons.is_empty());
            frames.frame(raw.events, |ui| assert_eq!(ui.input(|i| i.pointer.hover_pos()), takeover.then_some(mouse)));
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| {});
            assert!(raw.events.is_empty(), "an idle or failed reader repeats no leave");
        }
    }

    /// An eventless lift belongs to primary-up, including when a barrel press ends the same pass.
    #[test]
    fn wayland_events_keep_the_lift_with_its_release_before_a_barrel_press() {
        use craft::ui::runtime::pointer::with_pass_pointer;
        for takeover in [false, true] {
            for moved in [false, true] {
                let pen = PenSource::default();
                let mut input = WaylandInput::default();
                let mut events = WaylandEvents::default();
                let feed = events.sink();
                let mut frames = craft::ui::testing::Frames::uninstalled();
                craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
                let at = egui::pos2(10.0, 20.0);
                let button = |button, pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() };
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                    feed(Some(craft::tablet::Sample { pressure: 0.4, ..Default::default() }));
                    raw.events.extend([egui::Event::PointerMoved(at), button(egui::PointerButton::Primary, true)]);
                });
                frames.frame(raw.events, |_| {});
                if takeover {
                    let mut raw = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(90.0, 100.0))], ..Default::default() };
                    input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| panic!("mouse takeover"));
                    frames.frame(raw.events, |_| {});
                }
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| {
                    if moved {
                        feed(Some(craft::tablet::Sample { pressure: 0.8, ..Default::default() }));
                        raw.events.push(egui::Event::PointerMoved(at));
                    }
                    raw.events.extend([button(egui::PointerButton::Primary, false), button(egui::PointerButton::Secondary, true)]);
                    feed(Some(craft::tablet::Sample::default()));
                });
                assert_eq!(raw.events.contains(&button(egui::PointerButton::Primary, false)), !takeover);
                assert!(pen.current().is_some_and(|s| s.pressure == 0.0), "the barrel press uses the lifted pose");
                frames.frame(raw.events, |ui| {
                    with_pass_pointer(ui.ctx(), |pass| {
                        for event in &pass.events {
                            if let craft::behavior::PointerEvent::Moved { sample, .. } = event {
                                assert!(sample.is_some_and(|s| s.pressure == 0.8), "preceding stroke motion keeps its contact pressure");
                            }
                        }
                    });
                });
                let mut raw = egui::RawInput::default();
                input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| {});
                assert!(raw.events.is_empty());
                assert!(pen.current().is_some_and(|s| s.pressure == 0.0), "the idle pass keeps the lifted pose");
                frames.frame(raw.events, |_| {});
            }
        }
    }

    #[test]
    fn wayland_input_ignores_other_viewports() {
        let pen = PenSource::default();
        let mut input = WaylandInput::default();
        let mut raw = egui::RawInput { viewport_id: egui::ViewportId::from_hash_of("other"), ..Default::default() };
        assert!(!input.read(&mut raw, &pen, |_| panic!("the reader is for the main window")));
    }

    #[test]
    fn wayland_input_recovers_after_focus_loss_and_preserves_reader_cleanup() {
        for (lost, focused) in [(vec![egui::Event::WindowFocused(false)], true), (vec![], false)] {
            let pen = PenSource::default();
            let mut input = WaylandInput::default();
            let mut events = WaylandEvents::default();
            let mut frames = craft::ui::testing::Frames::uninstalled();
            craft::ui::install(&frames.ctx, craft::ui::testing::install_spec().pen(pen.clone())).unwrap();
            let mut raw = egui::RawInput {
                events: vec![egui::Event::PointerButton {
                    pos: egui::Pos2::ZERO,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                }],
                ..Default::default()
            };
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| panic!("the mouse owns the frame"));
            frames.frame(raw.events, |_| {});
            let mut raw = egui::RawInput { focused, events: lost.clone(), ..Default::default() };
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |raw| raw.events.push(egui::Event::PointerGone));
            assert_eq!(raw.events, lost, "cleanup cannot remove the mouse pointer after a lost release");
            assert!(input.mouse_buttons.is_empty(), "a lost release does not block the pen forever");
            frames.frame(raw.events, |_| {});
            let mut raw = egui::RawInput::default();
            input.read_tablet(&frames.ctx, &mut raw, &pen, &mut events, |_| {});
            assert!(raw.events.is_empty(), "a failed or idle reader adds no input");
        }
    }
}
