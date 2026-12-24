//! `alert(message[, title, errorIcon])`, `confirm(message[, noAsDflt, title])` and
//! `prompt(message, preset[, title])`: the dialogs a script opens while it runs.
//!
//! A message and a preset arrive as the string `String(value)` gives, a title the same way unless
//! it is left out or `undefined` ([`DEFAULT_TITLE`]), and `errorIcon` and `noAsDflt` as the
//! boolean `Boolean(value)` gives. `alert` returns `undefined`, `confirm` `true` for Yes and
//! `false` for No, and `prompt` the text in its field for OK and `null` for Cancel.
//! `app.showColorPicker(color)` ([`show_color_picker`]) opens the Color Picker on a color and
//! returns the color picked for OK, or a new object of the color it was given for Cancel.
//!
//! In the app the run waits at the call for the person's answer, and spends no fuel while it
//! waits; every dialog but the Color Picker also has Stop, which ends the run and puts
//! everything back. A run with nobody to ask takes its answers, in order, from `script.run`'s
//! `answers`; a call with no answer left, or with the next answer for another kind of dialog,
//! ends the run. The report's `dialogs` lists each dialog and its answer.
//!
//! The values here are VectorCraft's own limits: [`MAX_MESSAGE_BYTES`], [`MAX_TITLE_BYTES`],
//! [`MAX_PROMPT_BYTES`], [`MAX_ANSWERS`], [`MAX_ANSWERS_BYTES`], [`MAX_RECORDS`] and
//! [`MAX_RECORD_BYTES`].

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use vectorcraft_color::Color;
use vectorcraft_js::{Arg, Data, HostError, HostFunction, LimitKind, Realm, RunError, RunErrorKind};

use super::scriptui::{self, ScriptUiDialog, Showing, UiEvent, UiStep};
use super::{Host, console};

/// The most bytes (UTF-8) of a dialog's message.
pub const MAX_MESSAGE_BYTES: usize = 16 << 10;
/// The most bytes (UTF-8) of a dialog's title.
pub const MAX_TITLE_BYTES: usize = 256;
/// The most bytes (UTF-8) of a prompt's preset and of the text it returns.
pub const MAX_PROMPT_BYTES: usize = 16 << 10;
/// The most answers `script.run` takes.
pub const MAX_ANSWERS: usize = 10_000;
/// The most bytes of `answers`, as JSON.
pub const MAX_ANSWERS_BYTES: usize = 1 << 20;
/// The most dialogs a report lists.
pub const MAX_RECORDS: usize = 10_000;
/// The most bytes of the dialogs a report lists, as JSON.
pub const MAX_RECORD_BYTES: usize = 1 << 20;
/// A dialog's title when the script gives none, in English; the app translates it when it shows it.
pub const DEFAULT_TITLE: &str = "Script Alert";

/// Which dialog a script opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    /// A ScriptUI dialog's `show()` ([`super::scriptui`]).
    Window,
    /// `app.showColorPicker`.
    ColorPicker,
}

impl DialogKind {
    /// The `kind` of an answer and of a report's dialog, which is also the function's name for
    /// `alert`, `confirm` and `prompt`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Alert => "alert",
            Self::Confirm => "confirm",
            Self::Prompt => "prompt",
            Self::Window => "window",
            Self::ColorPicker => "colorPicker",
        }
    }

    /// The function's name, as its errors give it.
    fn function(self) -> &'static str {
        match self {
            Self::ColorPicker => "showColorPicker",
            k => k.id(),
        }
    }
}

/// A dialog a script opened, which waits for its answer.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptDialog {
    pub kind: DialogKind,
    pub message: String,
    /// `None`: the script gave no title ([`DEFAULT_TITLE`]).
    pub title: Option<String>,
    /// `alert`: show the error icon.
    pub error_icon: bool,
    /// `confirm`: No is the default button.
    pub no_as_default: bool,
    /// `prompt`: the text its field starts with.
    pub preset: String,
    /// `showColorPicker`: the color the picker starts with. `None` for the other dialogs.
    pub color: Option<Color>,
    /// `showColorPicker`: the run's active document is in CMYK when the picker opens, so the app
    /// gives an RGB pick back as CMYK. False for the other dialogs.
    pub cmyk_document: bool,
    /// `showColorPicker`: the RGB and CMYK profiles the run's active document is assigned (`None`:
    /// none) when the picker opens, which the app converts the pick through. `(None, None)` for the
    /// other dialogs.
    pub profiles: (Option<String>, Option<String>),
    /// The script's working document when it opened the picker, including swatch edits not
    /// visible in the application between script slices.
    pub picker_document: Option<Arc<crate::doc::Document>>,
}

/// The answer to a [`ScriptDialog`].
#[derive(Clone, Debug, PartialEq)]
pub enum DialogAnswer {
    /// OK, for `alert`.
    Ok,
    /// Yes (`true`) or No, for `confirm`.
    Confirm(bool),
    /// OK with the field's text, or Cancel (`None`), for `prompt`.
    Prompt(Option<String>),
    /// What happens in a ScriptUI dialog, step by step, for a run with nobody to ask.
    Window(Vec<UiStep>),
    /// OK with the color picked, or Cancel (`None`), for `showColorPicker`.
    ColorPicker(Option<Color>),
}

impl DialogAnswer {
    pub fn kind(&self) -> DialogKind {
        match self {
            Self::Ok => DialogKind::Alert,
            Self::Confirm(_) => DialogKind::Confirm,
            Self::Prompt(_) => DialogKind::Prompt,
            Self::Window(_) => DialogKind::Window,
            Self::ColorPicker(_) => DialogKind::ColorPicker,
        }
    }

    /// What the function returns for dialog `d`: for Cancel in the Color Picker, the color it
    /// started with.
    fn data(&self, d: &ScriptDialog) -> Data {
        match self {
            Self::Ok | Self::Window(_) => Data::Undefined,
            Self::Confirm(b) => Data::Bool(*b),
            Self::Prompt(Some(t)) => Data::String(t.clone()),
            Self::Prompt(None) => Data::Null,
            Self::ColorPicker(picked) => picked.or(d.color).as_ref().map_or(Data::Null, super::dom::color_data),
        }
    }

    /// The answer as a report gives it: `"ok"`, a boolean, a string, a color as the paint commands
    /// take it, or `null`.
    fn json(&self) -> Value {
        match self {
            Self::Ok => json!("ok"),
            Self::Confirm(b) => json!(b),
            Self::Prompt(t) => json!(t),
            Self::Window(steps) => json!(steps.len()),
            Self::ColorPicker(c) => c.as_ref().map_or(Value::Null, color_json),
        }
    }
}

/// `c` as the paint commands take it.
fn color_json(c: &Color) -> Value {
    serde_json::to_value(c).unwrap_or(Value::Null)
}

/// Are `c`'s components in their ranges: 0 to 1, and for Lab, L from 0 to 100 and a and b from
/// -128 to 128, as a script's `LabColor` takes them?
fn in_range(c: &Color) -> bool {
    let unit = |v: &[f32]| v.iter().all(|x| (0.0..=1.0).contains(x));
    match *c {
        Color::Rgb { r, g, b } => unit(&[r, g, b]),
        Color::Cmyk { c, m, y, k } => unit(&[c, m, y, k]),
        Color::Gray { k } => unit(&[k]),
        Color::Lab { l, a, b } => (0.0..=100.0).contains(&l) && [a, b].iter().all(|x| (-128.0..=128.0).contains(x)),
    }
}

/// The color of a `colorPicker` answer, each component in its range ([`in_range`]). A color key
/// such as `"rgb 300 0 0"` is checked as written, since reading it as a key puts its components
/// into their ranges. An array or object is checked as written too, in f64 and with the scale
/// [`crate::cmd::color_value`] reads it in, so that a component just past a limit is not rounded
/// onto it when it narrows to f32.
fn answer_color(v: &Value) -> Option<Color> {
    // Parsed as f64, so that a value just past a limit is not rounded onto it.
    let within = |v: &[f64], lo: f64, hi: f64| v.iter().all(|x| (lo..=hi).contains(x));
    let num = |o: &serde_json::Map<String, Value>, key: &str| o.get(key).and_then(Value::as_f64);
    let written_in_range = match v {
        Value::String(s) if Color::from_hex(s).is_none() => {
            let mut it = s.split_whitespace();
            let model = it.next()?.to_ascii_lowercase();
            let n: Vec<f64> = it.map(|t| t.parse::<f64>().ok().filter(|x| x.is_finite())).collect::<Option<_>>()?;
            match (model.as_str(), n.as_slice()) {
                ("rgb", [_, _, _]) => within(&n, 0.0, 255.0),
                ("cmyk", [_, _, _, _]) | ("gray", [_]) => within(&n, 0.0, 100.0),
                ("lab", [l, a, b]) => within(&[*l], 0.0, 100.0) && within(&[*a, *b], -128.0, 128.0),
                _ => return None,
            }
        }
        Value::Array(a) if a.len() >= 3 => within(&[a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?], 0.0, 1.0),
        Value::Object(o) => {
            if let (Some(c), Some(m), Some(y), Some(k)) = (num(o, "c"), num(o, "m"), num(o, "y"), num(o, "k")) {
                let scale = if [c, m, y, k].iter().any(|x| *x > 1.0) { 100.0 } else { 1.0 };
                within(&[c, m, y, k], 0.0, scale)
            } else if let Some(g) = o.get("gray") {
                let g = g.as_f64()?;
                within(&[if g > 1.0 { g / 100.0 } else { g }], 0.0, 1.0)
            } else if let (Some(l), Some(a), Some(b), None) = (num(o, "l"), num(o, "a"), num(o, "b"), o.get("model")) {
                within(&[l], 0.0, 100.0) && within(&[a, b], -128.0, 128.0)
            } else {
                match o.get("model").and_then(Value::as_str) {
                    Some("rgb") => within(&[num(o, "r")?, num(o, "g")?, num(o, "b")?], 0.0, 1.0),
                    Some("cmyk") => within(&[num(o, "c")?, num(o, "m")?, num(o, "y")?, num(o, "k")?], 0.0, 1.0),
                    Some("gray") => within(&[num(o, "k")?], 0.0, 1.0),
                    Some("lab") => within(&[num(o, "l")?], 0.0, 100.0) && within(&[num(o, "a")?, num(o, "b")?], -128.0, 128.0),
                    _ => true,
                }
            }
        }
        _ => true,
    };
    if !written_in_range {
        return None;
    }
    crate::cmd::color_value(v).filter(in_range)
}

/// `text` as a dialog shows it. With `lines`, a line feed, a carriage return or the two together
/// is a line break; every other control character, and with `lines` false every line break too,
/// shows as its Unicode Control Picture, as the Script Console shows it.
pub fn shown_text(text: &str, lines: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if lines => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\n' if lines => out.push('\n'),
            c => out.push(console::shown(c)),
        }
    }
    out
}

/// The longest start of `text` that is at most `max` bytes, cut at a character boundary.
pub fn cut_to(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// `script.run`'s `answers`: a list of `{kind: "alert", value: "ok"}`, `{kind: "confirm", value:
/// true | false}`, `{kind: "prompt", value: text | null}`, `{kind: "window", value: [step, ...]}`
/// ([`super::scriptui`]) and `{kind: "colorPicker", value: color | null}`, the color in any form
/// the paint commands take. An empty object, which the parameter took before dialogs existed, is
/// an empty list.
pub(crate) fn parse_answers(v: Option<&Value>) -> Result<Vec<DialogAnswer>, String> {
    let list = match v {
        None => return Ok(Vec::new()),
        Some(Value::Object(o)) if o.is_empty() => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err("`answers` must be a list of answers".into()),
    };
    if list.len() > MAX_ANSWERS {
        return Err(format!("`answers` has more than {MAX_ANSWERS} answers"));
    }
    if serde_json::to_vec(list).map_or(true, |b| b.len() > MAX_ANSWERS_BYTES) {
        return Err("`answers` is larger than 1 MiB".into());
    }
    list.iter().enumerate().map(|(i, a)| answer(a).map_err(|e| format!("`answers[{i}]` {e}"))).collect()
}

fn answer(a: &Value) -> Result<DialogAnswer, String> {
    let Some(o) = a.as_object() else { return Err("must be an object with `kind` and `value`".into()) };
    if o.len() != 2 || !o.contains_key("value") {
        return Err("must have exactly `kind` and `value`".into());
    }
    if o.get("kind").and_then(Value::as_str) == Some("window") {
        return super::scriptui::parse_steps(&o["value"]).map(DialogAnswer::Window);
    }
    known_answer(o).map_err(String::from)
}

fn known_answer(o: &Map<String, Value>) -> Result<DialogAnswer, &'static str> {
    match (o.get("kind").and_then(Value::as_str), &o["value"]) {
        (Some("alert"), Value::String(s)) if s == "ok" => Ok(DialogAnswer::Ok),
        (Some("alert"), _) => Err("is an alert's answer, whose `value` must be \"ok\""),
        (Some("confirm"), Value::Bool(b)) => Ok(DialogAnswer::Confirm(*b)),
        (Some("confirm"), _) => Err("is a confirm's answer, whose `value` must be true or false"),
        (Some("prompt"), Value::Null) => Ok(DialogAnswer::Prompt(None)),
        (Some("prompt"), Value::String(s)) if s.len() <= MAX_PROMPT_BYTES => Ok(DialogAnswer::Prompt(Some(s.clone()))),
        (Some("prompt"), Value::String(_)) => Err("is longer than 16 KiB"),
        (Some("prompt"), _) => Err("is a prompt's answer, whose `value` must be a string or null"),
        (Some("colorPicker"), Value::Null) => Ok(DialogAnswer::ColorPicker(None)),
        (Some("colorPicker"), v) => match answer_color(v) {
            Some(c) => Ok(DialogAnswer::ColorPicker(Some(c))),
            None => Err("is a color picker's answer, whose `value` must be a color or null"),
        },
        _ => Err("must have `kind` alert, confirm, prompt, window or colorPicker"),
    }
}

/// What the app does when the person answers Yes to a confirm it opens for a script ([`Dialogs::ask`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OnYes {
    /// Turn off the warning before a script picked with File › Scripts › Other Script… runs.
    ExternalScriptWarningOff,
}

/// The dialogs of one run: the answers left for a run with nobody to ask, the dialog that waits
/// for the person's answer, and the list the report gives.
pub(crate) struct Dialogs {
    /// Answers come from the person, not from `answers`.
    framed: bool,
    /// The realm's [`Realm::wait_flag`].
    can_wait: Rc<Cell<bool>>,
    answers: RefCell<VecDeque<DialogAnswer>>,
    waiting: RefCell<Option<ScriptDialog>>,
    /// What Yes to the waiting dialog does, when the app opened it with [`Dialogs::ask`].
    on_yes: Cell<Option<OnYes>>,
    /// What the person approved with Yes, until [`Dialogs::take_approved`] takes it.
    approved: Cell<Option<OnYes>>,
    /// The error that ended the run when an answer could not reach the script.
    failed: RefCell<Option<RunError>>,
    /// An answer could not reach the script, so a dialog still open when the run ends is listed
    /// with the answer `"error"`.
    answer_failed: Cell<bool>,
    records: RefCell<Vec<Value>>,
    record_bytes: Cell<usize>,
    count: Cell<u64>,
    truncated: Cell<bool>,
    /// The ScriptUI dialog whose `show()` is running.
    window: RefCell<Option<Showing>>,
    /// Where that dialog's record is in `records`, kept from when it opened so a dialog a handler
    /// opens is listed after it; `None` when the list had stopped at its limit.
    window_slot: Cell<Option<usize>>,
    /// That dialog waits for what the person does.
    window_waiting: Cell<bool>,
    /// The `show()` calls the run has made.
    shows: Cell<u64>,
}

impl Dialogs {
    pub(crate) fn new(framed: bool, realm: &Realm, answers: Vec<DialogAnswer>) -> Self {
        Self {
            framed,
            can_wait: realm.wait_flag(),
            answers: RefCell::new(answers.into()),
            waiting: RefCell::default(),
            on_yes: Cell::new(None),
            approved: Cell::new(None),
            failed: RefCell::default(),
            answer_failed: Cell::new(false),
            records: RefCell::default(),
            record_bytes: Cell::new(0),
            count: Cell::new(0),
            truncated: Cell::new(false),
            window: RefCell::default(),
            window_slot: Cell::new(None),
            window_waiting: Cell::new(false),
            shows: Cell::new(0),
        }
    }

    /// The dialog that waits for its answer.
    pub(crate) fn waiting(&self) -> Option<ScriptDialog> {
        self.waiting.borrow().clone()
    }

    pub(crate) fn is_waiting(&self) -> bool {
        self.waiting.borrow().is_some() || self.window_waiting.get()
    }

    /// The ScriptUI dialog that waits for what the person does.
    pub(crate) fn waiting_window(&self) -> Option<ScriptUiDialog> {
        if !self.window_waiting.get() {
            return None;
        }
        self.window.borrow().as_ref().map(|s| s.dialog.clone())
    }

    /// The ScriptUI dialog whose `show()` is running, as it last waited, also while a handler runs.
    pub(crate) fn showing_window(&self) -> Option<ScriptUiDialog> {
        self.window.borrow().as_ref().map(|s| s.dialog.clone())
    }

    /// Gives the waiting ScriptUI dialog `event`, once it is checked against the dialog.
    pub(crate) fn window_answer(&self, realm: &mut Realm, event: UiEvent) -> Result<(), String> {
        if !self.window_waiting.get() {
            return Err("no script dialog waits".into());
        }
        let event = {
            let mut window = self.window.borrow_mut();
            let Some(showing) = window.as_mut() else { return Err("no script dialog waits".into()) };
            let event = scriptui::check_event(&showing.dialog, event)?;
            showing.events = showing.events.saturating_add(1);
            event
        };
        self.window_waiting.set(false);
        if let Err(e) = realm.answer(event.data()) {
            *self.failed.borrow_mut() = Some(e);
            self.answer_failed.set(true);
        }
        Ok(())
    }

    fn cannot_wait(&self) -> Result<(), HostError> {
        if self.framed && !self.can_wait.get() {
            return Err(HostError::Error(
                "show: a dialog cannot open inside a callback of a built-in function, a getter, a conversion or a file $.evalFile runs; call it from the script's own code"
                    .into(),
            ));
        }
        Ok(())
    }

    /// `show()` opens `dialog`, keeping its `onDraw` errors in its record, also when no answer
    /// is left for it, and passing each to `report`. A run with nobody to ask takes its next
    /// answer, which must be a `window` answer.
    pub(crate) fn window_open(&self, mut dialog: ScriptUiDialog, report: &dyn Fn(&str)) -> Result<(), HostError> {
        self.cannot_wait()?;
        self.shows.set(self.shows.get().saturating_add(1));
        dialog.shown = self.shows.get();
        let errors = dialog.draw_errors();
        let mut showing = Showing { dialog, steps: None, events: 0, draw_errors: Vec::new() };
        for e in showing.add_draw_errors(errors) {
            report(&e);
        }
        if !self.framed {
            let next = self.answers.borrow_mut().pop_front();
            match next {
                Some(DialogAnswer::Window(steps)) => showing.steps = Some(steps.into()),
                Some(a) => {
                    self.push_record(showing.record(json!("missing")));
                    return Err(HostError::Abort(format!("show: the next answer in `answers` is for {}, not window", a.kind().id())));
                }
                None => {
                    self.push_record(showing.record(json!("missing")));
                    return Err(HostError::Abort("show: `answers` has no answer left for this dialog".into()));
                }
            }
        }
        self.window_slot.set(self.reserve_record());
        *self.window.borrow_mut() = Some(showing);
        Ok(())
    }

    /// Keeps a place in the list for the ScriptUI dialog that opens now, counted; its bytes count
    /// once the dialog ends. → the place, or `None` when the list stopped at its limit.
    fn reserve_record(&self) -> Option<usize> {
        self.count.set(self.count.get().saturating_add(1));
        let mut records = self.records.borrow_mut();
        if self.truncated.get() || records.len() >= MAX_RECORDS {
            self.truncated.set(true);
            return None;
        }
        records.push(Value::Null);
        Some(records.len() - 1)
    }

    /// Puts the record of the ScriptUI dialog `showing`, with its `answer`, in the place it took
    /// in the list when it opened. When the dialogs a handler opened left no room for it, the list
    /// drops the last of them until it fits, or stops before the dialog when it does not fit
    /// alone, so it still holds the first dialogs in the order they opened, and is marked as
    /// stopped at its limit.
    fn end_record(&self, showing: &Showing, answer: Value) {
        let Some(i) = self.window_slot.take() else { return };
        let size = |r: &Value| serde_json::to_vec(r).map_or(usize::MAX, |b| b.len());
        let r = showing.record(answer);
        let bytes = size(&r);
        let mut records = self.records.borrow_mut();
        if i >= records.len() {
            return;
        }
        while self.record_bytes.get().saturating_add(bytes) > MAX_RECORD_BYTES && records.len() > i + 1 {
            let last = records.pop().map_or(0, |r| size(&r));
            self.record_bytes.set(self.record_bytes.get().saturating_sub(last));
            self.truncated.set(true);
        }
        if self.record_bytes.get().saturating_add(bytes) > MAX_RECORD_BYTES {
            records.truncate(i);
            self.truncated.set(true);
            return;
        }
        self.record_bytes.set(self.record_bytes.get() + bytes);
        if let Some(slot) = records.get_mut(i) {
            *slot = r;
        }
    }

    /// Keeps the `onDraw` errors in `errors` that the dialog that is showing has not had yet. →
    /// the ones it kept.
    pub(crate) fn window_draw_errors(&self, errors: Vec<String>) -> Vec<String> {
        self.window.borrow_mut().as_mut().map_or_else(Vec::new, |s| s.add_draw_errors(errors))
    }

    /// The dialog that is showing waits, as `dialog` now is. A run with nobody to ask takes the
    /// next step of its answer.
    pub(crate) fn window_wait(&self, mut dialog: ScriptUiDialog) -> Result<Data, HostError> {
        self.cannot_wait()?;
        let mut window = self.window.borrow_mut();
        let Some(showing) = window.as_mut() else { return Err(HostError::Error("show: no dialog is showing".into())) };
        dialog.shown = showing.dialog.shown;
        showing.dialog = dialog;
        let Some(steps) = showing.steps.as_mut() else {
            drop(window);
            self.window_waiting.set(true);
            return Err(HostError::Wait);
        };
        let failure = match steps.pop_front() {
            None => "show: the dialog's answer in `answers` has no step left".to_string(),
            Some(step) => match scriptui::step_event(&showing.dialog, &step) {
                Ok(event) => {
                    showing.events = showing.events.saturating_add(1);
                    return Ok(event.data());
                }
                Err(e) => format!("show: a step of the dialog's answer in `answers` cannot be taken: {e}"),
            },
        };
        if let Some(showing) = window.take() {
            self.end_record(&showing, json!("missing"));
        }
        Err(HostError::Abort(failure))
    }

    /// `show()` ends with `result`, or with an error when not `normal`. A run with nobody to ask
    /// must have used every step of the dialog's answer.
    pub(crate) fn window_end(&self, result: f64, normal: bool) -> Result<(), HostError> {
        self.window_waiting.set(false);
        let Some(showing) = self.window.borrow_mut().take() else { return Ok(()) };
        let left = showing.steps.as_ref().map_or(0, std::collections::VecDeque::len);
        let steps = if left == 1 { "step" } else { "steps" };
        let unused = format!("show: the dialog's answer in `answers` has {left} {steps} the dialog did not use");
        if normal && left > 0 {
            self.end_record(&showing, json!("missing"));
            return Err(HostError::Abort(unused));
        }
        // A show that a handler's error ended still ends the run when steps are left: the script
        // can catch that error, and the run must not finish as if it took every step.
        if left > 0 {
            let mut failed = self.failed.borrow_mut();
            if failed.is_none() {
                *failed = Some(RunError { kind: RunErrorKind::Limit(LimitKind::Host), message: unused, line: 0, column: 0, authored: false });
            }
        }
        let answer = match result {
            _ if !normal => json!("error"),
            r if r.fract() == 0.0 && r.abs() < 9.0e15 => json!(r as i64),
            r => json!(r),
        };
        self.end_record(&showing, answer);
        Ok(())
    }

    /// The error that ended the run when its answer could not reach the script.
    pub(crate) fn take_failure(&self) -> Option<RunError> {
        self.failed.borrow_mut().take()
    }

    /// How many of `answers` the run did not use.
    pub(crate) fn unused(&self) -> usize {
        self.answers.borrow().len()
    }

    /// Gives the waiting dialog `answer`, which must be for its kind and, for a prompt, at most
    /// [`MAX_PROMPT_BYTES`]. → false when it is not, or nothing waits. The report lists the dialog
    /// with the answer, or with `"error"` when the answer could not reach the script.
    pub(crate) fn answer(&self, realm: &mut Realm, answer: DialogAnswer) -> bool {
        let fits = match &answer {
            DialogAnswer::Prompt(Some(t)) => t.len() <= MAX_PROMPT_BYTES,
            _ => true,
        };
        let mut waiting = self.waiting.borrow_mut();
        if !waiting.as_ref().is_some_and(|d| d.kind == answer.kind() && fits) {
            return false;
        }
        let Some(d) = waiting.take() else { return false };
        drop(waiting);
        let data = answer.data(&d);
        let on_yes = self.on_yes.take();
        // A confirm the app opened returns `undefined` to the call that opened it.
        let data = if on_yes.is_some() { Data::Undefined } else { data };
        if answer == DialogAnswer::Confirm(true) {
            self.approved.set(on_yes);
        }
        match realm.answer(data) {
            Ok(()) => self.record(&d, answer.json()),
            Err(e) => {
                self.record(&d, json!("error"));
                *self.failed.borrow_mut() = Some(e);
                self.answer_failed.set(true);
            }
        }
        true
    }

    /// Opens `dialog`, a confirm the app shows for the script, whose Yes does `on_yes`; the call
    /// that opens it then waits ([`HostError::Wait`]) and returns `undefined`. Only a person answers
    /// it, never `script.run`'s `answers`. → false when it cannot open: the run has nobody to ask,
    /// or the call comes from a callback, a getter, a conversion or a file `$.evalFile` runs.
    pub(crate) fn ask(&self, dialog: ScriptDialog, on_yes: OnYes) -> bool {
        if !self.framed || !self.can_wait.get() {
            return false;
        }
        *self.waiting.borrow_mut() = Some(dialog);
        self.on_yes.set(Some(on_yes));
        true
    }

    /// Whether the waiting dialog is the confirm [`Dialogs::ask`] opened to turn off the external
    /// script warning, whatever a script's own dialogs say.
    pub(crate) fn asks_warning_off(&self) -> bool {
        self.waiting.borrow().is_some() && self.on_yes.get() == Some(OnYes::ExternalScriptWarningOff)
    }

    /// What the person approved with Yes to a confirm from [`Dialogs::ask`], once.
    pub(crate) fn take_approved(&self) -> Option<OnYes> {
        self.approved.take()
    }

    /// The run ends while a dialog waits: the report lists it with the answer `"stop"`, or
    /// `"error"` when an answer could not reach the script.
    pub(crate) fn stopped(&self) {
        self.on_yes.set(None);
        let answer = if self.answer_failed.replace(false) { json!("error") } else { json!("stop") };
        if let Some(d) = self.waiting.borrow_mut().take() {
            self.record(&d, answer.clone());
        }
        self.window_waiting.set(false);
        if let Some(showing) = self.window.borrow_mut().take() {
            self.end_record(&showing, answer);
        }
    }

    fn record(&self, d: &ScriptDialog, answer: Value) {
        let mut r = Map::new();
        r.insert("kind".into(), json!(d.kind.id()));
        if d.kind != DialogKind::ColorPicker {
            r.insert("message".into(), json!(d.message));
            r.insert("title".into(), json!(d.title.as_deref().unwrap_or(DEFAULT_TITLE)));
        }
        match d.kind {
            DialogKind::Alert => r.insert("errorIcon".into(), json!(d.error_icon)),
            DialogKind::Confirm => r.insert("noAsDefault".into(), json!(d.no_as_default)),
            DialogKind::Prompt => r.insert("preset".into(), json!(d.preset)),
            DialogKind::Window => None,
            DialogKind::ColorPicker => r.insert("color".into(), d.color.as_ref().map_or(Value::Null, color_json)),
        };
        r.insert("answer".into(), answer);
        self.push_record(Value::Object(r));
    }

    fn push_record(&self, r: Value) {
        self.count.set(self.count.get().saturating_add(1));
        let bytes = serde_json::to_vec(&r).map_or(usize::MAX, |b| b.len());
        let mut records = self.records.borrow_mut();
        if self.truncated.get() || records.len() >= MAX_RECORDS || self.record_bytes.get().saturating_add(bytes) > MAX_RECORD_BYTES {
            self.truncated.set(true);
            return;
        }
        self.record_bytes.set(self.record_bytes.get() + bytes);
        records.push(r);
    }

    /// Adds `dialogs`, `dialogCount` and `dialogsTruncated` to a report.
    pub(crate) fn report(&self, report: &mut Map<String, Value>) {
        report.insert("dialogs".into(), Value::Array(self.records.borrow().clone()));
        report.insert("dialogCount".into(), json!(self.count.get()));
        report.insert("dialogsTruncated".into(), json!(self.truncated.get()));
    }
}

/// Adds `alert`, `confirm` and `prompt` to the realm, for the run `link` holds.
pub(super) fn install(realm: &mut Realm, link: &super::Link) -> Result<(), RunError> {
    use Arg::{Bool, Text, TextOrUndefined};
    let call = |kind: DialogKind| -> HostFunction {
        let l = link.clone();
        Rc::new(move |args| open(&*super::current(&l)?, kind, &args))
    };
    realm.define_host_function("alert", vec![Text, TextOrUndefined, Bool], call(DialogKind::Alert))?;
    realm.define_host_function("confirm", vec![Text, Bool, TextOrUndefined], call(DialogKind::Confirm))?;
    realm.define_host_function("prompt", vec![Text, Text, TextOrUndefined], call(DialogKind::Prompt))
}

fn text(args: &[Data], i: usize) -> Option<String> {
    match args.get(i) {
        Some(Data::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn flag(args: &[Data], i: usize) -> bool {
    matches!(args.get(i), Some(Data::Bool(true)))
}

/// A call of `alert`, `confirm` or `prompt`.
fn open(host: &Host, kind: DialogKind, args: &[Data]) -> Result<Data, HostError> {
    let name = kind.id();
    host.charge_call(args.iter().map(super::data_size).sum())?;
    let Some(message) = text(args, 0) else { return Err(HostError::Type(format!("{name}: give a message"))) };
    let (title, error_icon, no_as_default, preset) = match kind {
        // `showColorPicker` opens through `show_color_picker`, not here.
        DialogKind::Alert | DialogKind::ColorPicker => (text(args, 1), flag(args, 2), false, String::new()),
        DialogKind::Confirm => (text(args, 2), false, flag(args, 1), String::new()),
        DialogKind::Prompt => {
            let Some(preset) = text(args, 1) else { return Err(HostError::Type(format!("{name}: give the text the field starts with"))) };
            (text(args, 2), false, false, preset)
        }
        DialogKind::Window => return Err(HostError::Error("a ScriptUI dialog opens with show()".into())),
    };
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(HostError::Range(format!("{name}: the message is longer than 16 KiB")));
    }
    if title.as_ref().is_some_and(|t| t.len() > MAX_TITLE_BYTES) {
        return Err(HostError::Range(format!("{name}: the title is longer than 256 bytes")));
    }
    if preset.len() > MAX_PROMPT_BYTES {
        return Err(HostError::Range(format!("{name}: the text the field starts with is longer than 16 KiB")));
    }
    wait_or_answer(
        host,
        ScriptDialog {
            kind,
            message,
            title,
            error_icon,
            no_as_default,
            preset,
            color: None,
            cmyk_document: false,
            profiles: (None, None),
            picker_document: None,
        },
    )
}

/// `app.showColorPicker(color)`: the Color Picker on `color`. It returns the color picked for OK,
/// and a new object of `color` for Cancel.
pub(super) fn show_color_picker(host: &Host, color: Color) -> Result<Data, HostError> {
    // During a slice the session holds the run's working copy, whose active document may be one
    // the script made; between slices the app sees the documents as they were before the run.
    let picker_document = host.session.borrow().active().map(|st| Arc::clone(&st.doc));
    let (cmyk_document, profiles) = picker_document
        .as_ref()
        .map_or((false, (None, None)), |doc| (doc.color_mode == crate::doc::ColorMode::Cmyk, crate::cmd::colormgmt::doc_profiles(doc)));
    let dialog = ScriptDialog {
        kind: DialogKind::ColorPicker,
        message: String::new(),
        title: None,
        error_icon: false,
        no_as_default: false,
        preset: String::new(),
        color: Some(color),
        cmyk_document,
        profiles,
        picker_document,
    };
    wait_or_answer(host, dialog)
}

/// Opens `dialog`: in the app the run waits at it, and a run with nobody to ask takes the next of
/// `answers`.
fn wait_or_answer(host: &Host, dialog: ScriptDialog) -> Result<Data, HostError> {
    let kind = dialog.kind;
    let name = kind.function();
    let d = &host.dialogs;
    if d.framed {
        if !d.can_wait.get() {
            return Err(HostError::Error(format!(
                "{name}: a dialog cannot open inside a callback of a built-in function, a getter, a conversion or a file $.evalFile runs; call it from the script's own code"
            )));
        }
        *d.waiting.borrow_mut() = Some(dialog);
        return Err(HostError::Wait);
    }
    let next = d.answers.borrow_mut().pop_front();
    match next {
        Some(a) if a.kind() == kind => {
            d.record(&dialog, a.json());
            Ok(a.data(&dialog))
        }
        Some(a) => {
            d.record(&dialog, json!("missing"));
            Err(HostError::Abort(format!("{name}: the next answer in `answers` is for {}, not {}", a.kind().id(), kind.id())))
        }
        None => {
            d.record(&dialog, json!("missing"));
            Err(HostError::Abort(format!("{name}: `answers` has no answer left for this dialog")))
        }
    }
}
